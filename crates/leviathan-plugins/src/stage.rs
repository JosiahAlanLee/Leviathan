// SPDX-License-Identifier: BSD-3-Clause
//! The audio-thread half of a plugin: collects single frames into blocks.
use crate::clap::Host;
use crate::notes::{Notes, Voice, MAX_NOTES};
use clack_host::events::event_types::{MidiEvent, NoteOffEvent, NoteOnEvent, ParamModEvent, ParamValueEvent, TransportEvent, TransportFlags};
use clack_host::events::{EventFlags, EventHeader, Pckn};
use clack_host::events::io::EventBuffer;
use clack_host::prelude::*;
use clack_host::utils::{BeatTime, ClapId, SecondsTime};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::Arc;

/// Frames per plugin call, and so the delay this host adds: 1.3 ms at 48 kHz.
pub const BLOCK: usize = 64;
/// Parameter changes handed over per block; the rest wait for the next one.
pub(crate) const MAX_CHANGES: usize = 64;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Transport {
    pub bpm: f64,
    pub beat: f64,
    pub playing: bool,
}

/// One direction of a plugin's audio connections: ports, channels, frames.
pub(crate) struct Ports {
    pub buffers: Vec<Vec<Vec<f32>>>,
    pub main: Option<usize>,
    raw: AudioPorts,
}

impl Ports {
    pub fn new(channels: &[usize], main: Option<usize>) -> Self {
        Self {
            buffers: channels.iter().map(|&n| vec![vec![0.0; BLOCK]; n]).collect(),
            main,
            raw: AudioPorts::with_capacity(channels.iter().sum(), channels.len()),
        }
    }
}

// Forward only global value changes. No allocation or blocking in process().
pub(crate) struct Feedback {
    pub per_voice: Vec<u32>,
    pub tx: rtrb::Producer<(f64,u32,f64)>,
    pub beat: f64,
}
impl clack_host::events::io::OutputEventBuffer for Feedback {
    fn try_push(&mut self,event:&clack_host::events::UnknownEvent)->Result<(),clack_host::events::io::TryPushError>{
        if let Some(e)=event.as_event::<ParamValueEvent>() {
            if let Some(id) = e.param_id().filter(|_| e.value().is_finite()) {
                // Some effects leave non-wildcard note fields on global-only controls.
                if !e.pckn().matches_all() && self.per_voice.binary_search(&id.get()).is_ok() {
                    return Ok(());
                }
                self.tx.push((self.beat,id.get(),e.value())).map_err(|_|clack_host::events::io::TryPushError::new())?;
            }
        }
        Ok(())
    }
}

/// How a plugin wants to be told about notes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum NoteInput { None, Clap, Midi }

pub struct ClapStage {
    pub(crate) note_input: NoteInput,
    /// Tracker lanes that play this plugin, one bit each.
    pub(crate) lanes: Arc<AtomicU8>,
    notes: Notes,
    pub(crate) updates: Option<crate::curve_update::Reader<ClapId>>,
    pub(crate) feedback: Option<Feedback>,
    curves: Vec<(ClapId,Vec<(f64,f64)>,Option<usize>)>,
    // Declared first so it is dropped before `alive`, which reports it gone.
    processor: PluginAudioProcessor<Host>,
    inputs: Ports,
    outputs: Ports,
    /// The block now playing out, already reduced to stereo.
    ready: [[f32; 2]; BLOCK],
    filled: usize,
    changes: rtrb::Consumer<(ClapId, f64)>,
    events: EventBuffer,
    block_start: Transport,
    steady_time: u64,
    failed: Arc<AtomicBool>,
    _alive: Arc<()>,
    pub(crate) modulation: Arc<AtomicU64>,
    pub(crate) audition: Arc<AtomicU64>,
    pub(crate) audition_hz: Arc<std::sync::atomic::AtomicU32>,
    pub(crate) sample_rate: f32,
    phase: f32,
    // Prepared off the audio thread. None restores the original patch CV.
    motion: Vec<(f64, Option<(u32, f32, f32)>)>,
    amount: f32,
    previous_target: Option<ClapId>,
    cv: [f32; BLOCK],
    pub(crate) applied: Arc<AtomicU64>,
    pub(crate) latency: u32,
    // Exactly one producer and one retirement per stage. Taken before sending.
    pub(crate) retirement: Option<rtrb::Producer<Box<ClapStage>>>,
}

impl ClapStage {
    pub(crate) fn new(
        processor: PluginAudioProcessor<Host>, inputs: Ports, outputs: Ports,
        changes: rtrb::Consumer<(ClapId, f64)>, failed: Arc<AtomicBool>, alive: Arc<()>,
    ) -> Self {
        Self {
            processor, inputs, outputs,
            note_input: NoteInput::None, lanes: Arc::default(), notes: Notes::new(),
            updates: None, feedback:None, curves:Vec::new(),
            ready: [[0.0; 2]; BLOCK],
            filled: 0,
            changes,
            events: EventBuffer::with_capacity(MAX_CHANGES * 2 + BLOCK + 1 + MAX_NOTES),
            block_start: Transport::default(),
            steady_time: 0,
            failed,
            _alive: alive,
            modulation: Arc::new(AtomicU64::new(u64::MAX)),
            audition: Arc::new(AtomicU64::new(u64::MAX)),
            audition_hz: Arc::default(),
            sample_rate: 48000.,
            phase: 0.,
            motion: Vec::new(),
            amount: 0.,
            previous_target: None,
            cv: [0.; BLOCK],
            applied: Arc::default(),
            latency: 0,
            retirement: None,
        }
    }

    /// The plugin's output for the current frame. It answers the input given
    /// [`BLOCK`] frames ago, plus whatever delay the plugin itself reports.
    pub fn output(&self) -> [f32; 2] {
        self.ready[self.filled]
    }

    /// Report one voice for the frame about to be pushed.
    pub fn play(&mut self, index: usize, voice: Voice) {
        self.notes.step(self.filled, index, voice);
    }

    pub fn push_with_cv(&mut self, input: [f32; 2], transport: Transport, volts: f32) {
        self.cv[self.filled] = if volts.is_finite() { volts.clamp(-10., 10.) } else { 0. };
        if self.filled == 0 {
            self.block_start = transport;
        }
        if let Some(main) = self.inputs.main {
            match self.inputs.buffers[main].as_mut_slice() {
                [mono] => mono[self.filled] = (input[0] + input[1]) * 0.5,
                [left, right, ..] => {
                    left[self.filled] = input[0];
                    right[self.filled] = input[1];
                }
                [] => {}
            }
        }
        self.filled += 1;
        if self.filled == BLOCK {
            self.filled = 0;
            self.run();
        }
    }

    /// Install validated beat positions and modulation spans in native parameter units.
    pub fn set_motion(&mut self, points: Vec<(f64, Option<(u32, f32, f32)>)>) {
        self.motion = points;
    }

    pub fn add_curve(&mut self,id:ClapId,points:Vec<(f64,f64)>){
        self.curves.push((id,points,None));
    }

    fn run(&mut self) {
        self.ready = [[0.0; 2]; BLOCK];
        if self.failed.load(Ordering::Relaxed) {
            self.notes.clear();
            return;
        }
        if let Some(rx) = &mut self.updates { rx.swap(&mut self.curves); }
        self.events.clear();
        let mut count = 0;
        for _ in 0..MAX_CHANGES {
            let Ok((id, value)) = self.changes.pop() else { break };
            count += 1;
            self.events.push(&ParamValueEvent::new(0, id, Pckn::match_all(), value));
        }
        for (id,points,last) in &mut self.curves {
            let i=points.partition_point(|p|p.0<=self.block_start.beat).saturating_sub(1);
            if Some(i)!=*last && !points.is_empty() {
                self.events.push(&ParamValueEvent::new(0,*id,Pckn::match_all(),points[i].1));
                *last=Some(i);
            }
        }
        // Temporary audition supersedes patch CV only on this instance.
        let mut preview = self.audition.load(Ordering::Acquire);
        let mut hz = f32::from_bits(self.audition_hz.load(Ordering::Relaxed));
        if preview == u64::MAX && !self.motion.is_empty() {
            let end = self.motion.partition_point(|(beat, _)| *beat <= self.block_start.beat);
            if let Some((id, span, rate)) = end.checked_sub(1).and_then(|i| self.motion[i].1) {
                preview = (u64::from(id) << 32) | u64::from(span.to_bits());
                hz = rate;
            }
        }
        let route = if preview == u64::MAX {
            self.amount = 0.;
            self.phase = 0.;
            self.modulation.load(Ordering::Acquire)
        } else {
            let speed = hz / self.sample_rate;
            let span = f32::from_bits(preview as u32);
            if self.previous_target != ClapId::from_raw((preview >> 32) as u32) {
                self.amount = 0.;
            }
            let slew = 1. / (0.010 * self.sample_rate);
            for cv in &mut self.cv {
                self.amount += slew * (span - self.amount);
                *cv = if speed == 0. { self.amount * 10. } else {
                    self.amount * (5. - 5. * (std::f32::consts::TAU * self.phase).cos())
                };
                self.phase = (self.phase + speed).fract();
            }
            (preview & 0xffff_ffff_0000_0000) | u64::from(1f32.to_bits())
        };
        let target = ClapId::from_raw((route >> 32) as u32);
        if let Some(old) = self.previous_target.filter(|old| Some(*old) != target) {
            self.events.push(&ParamModEvent::new(0, old, Pckn::match_all(), 0.));
        }
        self.previous_target = target;
        // CLAP wants one list in time order, so notes and modulation interleave.
        let span = f64::from(f32::from_bits(route as u32));
        let mut notes = self.notes.events().iter().peekable();
        for (i, &volts) in self.cv.iter().enumerate() {
            if let Some(id) = target.filter(|_| i == 0 || volts != self.cv[i - 1]) {
                self.events.push(&ParamModEvent::new(i as u32, id, Pckn::match_all(),
                    f64::from(volts) * span / 10.));
            }
            while let Some(n) = notes.next_if(|n| n.frame as usize == i) {
                let pckn = Pckn::from_raw(0, 0, i16::from(n.key), n.id);
                match (self.note_input, n.on) {
                    (NoteInput::None, _) => {}
                    (NoteInput::Clap, true) => self.events.push(&NoteOnEvent::new(n.frame, pckn, f64::from(n.velocity))),
                    (NoteInput::Clap, false) => self.events.push(&NoteOffEvent::new(n.frame, pckn, 0.)),
                    (NoteInput::Midi, true) => self.events.push(&MidiEvent::new(n.frame, 0,
                        [0x90, n.key, (n.velocity * 127.).round() as u8])),
                    (NoteInput::Midi, false) if n.shared => {}
                    (NoteInput::Midi, false) => self.events.push(&MidiEvent::new(n.frame, 0, [0x80, n.key, 0])),
                }
            }
        }
        self.notes.clear();
        for channel in self.outputs.buffers.iter_mut().flatten() {
            channel.fill(0.0);
        }
        let start = self.block_start;
        let tempo = if start.bpm > 0.0 { start.bpm } else { 120.0 };
        let mut flags = TransportFlags::HAS_TEMPO | TransportFlags::HAS_BEATS_TIMELINE
            | TransportFlags::HAS_SECONDS_TIMELINE | TransportFlags::HAS_TIME_SIGNATURE;
        flags.set(TransportFlags::IS_PLAYING, start.playing);
        let bar = (start.beat / 4.0).floor();
        let transport = TransportEvent {
            header: EventHeader::new_core(0, EventFlags::empty()),
            flags,
            song_pos_beats: BeatTime::from_float(start.beat),
            song_pos_seconds: SecondsTime::from_float(start.beat * 60.0 / tempo),
            tempo,
            tempo_inc: 0.0,
            loop_start_beats: BeatTime::from_int(0),
            loop_end_beats: BeatTime::from_int(0),
            loop_start_seconds: SecondsTime::from_int(0),
            loop_end_seconds: SecondsTime::from_int(0),
            bar_start: BeatTime::from_float(bar * 4.0),
            bar_number: bar as i32,
            time_signature_numerator: 4,
            time_signature_denominator: 4,
        };
        let Ports { buffers, raw, .. } = &mut self.inputs;
        let input = raw.with_input_buffers(buffers.iter_mut().map(|port| AudioPortBuffer {
            latency: 0,
            channels: AudioPortBufferType::f32_input_only(port.iter_mut().map(InputChannel::variable)),
        }));
        let Ports { buffers, raw, .. } = &mut self.outputs;
        let mut output = raw.with_output_buffers(buffers.iter_mut().map(|port| AudioPortBuffer {
            latency: 0,
            channels: AudioPortBufferType::f32_output_only(port.iter_mut().map(|c| c.as_mut_slice())),
        }));
        let mut feedback=if let Some(buf)=&mut self.feedback {
            buf.beat=self.block_start.beat;
            OutputEvents::from_buffer(buf)
        }else{OutputEvents::void()};
        let result = match self.processor.ensure_processing_started() {
            Ok(processor) => processor.process(
                &input, &mut output, &InputEvents::from_buffer(&self.events),
                &mut feedback, Some(self.steady_time), Some(&transport),
            ).is_ok(),
            Err(_) => false,
        };
        self.steady_time += BLOCK as u64;
        if !result {
            self.failed.store(true, Ordering::Relaxed);
            return;
        }
        if count > 0 {
            self.applied.fetch_add(count, Ordering::Release);
        }
        let Some(main) = self.outputs.main else { return };
        let (left, right) = match self.outputs.buffers[main].as_slice() {
            [mono] => (mono, mono),
            [left, right, ..] => (left, right),
            [] => return,
        };
        for (out, (&l, &r)) in self.ready.iter_mut().zip(left.iter().zip(right)) {
            // One bad sample would otherwise stick in every filter downstream.
            *out = [l, r].map(|x| if x.is_finite() { x } else { 0.0 });
        }
    }

    pub fn failed(&self) -> bool { self.failed.load(Ordering::Relaxed) }

    /// Select one CLAP audio output before installing the stage.
    pub(crate) fn outputs_count(&self) -> usize { self.outputs.buffers.len() }

    pub fn select_output(&mut self, port: usize) -> bool {
        if self.outputs.buffers.get(port).is_none_or(Vec::is_empty) { return false; }
        self.outputs.main = Some(port);
        true
    }

    pub fn latency(&self) -> u32 { self.latency }

    /// A seek invalidates both halves of the bridge, including a partial block.
    /// Parameter edits in the queue belong to the project and survive a seek.
    pub fn reset(&mut self) {
        self.processor.reset();
        // Reset should kill every note, but Surge XT for one keeps held keys.
        self.notes.release_all();
        for (_,_,last) in &mut self.curves { *last=None; }
        self.phase = 0.;
        self.amount = 0.;
        self.previous_target = None;
        self.filled = 0;
        self.steady_time = 0;
        self.ready.fill([0.0; 2]);
    }

    pub fn retire(mut self: Box<Self>) {
        self.stop();
        let mut sender = self.retirement.take().expect("stage has a return slot");
        // The only sender is owned by this unique Box and the slot starts empty.
        assert!(sender.push(self).is_ok());
    }

    /// Stop the plugin on the audio thread, before handing the stage back.
    pub fn stop(&mut self) {
        self.processor.ensure_processing_stopped();
    }
}

impl Drop for ClapStage {
    fn drop(&mut self) {
        // Offline workers own their stage to completion, including error exits.
        self.stop();
    }
}
