// SPDX-License-Identifier: BSD-3-Clause
//! A gain plugin built in-process, so tests need nothing installed.
use crate::{Plugin, Stage};
use clack_extensions::audio_ports::{AudioPortFlags, PluginAudioPorts};
use clack_extensions::latency::PluginLatency;
use clack_extensions::params::*;
use clack_extensions::state::PluginState;
use clack_host::entry::PluginEntry;
use clack_host::utils::ClapId;
use std::ffi::CStr;
use std::sync::atomic::Ordering;
use clack_extensions::audio_ports::{AudioPortInfo, AudioPortInfoWriter, AudioPortType, PluginAudioPortsImpl};
use clack_extensions::latency::PluginLatencyImpl;
use clack_extensions::state::PluginStateImpl;
use clack_plugin::events::spaces::CoreEventSpace;
use clack_plugin::prelude as p;
use clack_plugin::stream::{InputStream, OutputStream};
use clack_plugin::utils::Cookie;
use std::fmt::Write as _;
use std::io::{Read, Write};
use std::sync::atomic::AtomicU64;

struct Gain;
struct GainShared(AtomicU64);
struct GainMain<'a>(&'a GainShared);
struct GainAudio<'a>(&'a GainShared, [[f32; 7]; 2]);

impl GainShared {
    fn get(&self) -> f64 { f64::from_bits(self.0.load(Ordering::Relaxed)) }
    fn set(&self, v: f64) { self.0.store(v.to_bits(), Ordering::Relaxed) }
    fn read(&self, events: &p::InputEvents) {
        for event in events {
            if let Some(CoreEventSpace::ParamValue(e)) = event.as_core_event() { self.set(e.value()); }
        }
    }
}
impl p::PluginShared<'_> for GainShared {}
impl<'a> p::PluginMainThread<'a, GainShared> for GainMain<'a> {}
impl p::Plugin for Gain {
    type AudioProcessor<'a> = GainAudio<'a>;
    type Shared<'a> = GainShared;
    type MainThread<'a> = GainMain<'a>;
    fn declare_extensions(builder: &mut p::PluginExtensions<Self>, _: Option<&GainShared>) {
        builder.register::<PluginAudioPorts>().register::<PluginParams>()
            .register::<PluginState>().register::<PluginLatency>();
    }
}
impl p::DefaultPluginFactory for Gain {
    fn get_descriptor() -> p::PluginDescriptor {
        p::PluginDescriptor::new("test.gain", "Gain")
    }
    fn new_shared(_: p::HostSharedHandle<'_>) -> Result<GainShared, p::PluginError> {
        Ok(GainShared(AtomicU64::new(1.0_f64.to_bits())))
    }
    fn new_main_thread<'a>(_: p::HostMainThreadHandle<'a>, shared: &'a GainShared) -> Result<GainMain<'a>, p::PluginError> {
        Ok(GainMain(shared))
    }
}
impl<'a> p::PluginAudioProcessor<'a, GainShared, GainMain<'a>> for GainAudio<'a> {
    fn activate(_: p::HostAudioProcessorHandle<'a>, _: &GainMain<'a>, shared: &'a GainShared, _: p::PluginAudioConfiguration) -> Result<Self, p::PluginError> {
        Ok(Self(shared, [[0.; 7]; 2]))
    }
    fn reset(&mut self) { self.1 = [[0.; 7]; 2]; }
    fn process(&mut self, _: p::Process, mut audio: p::Audio, events: p::Events) -> Result<p::ProcessStatus, p::PluginError> {
        self.0.read(events.input);
        let gain = self.0.get() as f32;
        if gain < 0. { return Err(p::PluginError::Message("test failure")); }
        let mut gains = [gain; crate::BLOCK];
        for event in events.input {
            if let Some(CoreEventSpace::ParamMod(m)) = event.as_core_event() {
                gains[event.header().time() as usize..].fill(gain + m.amount() as f32);
            }
        }
        for mut port in &mut audio {
            for (pair, history) in port.channels()?.into_f32().ok_or(p::PluginError::Message("f32 only"))?.into_iter().zip(&mut self.1) {
                if let p::ChannelPair::InputOutput(input, output) = pair {
                    for ((i, o), gain) in input.iter().zip(output).zip(gains) {
                        *o = history[0];
                        history.rotate_left(1);
                        history[6] = i * gain;
                    }
                }
            }
        }
        Ok(p::ProcessStatus::Continue)
    }
}
impl PluginAudioPortsImpl for GainMain<'_> {
    fn count(&self, _: bool) -> u32 { 1 }
    fn get(&self, _: u32, _: bool, writer: &mut AudioPortInfoWriter) {
        writer.set(&AudioPortInfo {
            id: ClapId::new(0), name: b"main", channel_count: 2, flags: AudioPortFlags::IS_MAIN,
            port_type: Some(AudioPortType::STEREO), in_place_pair: None,
        });
    }
}
impl PluginLatencyImpl for GainMain<'_> { fn get(&self) -> u32 { 7 } }
impl PluginStateImpl for GainMain<'_> {
    fn save(&self, output: &mut OutputStream) -> Result<(), p::PluginError> {
        Ok(output.write_all(&self.0.get().to_le_bytes())?)
    }
    fn load(&self, input: &mut InputStream) -> Result<(), p::PluginError> {
        let mut bytes = [0; 8];
        input.read_exact(&mut bytes)?;
        self.0.set(f64::from_le_bytes(bytes));
        Ok(())
    }
}
impl PluginMainThreadParams for GainMain<'_> {
    fn count(&self) -> u32 { 1 }
    fn get_info(&self, _: u32, info: &mut ParamInfoWriter) {
        info.set(&ParamInfo {
            id: ClapId::new(3), flags: ParamInfoFlags::IS_AUTOMATABLE | ParamInfoFlags::IS_MODULATABLE, cookie: Cookie::empty(),
            name: b"Gain", module: b"", min_value: 0.0, max_value: 2.0, default_value: 1.0,
        });
    }
    fn get_value(&self, _: ClapId) -> Option<f64> { Some(self.0.get()) }
    fn value_to_text(&self, _: ClapId, value: f64, writer: &mut ParamDisplayWriter) -> std::fmt::Result {
        write!(writer, "{value:.1}x")
    }
    fn text_to_value(&self, _: ClapId, _: &CStr) -> Option<f64> { None }
    fn flush(&self, input: &p::InputEvents, _: &mut p::OutputEvents) { self.0.read(input); }
}
impl PluginAudioProcessorParams for GainAudio<'_> {
    fn flush(&mut self, input: &p::InputEvents, _: &mut p::OutputEvents) { self.0.read(input); }
}

/// Load the test plugin. Its one parameter, "Gain", starts at 1.
pub fn load_test_gain(state: Option<&[u8]>) -> (Plugin, Stage) {
    with_edits(state, &[])
}

pub(crate) fn with_edits(state: Option<&[u8]>, edits: &[(u32, f64)]) -> (Plugin, Stage) {
    let entry = PluginEntry::load_from_clack::<p::SinglePluginEntry<Gain>>(c"/test/gain.clap").unwrap();
    let (plugin, stage) = crate::clap::Plugin::start(&entry, "test.gain", state, edits, 48_000, false).unwrap();
    (Plugin::from_clap(plugin), Stage::from_clap(stage))
}
