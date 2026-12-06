//! Audio-owned sequencer MIDI decisions. Device I/O stays in `midi_output`.
//!
//! This observes evaluated score gates, before MIDI audition, step preview or
//! modular voice overrides. All state and event work is bounded by the eight tracker lanes.

use std::time::{Duration, Instant};

use leviathan_core::{CvFrame, EngineConfig, NUM_LANES};

use crate::midi_output::{Config, Fault, Producer, Snapshot};

pub struct MidiOutputSequence {
    producer: Producer,
    snapshot: Snapshot,
    sequence: Sequence,
    transport_epoch: Option<u64>,
    playback_at: Option<Instant>,
    sample_rate: f64,
    frame: u64,
    initialized: bool,
}

impl MidiOutputSequence {
    pub fn new(producer: Producer) -> Self {
        let snapshot = Snapshot { config: None, ..producer.snapshot() };
        Self {
            snapshot, producer, sequence: Sequence::default(),
            transport_epoch: None, playback_at: None, sample_rate: 48_000.0, frame: 0,
            initialized: false,
        }
    }

    /// Refresh configuration once per callback, and publish callback liveness.
    /// `playback_at` is CPAL's predicted playback time mapped to `Instant`.
    pub fn begin_block(&mut self, now: Instant, playback_at: Option<Instant>, sample_rate: f64, playing: bool) {
        self.producer.begin_block(now, playback_at);
        self.initialized = true;
        self.frame = 0;
        self.playback_at = playback_at;
        self.sample_rate = sample_rate;
        let snapshot = self.producer.snapshot();
        if snapshot.generation != self.snapshot.generation || snapshot.config != self.snapshot.config {
            self.sequence = Sequence::default();
            self.transport_epoch = None;
            if snapshot.config.is_some() && playing {
                // The UI's paused telemetry can race incoming MIDI transport.
                // Accept an arm only at a callback boundary actually paused.
                self.snapshot = snapshot;
                self.fail(Fault::TransportRunning);
                return;
            }
        }
        self.snapshot = snapshot;
        if self.snapshot.config.is_some()
            && (playback_at.is_none() || !sample_rate.is_finite() || sample_rate <= 0.0)
        {
            self.fail(Fault::ClockDiscontinuity);
        }
    }

    pub fn initialized(&self) -> bool { self.initialized }

    /// Read the shared arm state, including changes made since this block began.
    pub fn clock_master(&self) -> bool {
        self.producer.snapshot().config.is_some_and(|config| config.clock)
    }

    /// Reset/seek cancels obsolete scheduled events. The sender releases notes
    /// it actually sent, and the next score sample establishes a new position.
    pub fn discontinuity(&mut self) {
        let accepted = self.snapshot;
        let generation = self.producer.invalidate();
        let current = self.producer.snapshot();
        self.snapshot = current;
        if generation != accepted.generation.wrapping_add(1)
            || current.generation != generation || current.config != accepted.config
        {
            // A concurrent arm/config change still needs the paused boundary
            // check; a reset command must not accidentally approve it.
            self.snapshot.config = None;
        }
        self.sequence = Sequence::default();
        self.transport_epoch = None;
    }

    /// A loaded project must not inherit an armed hardware performance route.
    pub fn disarm(&mut self) {
        self.producer.disarm();
        self.snapshot = self.producer.snapshot();
        self.sequence = Sequence::default();
        self.transport_epoch = None;
    }

    fn fail(&mut self, fault: Fault) {
        self.producer.fault(fault);
        self.snapshot = self.producer.snapshot();
        self.snapshot.config = None;
        self.sequence = Sequence::default();
        self.transport_epoch = None;
    }

    pub fn observe(&mut self, cv: &CvFrame, boundary_retrigger: bool, audible_mask: u8, engine: &EngineConfig) {
        let frame = self.frame;
        self.frame = self.frame.saturating_add(1);
        if self.snapshot.config.is_none() { return; }
        if self.transport_epoch.is_some_and(|epoch| epoch != cv.transport_epoch) {
            self.discontinuity();
        }
        self.transport_epoch = Some(cv.transport_epoch);
        let Some(config) = self.snapshot.config else { return };
        let Some(playback_at) = self.playback_at else { return };
        let generation = self.snapshot.generation;
        let sample_rate = self.sample_rate;
        let producer = &mut self.producer;
        // Calculate a deadline only on a sample that actually emits an event.
        let mut deadline = None;
        let mut invalid_deadline = false;
        let result = self.sequence.observe(config, cv, boundary_retrigger, audible_mask, engine, |bytes| {
            let at = match deadline {
                Some(at) => at,
                None => {
                    let Some(at) = playback_at.checked_add(Duration::from_secs_f64(frame as f64 / sample_rate)) else {
                        invalid_deadline = true;
                        return false;
                    };
                    deadline = Some(at);
                    at
                }
            };
            producer.send(generation, at, bytes)
        });
        match result {
            Ok(()) => {}
            Err(SequenceError::InvalidPosition) => self.fail(Fault::InvalidPosition),
            Err(SequenceError::ClockDiscontinuity) => self.fail(Fault::ClockDiscontinuity),
            Err(SequenceError::Interrupted) if invalid_deadline => self.fail(Fault::ClockDiscontinuity),
            Err(SequenceError::Interrupted) => {
                // send() faults actual overflow itself. A concurrent disarm or
                // config change is harmless; abandon this block's old state.
                self.snapshot.config = None;
                self.sequence = Sequence::default();
                self.transport_epoch = None;
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Note {
    channel: u8,
    key: u8,
    velocity: u8,
}

impl Note {
    fn same_key(self, other: Self) -> bool { self.channel == other.channel && self.key == other.key }
}

#[derive(Default)]
struct Sequence {
    notes: [Option<Note>; NUM_LANES],
    playing: bool,
    clock_started: bool,
    last_tick: Option<u64>,
    last_sample: Option<u64>,
    last_beat: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SequenceError {
    Interrupted,
    InvalidPosition,
    ClockDiscontinuity,
}

fn message(emit: &mut impl FnMut(&[u8]) -> bool, bytes: &[u8]) -> Result<(), SequenceError> {
    if emit(bytes) { Ok(()) } else { Err(SequenceError::Interrupted) }
}

fn song_position(beat: f64) -> Result<u16, SequenceError> {
    let units = (beat * 4.0).floor();
    if !units.is_finite() || !(0.0..=16_383.0).contains(&units) {
        Err(SequenceError::InvalidPosition)
    } else {
        Ok(units as u16)
    }
}

fn clock_tick(beat: f64) -> Result<(u64, bool), SequenceError> {
    let position = beat * 24.0;
    // Only absorb floating-point rounding at a mathematical pulse boundary.
    // This is far below one audio sample at supported rates and tempos.
    let rounded = (position + 1e-9).floor();
    if !position.is_finite() || position < 0.0 || rounded >= u64::MAX as f64 {
        return Err(SequenceError::InvalidPosition);
    }
    Ok((rounded as u64, (position - rounded).abs() <= 1e-9))
}

fn note_for_lane(config: Config, cv: &CvFrame, lane: usize, audible_mask: u8, engine: &EngineConfig) -> Option<Note> {
    let channel = config.channels[lane].filter(|&channel| channel < 16)?;
    if audible_mask & (1 << lane) == 0 || !cv.gate_v[lane].is_finite() || cv.gate_v[lane] <= 2.5 { return None; }
    let pitch = f64::from(cv.pitch_v[lane]) * 12.0 + f64::from(engine.pitch_zero);
    let velocity = cv.velocity_v[lane] / engine.v_high * 127.0;
    if !pitch.is_finite() || !velocity.is_finite() || !engine.v_high.is_finite() || engine.v_high <= 0.0 {
        return None;
    }
    let velocity = velocity.round().clamp(0.0, 127.0) as u8;
    (velocity > 0).then_some(Note { channel, key: pitch.round().clamp(0.0, 127.0) as u8, velocity })
}

fn owners(notes: &[Option<Note>; NUM_LANES], key: Note) -> usize {
    notes.iter().flatten().filter(|note| note.same_key(key)).count()
}

impl Sequence {
    fn observe(
        &mut self,
        config: Config,
        cv: &CvFrame,
        boundary_retrigger: bool,
        audible_mask: u8,
        engine: &EngineConfig,
        mut emit: impl FnMut(&[u8]) -> bool,
    ) -> Result<(), SequenceError> {
        if !cv.run_v.is_finite() || cv.run_v <= 2.5 {
            self.update_notes([None; NUM_LANES], 0, &mut emit)?;
            if self.playing && config.clock { message(&mut emit, &[0xfc])?; }
            self.playing = false;
            // Paused CV has beat=0. Retain the actual last sample/pulse ordinal.
            return Ok(());
        }
        if !cv.beat.is_finite() || cv.beat < 0.0 {
            return Err(SequenceError::InvalidPosition);
        }
        if self.last_sample.is_some_and(|sample| cv.sample_position != sample.wrapping_add(1))
            || self.last_beat.is_some_and(|beat| cv.beat < beat)
        {
            return Err(SequenceError::ClockDiscontinuity);
        }
        if config.clock {
            let (tick, on_boundary) = clock_tick(cv.beat)?;
            if !self.clock_started {
                // SPP addresses six-clock/16th-note units. A fresh nonzero
                // position is deliberately rounded down, never wrapped.
                let position = song_position(cv.beat)?;
                if cv.beat == 0.0 {
                    message(&mut emit, &[0xfa])?;
                } else {
                    message(&mut emit, &[0xf2, (position & 0x7f) as u8, (position >> 7) as u8])?;
                    message(&mut emit, &[0xfb])?;
                }
                self.clock_started = true;
                self.last_tick = Some(tick);
                if on_boundary { message(&mut emit, &[0xf8])?; }
            } else {
                if !self.playing { message(&mut emit, &[0xfb])?; }
                if let Some(previous) = self.last_tick {
                    if tick < previous || tick.saturating_sub(previous) > 1 {
                        return Err(SequenceError::ClockDiscontinuity);
                    }
                    if tick != previous { message(&mut emit, &[0xf8])?; }
                }
                self.last_tick = Some(tick);
            }
        }
        let notes = core::array::from_fn(|lane| note_for_lane(config, cv, lane, audible_mask, engine));
        let retrigger = if boundary_retrigger { u8::MAX } else { cv.retrigger_mask };
        self.update_notes(notes, retrigger, &mut emit)?;
        self.playing = true;
        self.last_sample = Some(cv.sample_position);
        self.last_beat = Some(cv.beat);
        Ok(())
    }

    fn update_notes(
        &mut self,
        next: [Option<Note>; NUM_LANES],
        retrigger: u8,
        emit: &mut impl FnMut(&[u8]) -> bool,
    ) -> Result<(), SequenceError> {
        if self.notes == next && retrigger == 0 { return Ok(()); }
        // A shared channel/key is one external note. Coalesce overlapping
        // owners; only a sole, continuing owner may retrigger it off/on.
        let restart: [bool; NUM_LANES] = core::array::from_fn(|lane| {
            let (Some(before), Some(after)) = (self.notes[lane], next[lane]) else { return false };
            retrigger & (1 << lane) != 0 && before.same_key(after)
                && owners(&self.notes, before) == 1 && owners(&next, after) == 1
        });
        // All releases precede attacks, including pitch changes and retriggers.
        for lane in 0..NUM_LANES {
            let Some(note) = self.notes[lane] else { continue };
            if self.notes[..lane].iter().flatten().any(|earlier| earlier.same_key(note)) { continue; }
            if owners(&next, note) == 0 || restart[lane] {
                message(emit, &[0x80 | note.channel, note.key, 0])?;
            }
        }
        for lane in 0..NUM_LANES {
            let Some(note) = next[lane] else { continue };
            if next[..lane].iter().flatten().any(|earlier| earlier.same_key(note)) { continue; }
            if owners(&self.notes, note) == 0 || restart[lane] {
                message(emit, &[0x90 | note.channel, note.key, note.velocity])?;
            }
        }
        self.notes = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use leviathan_core::{FillCondition, NoteCell, Pattern, SongPlayer};

    fn config(clock: bool) -> Config {
        Config { clock, channels: core::array::from_fn(|lane| Some(lane as u8)), offset_ms: 0 }
    }

    fn engine() -> EngineConfig {
        EngineConfig { sample_rate: 960.0, bpm: 120.0, ..EngineConfig::default() }
    }

    fn frame(sample: u64, beat: f64) -> CvFrame {
        CvFrame { run_v: 10.0, sample_position: sample, beat, ..CvFrame::default() }
    }

    fn observe(sequence: &mut Sequence, config: Config, cv: CvFrame, retrigger: bool, mask: u8) -> Vec<Vec<u8>> {
        let mut messages = Vec::new();
        sequence.observe(config, &cv, retrigger, mask, &engine(), |bytes| {
            messages.push(bytes.to_vec()); true
        }).unwrap();
        messages
    }

    #[test]
    fn clock_has_24_pulses_per_global_beat_across_short_pattern_loops() {
        let pattern = Pattern { length: 1, ..Pattern::default() };
        let mut player = SongPlayer::new(engine());
        player.evaluator.playing = true;
        let mut sequence = Sequence::default();
        let mut messages = Vec::new();
        for sample in 0..960 {
            let (cv, retrigger) = player.step_sample(core::slice::from_ref(&pattern));
            for message in observe(&mut sequence, config(true), cv, retrigger, 0x3f) {
                messages.push((sample, message));
            }
        }
        let pulses: Vec<_> = messages.iter().filter(|(_, bytes)| bytes == &[0xf8]).map(|(sample, _)| *sample).collect();
        assert_eq!(pulses, (0..48).map(|tick| tick * 20).collect::<Vec<_>>());
        assert_eq!(messages.iter().filter(|(_, bytes)| bytes == &[0xfa]).count(), 1);
        assert!(!messages.iter().any(|(_, bytes)| matches!(bytes[0], 0xf2 | 0xfb | 0xfc)));
    }

    #[test]
    fn pause_resume_keeps_pulse_ordinal_and_tempo_changes_keep_phase() {
        let pattern = Pattern::default();
        let mut player = SongPlayer::new(engine());
        player.evaluator.playing = true;
        let mut sequence = Sequence::default();
        for _ in 0..11 {
            let (cv, retrigger) = player.step_sample(core::slice::from_ref(&pattern));
            observe(&mut sequence, config(true), cv, retrigger, 0x3f);
        }
        player.evaluator.playing = false;
        let paused = player.step_sample(core::slice::from_ref(&pattern)).0;
        assert_eq!(paused.beat, 0.0);
        assert_eq!(observe(&mut sequence, config(true), paused, false, 0x3f), [vec![0xfc]]);
        assert!(observe(&mut sequence, config(true), paused, false, 0x3f).is_empty());
        player.evaluator.playing = true;
        let resumed = player.step_sample(core::slice::from_ref(&pattern)).0;
        assert_eq!(observe(&mut sequence, config(true), resumed, false, 0x3f), [vec![0xfb]]);
        player.evaluator.config.bpm = 60.0;
        let mut pulses = Vec::new();
        for index in 0..40 {
            let cv = player.step_sample(core::slice::from_ref(&pattern)).0;
            if observe(&mut sequence, config(true), cv, false, 0x3f).contains(&vec![0xf8]) { pulses.push(index); }
        }
        // Beat 12/480 is preserved when changing tempo; the remaining 8/480
        // to tick 1 now takes 16 samples. No pulse is repeated on resume.
        assert_eq!(pulses, [16]);
    }

    #[test]
    fn the_seventh_and_eighth_lanes_send_notes_on_their_own_channels() {
        let mut config = config(false);
        config.channels = [None; NUM_LANES];
        config.channels[6] = Some(6);
        config.channels[7] = Some(7);
        let mut sequence = Sequence::default();
        let mut cv = frame(0, 0.0);
        cv.gate_v[6..].fill(10.0);
        cv.velocity_v[6..].fill(10.0);
        assert_eq!(observe(&mut sequence, config, cv, false, 0xff), [vec![0x96, 60, 127], vec![0x97, 60, 127]]);
        cv.sample_position += 1;
        assert_eq!(observe(&mut sequence, config, cv, false, 0x7f), [vec![0x87, 60, 0]], "muting lane 8 releases its note");
    }

    #[test]
    fn same_channel_key_has_one_owner_group_and_solo_retrigger_still_works() {
        let mut config = config(false);
        config.channels[1] = Some(0);
        let mut sequence = Sequence::default();
        let mut cv = frame(0, 0.0);
        cv.gate_v[..2].fill(10.0);
        cv.velocity_v[..2].fill(10.0);
        assert_eq!(observe(&mut sequence, config, cv, false, 0x3f), [vec![0x90, 60, 127]]);
        cv.sample_position += 1;
        cv.retrigger_mask = 1;
        assert!(observe(&mut sequence, config, cv, false, 0x3f).is_empty());
        cv.sample_position += 1;
        cv.gate_v[0] = 0.0;
        cv.retrigger_mask = 2;
        assert!(observe(&mut sequence, config, cv, false, 0x3f).is_empty());
        cv.sample_position += 1;
        assert_eq!(observe(&mut sequence, config, cv, false, 0x3f), [vec![0x80, 60, 0], vec![0x90, 60, 127]]);
        cv.sample_position += 1;
        cv.gate_v[1] = 0.0;
        assert_eq!(observe(&mut sequence, config, cv, false, 0x3f), [vec![0x80, 60, 0]]);
    }

    #[test]
    fn mute_pitch_change_velocity_zero_and_boundary_attacks_are_explicit() {
        let mut sequence = Sequence::default();
        let config = config(false);
        let mut cv = frame(0, 0.0);
        cv.gate_v[0] = 10.0;
        cv.velocity_v[0] = 64.0 / 127.0 * 10.0;
        assert_eq!(observe(&mut sequence, config, cv, false, 0x3f), [vec![0x90, 60, 64]]);
        cv.sample_position += 1;
        assert_eq!(observe(&mut sequence, config, cv, false, 0x3e), [vec![0x80, 60, 0]]);
        cv.sample_position += 1;
        assert_eq!(observe(&mut sequence, config, cv, false, 0x3f), [vec![0x90, 60, 64]]);
        cv.sample_position += 1;
        cv.pitch_v[0] = 0.5;
        assert_eq!(observe(&mut sequence, config, cv, false, 0x3f), [vec![0x80, 60, 0], vec![0x90, 66, 64]]);
        cv.sample_position += 1;
        assert_eq!(observe(&mut sequence, config, cv, true, 0x3f), [vec![0x80, 66, 0], vec![0x90, 66, 64]]);
        cv.sample_position += 1;
        cv.velocity_v[0] = 0.0;
        assert_eq!(observe(&mut sequence, config, cv, false, 0x3f), [vec![0x80, 66, 0]]);
    }

    #[test]
    fn score_probability_fill_and_ratchets_are_taken_from_evaluated_gates() {
        let mut pattern = Pattern { length: 1, ..Pattern::default() };
        pattern.lanes[0][0] = NoteCell { active: true, midi: 67, retrig: 4, gate_fraction: 1.0, ..NoteCell::default() };
        pattern.lanes[1][0] = NoteCell { probability: 0, ..pattern.lanes[0][0] };
        pattern.lanes[2][0] = NoteCell { fill: FillCondition::WhenFill, ..pattern.lanes[0][0] };
        let mut player = SongPlayer::new(engine());
        player.evaluator.playing = true;
        let mut sequence = Sequence::default();
        let mut attacks = Vec::new();
        for sample in 0..120 {
            let (cv, retrigger) = player.step_sample(core::slice::from_ref(&pattern));
            for message in observe(&mut sequence, config(false), cv, retrigger, 0x3f) {
                if message[0] & 0xf0 == 0x90 { attacks.push((sample, message)); }
            }
        }
        assert_eq!(attacks.iter().map(|(sample, _)| *sample).collect::<Vec<_>>(), [0, 30, 60, 90]);
        assert!(attacks.iter().all(|(_, message)| message[0] == 0x90 && message[1] == 67));
    }

    #[test]
    fn fresh_nonzero_position_is_floor_quantized_without_an_early_clock() {
        let mut sequence = Sequence::default();
        let messages = observe(&mut sequence, config(true), frame(400, 0.4375), false, 0x3f);
        assert_eq!(messages, [vec![0xf2, 1, 0], vec![0xfb]]);
        assert!(observe(&mut sequence, config(true), frame(401, 0.44), false, 0x3f).is_empty());
        assert_eq!(observe(&mut sequence, config(true), frame(402, 11.0 / 24.0), false, 0x3f), [vec![0xf8]]);
    }

    #[test]
    fn position_overflow_and_audio_discontinuities_fail_without_clock_bursts() {
        for beat in [4096.0, f64::NAN, f64::INFINITY, -1.0] {
            let mut sequence = Sequence::default();
            let mut messages = Vec::new();
            let result = sequence.observe(config(true), &frame(0, beat), false, 0x3f, &engine(), |bytes| {
                messages.push(bytes.to_vec()); true
            });
            assert_eq!(result, Err(SequenceError::InvalidPosition));
            assert!(messages.is_empty());
        }
        for cv in [frame(2, 0.01), frame(1, 0.1)] {
            let mut sequence = Sequence::default();
            observe(&mut sequence, config(true), frame(0, 0.0), false, 0x3f);
            let mut messages = Vec::new();
            let result = sequence.observe(config(true), &cv, false, 0x3f, &engine(), |bytes| {
                messages.push(bytes.to_vec()); true
            });
            assert_eq!(result, Err(SequenceError::ClockDiscontinuity));
            assert!(messages.is_empty());
        }
    }

    #[test]
    fn a_running_song_may_pass_spp_range_and_resume_without_wrapping_position() {
        let mut sequence = Sequence::default();
        for sample in 0..16 {
            observe(&mut sequence, config(true), frame(sample, 4095.75 + sample as f64 / 48.0), false, 0x3f);
        }
        let paused = CvFrame::default();
        assert_eq!(observe(&mut sequence, config(true), paused, false, 0x3f), [vec![0xfc]]);
        let resumed = observe(&mut sequence, config(true), frame(16, 4095.75 + 16.0 / 48.0), false, 0x3f);
        assert_eq!(resumed, [vec![0xfb], vec![0xf8]]);
    }

    #[test]
    fn pitch_zero_and_voltage_scale_convert_the_sounding_note() {
        let engine = EngineConfig { pitch_zero: 48, key_offset: 7, v_high: 5.0, ..engine() };
        let mut cv = frame(0, 0.0);
        cv.gate_v[0] = 5.0;
        // The evaluator already applied key offset/transpose to pitch_v.
        cv.pitch_v[0] = 19.0 / 12.0;
        cv.velocity_v[0] = 5.0;
        let note = note_for_lane(config(false), &cv, 0, 0x3f, &engine).unwrap();
        assert_eq!((note.key, note.velocity), (67, 127));
        cv.pitch_v[0] = f32::NAN;
        assert!(note_for_lane(config(false), &cv, 0, 0x3f, &engine).is_none());
    }
}
