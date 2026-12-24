// SPDX-License-Identifier: BSD-3-Clause
//! An instrument built in-process, so note tests need nothing installed.
//! Left is the sum of held keys / 128; right is the sum of their velocities.
use crate::{Plugin, Stage};
use clack_extensions::audio_ports::{AudioPortFlags, AudioPortInfo, AudioPortInfoWriter, AudioPortType, PluginAudioPorts, PluginAudioPortsImpl};
use clack_extensions::note_ports::{NoteDialect, NotePortInfo, NotePortInfoWriter, PluginNotePorts, PluginNotePortsImpl};
use clack_host::entry::PluginEntry;
use clack_host::utils::ClapId;
use clack_plugin::events::spaces::CoreEventSpace;
use clack_plugin::prelude as p;

struct Synth<const MIDI: bool>;
struct Shared;
struct Main<const MIDI: bool>;
/// Key, note ID and velocity.
struct Audio<const MIDI: bool>([Option<(u8, i32, f32)>; 16]);

impl p::PluginShared<'_> for Shared {}
impl<const MIDI: bool> p::PluginMainThread<'_, Shared> for Main<MIDI> {}
impl<const MIDI: bool> p::Plugin for Synth<MIDI> {
    type AudioProcessor<'a> = Audio<MIDI>;
    type Shared<'a> = Shared;
    type MainThread<'a> = Main<MIDI>;
    fn declare_extensions(builder: &mut p::PluginExtensions<Self>, _: Option<&Shared>) {
        builder.register::<PluginAudioPorts>().register::<PluginNotePorts>();
    }
}
impl<const MIDI: bool> p::DefaultPluginFactory for Synth<MIDI> {
    fn get_descriptor() -> p::PluginDescriptor {
        p::PluginDescriptor::new("test.synth", "Synth").with_features([clack_plugin::plugin::features::INSTRUMENT])
    }
    fn new_shared(_: p::HostSharedHandle<'_>) -> Result<Shared, p::PluginError> { Ok(Shared) }
    fn new_main_thread<'a>(_: p::HostMainThreadHandle<'a>, _: &'a Shared) -> Result<Main<MIDI>, p::PluginError> { Ok(Main) }
}

impl<const MIDI: bool> Audio<MIDI> {
    fn on(&mut self, key: u8, id: i32, velocity: f32) {
        if let Some(slot) = self.0.iter_mut().find(|v| v.is_none()) { *slot = Some((key, id, velocity)); }
    }
    fn off(&mut self, matches: impl Fn(u8, i32) -> bool) {
        for voice in &mut self.0 {
            if voice.is_some_and(|(key, id, _)| matches(key, id)) { *voice = None; }
        }
    }
}
impl<'a, const MIDI: bool> p::PluginAudioProcessor<'a, Shared, Main<MIDI>> for Audio<MIDI> {
    fn activate(_: p::HostAudioProcessorHandle<'a>, _: &Main<MIDI>, _: &'a Shared, _: p::PluginAudioConfiguration) -> Result<Self, p::PluginError> {
        Ok(Self([None; 16]))
    }
    fn reset(&mut self) { self.0 = [None; 16]; }
    fn process(&mut self, _: p::Process, mut audio: p::Audio, events: p::Events) -> Result<p::ProcessStatus, p::PluginError> {
        let mut port = audio.output_port(0).ok_or(p::PluginError::Message("no output"))?;
        let mut channels = port.channels()?.into_f32().ok_or(p::PluginError::Message("f32 only"))?;
        let mut last = 0;
        for frame in 0..crate::BLOCK {
            for event in events.input {
                let time = event.header().time();
                if time as usize != frame { continue; }
                if time < last { return Err(p::PluginError::Message("events out of order")); }
                last = time;
                match event.as_core_event() {
                    Some(CoreEventSpace::NoteOn(e)) if !MIDI =>
                        self.on(e.pckn().raw_key() as u8, e.pckn().raw_note_id(), e.velocity() as f32),
                    Some(CoreEventSpace::NoteOff(e)) if !MIDI => self.off(|_, id| id == e.pckn().raw_note_id()),
                    Some(CoreEventSpace::Midi(e)) if MIDI => match e.data() {
                        [0x90, key, velocity] => self.on(key, 0, f32::from(velocity) / 127.0),
                        [0x80, key, _] => self.off(|held, _| held == key),
                        _ => return Err(p::PluginError::Message("unexpected message")),
                    },
                    _ => return Err(p::PluginError::Message("wrong note dialect")),
                }
            }
            let held = self.0.iter().flatten();
            let sums = [held.clone().map(|v| f32::from(v.0) / 128.0).sum(), held.map(|v| v.2).sum()];
            for (channel, value) in channels.iter_mut().zip(sums) { channel[frame] = value; }
        }
        Ok(p::ProcessStatus::Continue)
    }
}
impl<const MIDI: bool> PluginAudioPortsImpl for Main<MIDI> {
    fn count(&self, is_input: bool) -> u32 { u32::from(!is_input) }
    fn get(&self, _: u32, _: bool, writer: &mut AudioPortInfoWriter) {
        writer.set(&AudioPortInfo {
            id: ClapId::new(0), name: b"main", channel_count: 2, flags: AudioPortFlags::IS_MAIN,
            port_type: Some(AudioPortType::STEREO), in_place_pair: None,
        });
    }
}
impl<const MIDI: bool> PluginNotePortsImpl for Main<MIDI> {
    fn count(&self, is_input: bool) -> u32 { u32::from(is_input) }
    fn get(&self, _: u32, _: bool, writer: &mut NotePortInfoWriter) {
        let dialect = if MIDI { NoteDialect::Midi } else { NoteDialect::Clap };
        writer.set(&NotePortInfo {
            id: ClapId::new(0), name: b"notes", supported_dialects: dialect.into(), preferred_dialect: Some(dialect),
        });
    }
}

/// Load the test instrument, hearing notes as CLAP events or as MIDI.
pub fn load_test_synth(midi: bool) -> (Plugin, Stage) {
    let entry = if midi {
        PluginEntry::load_from_clack::<p::SinglePluginEntry<Synth<true>>>(c"/test/midi-synth.clap")
    } else {
        PluginEntry::load_from_clack::<p::SinglePluginEntry<Synth<false>>>(c"/test/synth.clap")
    }.unwrap();
    let (plugin, stage) = crate::clap::Plugin::start(&entry, "test.synth", None, &[], 48_000, false).unwrap();
    (Plugin::from_clap(plugin), Stage::from_clap(stage))
}
