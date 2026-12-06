// SPDX-License-Identifier: BSD-3-Clause
//! CZ-5000-inspired performance layer over exactly two of Leviathan's native
//! uPD933 cores. Each core allocates four dual-line note slots and retains the
//! complete eight-stage DCO/DCW/DCA tone envelopes. The shared chip buses use
//! native 40 kHz processing and the existing sinc reconstruction.
//!
//! One Gate/CV input rotates eight dual-line slots, allowing release tails to
//! overlap. It does not address independently held polyphonic chord notes or
//! emulate a full hardware keyboard/sequencer. Multi is a pulse-divider extension.
//! The optional chorus is a separate MN3209-inspired fractional-delay model.

use crate::cz_env::{CzEnvController, CzTonePatch};
use crate::mn3209_chorus::{Mn3209Chorus, Mn3209Params};
use crate::upd933::{
    decode_irq_status, fast_exp2_f32, hz_to_pitch_reg, mod_reg_for_even_voice, CzSincResampler,
    Upd933Core, Upd933IrqCallback, LINE_PAIRS, MASTER_CLOCK_HZ, VOICE_COUNT,
};

pub const VOICES_PER_CHIP: usize = 4;
pub const CZ5000_DUAL_VOICES: usize = 8;
pub const UPD933_SAMPLE_RATE_HZ: f32 = 40_000.0;
const CONTROL_TICK_SAMPLES: u8 = 64;
const CHIP_OUTPUT_SCALE: f32 = 1.0 / 8.0;

#[inline]
fn finite(value: f32, fallback: f32) -> f32 {
    if value.is_finite() {
        value
    } else {
        fallback
    }
}

#[inline]
fn host_rate(rate: f32) -> f32 {
    finite(rate, 48_000.0).clamp(8_000.0, 384_000.0)
}

#[inline]
fn note_hz(note: f32) -> f32 {
    261.625_58 * fast_exp2_f32((note.clamp(0.0, 127.0) - 60.0) / 12.0)
}

/// Shared full-tone validation used by graph and project preflight. Raw SysEx
/// codes remain intact; this does not canonicalize or flatten envelope stages.
pub fn valid_tone(tone: &CzTonePatch) -> bool {
    let max = if tone.raw_hw_codes { 127 } else { 99 };
    tone.mode <= 3
        && (-1..=1).contains(&tone.octave)
        && matches!(tone.detune_sign, -1 | 1)
        && tone.detune_semi <= 47
        && tone.detune_fine <= 60
        && tone.mod_mode <= 2
        && tone.chip_pitch_mod <= 3
        && tone.vib_wave <= 3
        && tone.vib_delay <= 99
        && tone.vib_rate <= 99
        && tone.vib_depth <= 99
        && tone.line.iter().all(|line| {
            line.wave <= 7
                && line.second_wave <= 7
                && line.window <= 7
                && line.dca_key <= 9
                && line.dcw_key <= 9
                && line.env.iter().all(|env| {
                    env.end <= 7
                        && env.sustain >= -1
                        && (env.sustain < 0 || (env.sustain as u8) < env.end)
                        && env
                            .rate
                            .iter()
                            .chain(env.level.iter())
                            .all(|value| *value <= max)
                })
        })
}

/// Neutral values of the existing CZPD macro instrument. Enhanced Tone Mix
/// treats these as offsets from each authored full tone, rather than replacing
/// its eight-stage contours with the macro voice's attack/decay/release shape.
pub const TRACKER_MACRO_NEUTRAL: [f32; 8] = [0.06, 0.38, 0.72, 0.34, 0.08, 0.28, 0.0, 0.55];

/// Derive an optional live overlay without changing stage counts, sustain
/// indices, line allocation, DCO contours, vibrato, or the stored patch.
///
/// P0 selects Line 1's primary wave/window when it moves from its neutral
/// value. P1 scales Line 2 DCA levels relative to 0.38 and selects
/// its primary wave above 0.5. P2 scales DCW levels relative to 0.72. P3 trims
/// post-attack DCW rates; P4 trims the first DCA rate; P5 trims post-sustain
/// DCA rates (or the final stage for a one-shot). Larger time controls slow
/// those rates. P6, when nonzero, selects clean/ring/noise thirds. P7 offsets
/// authored detune by two semitones across its full range. Discrete hardware
/// values are quantized; alternate waves and all eight authored stages remain.
/// A zero depth, neutral controls, or nonfinite controls preserve the base.
pub fn tracker_macro_tone(authored: &CzTonePatch, params: &[f32; 8], depth: f32) -> CzTonePatch {
    let depth = finite(depth, 0.0).clamp(0.0, 1.0);
    if depth == 0.0 {
        return *authored;
    }
    let p: [f32; 8] = core::array::from_fn(|i| {
        let neutral = TRACKER_MACRO_NEUTRAL[i];
        neutral + (finite(params[i], neutral).clamp(0.0, 1.0) - neutral) * depth
    });
    if p == TRACKER_MACRO_NEUTRAL {
        return *authored;
    }
    let mut tone = *authored;
    let max = if tone.raw_hw_codes { 127 } else { 99 };
    let wave_a = ((p[0] * 8.0) as usize).min(7);
    if p[0] != TRACKER_MACRO_NEUTRAL[0] {
        let (wave, window) = crate::upd933::czpd_wave_and_window(wave_a);
        tone.line[0].wave = wave;
        tone.line[0].window = window;
    }
    if p[1] > 0.5 {
        let choice = (((p[1] * 2.0 - 1.0) * 8.0) as usize).min(7);
        let (wave, window) = crate::upd933::czpd_wave_and_window(choice);
        tone.line[1].wave = wave;
        tone.line[1].window = window;
    }
    let dca_scale = p[1].min(0.5) / TRACKER_MACRO_NEUTRAL[1];
    let dcw_scale = p[2] / TRACKER_MACRO_NEUTRAL[2];
    let dcw_trim = macro_rate_trim(TRACKER_MACRO_NEUTRAL[3] - p[3]);
    let attack_trim = macro_rate_trim(TRACKER_MACRO_NEUTRAL[4] - p[4]);
    let release_trim = macro_rate_trim(TRACKER_MACRO_NEUTRAL[5] - p[5]);
    for (line_index, line) in tone.line.iter_mut().enumerate() {
        for level in &mut line.env[1].level {
            *level = ((f32::from(*level) * dcw_scale + 0.5) as u8).min(max);
        }
        if line_index == 1 {
            for level in &mut line.env[2].level {
                *level = ((f32::from(*level) * dca_scale + 0.5) as u8).min(max);
            }
        }
        for stage in 1..=usize::from(line.env[1].end.min(7)) {
            line.env[1].rate[stage] = macro_rate(line.env[1].rate[stage], dcw_trim, max);
        }
        line.env[2].rate[0] = macro_rate(line.env[2].rate[0], attack_trim, max);
        let end = usize::from(line.env[2].end.min(7));
        let release_start = line.env[2]
            .sustain_step()
            .map_or(end, |stage| usize::from(stage).saturating_add(1));
        for stage in release_start..=end {
            line.env[2].rate[stage] = macro_rate(line.env[2].rate[stage], release_trim, max);
        }
    }
    if p[6] > 0.0 {
        tone.mod_mode = ((p[6] * 3.0) as u8).min(2);
        tone.chip_pitch_mod = 0;
    }
    let delta = signed_round((p[7] - TRACKER_MACRO_NEUTRAL[7]) * 120.0);
    if delta != 0 {
        let signed = i16::from(tone.detune_sign)
            * (i16::from(tone.detune_semi) * 60 + i16::from(tone.detune_fine));
        let detune = (signed + delta).clamp(-2880, 2880);
        let magnitude = detune.unsigned_abs();
        tone.detune_sign = if detune < 0 { -1 } else { 1 };
        tone.detune_semi = (magnitude / 60).min(47) as u8;
        tone.detune_fine = (magnitude - u16::from(tone.detune_semi) * 60) as u8;
    }
    tone
}

fn signed_round(value: f32) -> i16 {
    (value + if value >= 0.0 { 0.5 } else { -0.5 }) as i16
}

fn macro_rate_trim(offset: f32) -> i16 {
    signed_round(offset * 48.0)
}

fn macro_rate(rate: u8, trim: i16, max: u8) -> u8 {
    (i16::from(rate) + trim).clamp(0, i16::from(max)) as u8
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Cz5000PlayMode {
    #[default]
    Poly8Normal = 0,
    ToneMix4Stack = 1,
    KeySplit = 2,
    Multi8Polyrhythm = 3,
}

impl Cz5000PlayMode {
    pub const ALL: [Self; 4] = [
        Self::Poly8Normal,
        Self::ToneMix4Stack,
        Self::KeySplit,
        Self::Multi8Polyrhythm,
    ];
    pub const fn label(self) -> &'static str {
        match self {
            Self::Poly8Normal => "8-slot dual-line allocation",
            Self::ToneMix4Stack => "4-slot Tone Mix (A + B)",
            Self::KeySplit => "Key Split (lower A / upper B)",
            Self::Multi8Polyrhythm => "8-slot pulse dividers",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cz5000PerfRegs {
    pub mode: Cz5000PlayMode,
    pub split_note: u8,
    pub chip_a_octave: i8,
    pub chip_b_octave: i8,
    pub tone_a_level: f32,
    pub tone_b_level: f32,
    pub tone_b_detune_cents: f32,
    pub chip_pan_spread: f32,
    pub vel_to_dcw: f32,
    pub vel_to_dca: f32,
    pub track_loop_lens: [u8; 8],
    /// Explicit per-slot intervals in semitones; no hidden chord transposition.
    pub track_transpose: [i8; 8],
    pub track_enabled: u8,
    /// A connected byte maps 0..255 to -1..1, multiplied by this DCW depth.
    pub bytebus_dcw_depth: f32,
    /// An opt-in B7 rising edge resets divider phase, never note/chorus state.
    pub bytebus_reset_dividers: bool,
    pub chorus: Mn3209Params,
}

impl Default for Cz5000PerfRegs {
    fn default() -> Self {
        Self {
            mode: Cz5000PlayMode::Poly8Normal,
            split_note: 60,
            chip_a_octave: 0,
            chip_b_octave: 0,
            tone_a_level: 1.0,
            tone_b_level: 1.0,
            tone_b_detune_cents: 0.0,
            chip_pan_spread: 0.0,
            vel_to_dcw: 0.0,
            vel_to_dca: 0.0,
            track_loop_lens: [8, 6, 5, 7, 4, 3, 12, 16],
            track_transpose: [0; 8],
            track_enabled: 0xff,
            bytebus_dcw_depth: 0.175,
            bytebus_reset_dividers: false,
            chorus: Mn3209Params::default(),
        }
    }
}

impl Cz5000PerfRegs {
    pub fn sanitized(mut self) -> Self {
        self.split_note = self.split_note.clamp(24, 96);
        self.chip_a_octave = self.chip_a_octave.clamp(-2, 2);
        self.chip_b_octave = self.chip_b_octave.clamp(-2, 2);
        self.tone_a_level = finite(self.tone_a_level, 1.0).clamp(0.0, 1.0);
        self.tone_b_level = finite(self.tone_b_level, 1.0).clamp(0.0, 1.0);
        self.tone_b_detune_cents = finite(self.tone_b_detune_cents, 0.0).clamp(-50.0, 50.0);
        self.chip_pan_spread = finite(self.chip_pan_spread, 0.0).clamp(0.0, 1.0);
        self.vel_to_dcw = finite(self.vel_to_dcw, 0.0).clamp(0.0, 1.0);
        self.vel_to_dca = finite(self.vel_to_dca, 0.0).clamp(0.0, 1.0);
        self.bytebus_dcw_depth = finite(self.bytebus_dcw_depth, 0.0).clamp(0.0, 1.0);
        for length in &mut self.track_loop_lens {
            *length = (*length).clamp(1, 16);
        }
        for interval in &mut self.track_transpose {
            *interval = (*interval).clamp(-24, 24);
        }
        self.chorus = self.chorus.sanitized();
        self
    }

    pub fn is_valid(&self) -> bool {
        *self == self.sanitized()
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Slot {
    midi_note: f32,
    velocity_dca: f32,
    velocity_dcw: f32,
    age: u32,
    vib_phase: f32,
    initialized: bool,
}

#[derive(Clone, Copy, Debug)]
struct Controllers {
    slots: [CzEnvController; VOICES_PER_CHIP],
}

impl Default for Controllers {
    fn default() -> Self {
        Self {
            slots: [CzEnvController::default(); VOICES_PER_CHIP],
        }
    }
}

impl Upd933IrqCallback for Controllers {
    fn on_irq_change(&mut self, state: u8) {
        if state != 0 {
            for ctrl in &mut self.slots {
                ctrl.irq_edges = ctrl.irq_edges.wrapping_add(1);
            }
        }
    }

    fn on_irq_service(&mut self, chip: &mut Upd933Core) {
        chip.cs_set_line(0);
        for _ in 0..32 {
            let Some((kind, voice)) = decode_irq_status(chip.read_byte()) else {
                break;
            };
            let slot = if voice & 1 == 0 {
                voice / 2
            } else {
                ((voice + 3) & 7) / 2
            };
            self.slots[slot].service_decoded_irq(chip, kind, voice);
        }
        chip.cs_set_line(1);
    }
}

/// One actual eight-line uPD933 core, four complete tone-envelope controllers,
/// and one shared resampler. It does not instantiate a core per note.
#[derive(Clone, Copy, Debug)]
pub struct Cz5000ChipHalf {
    pub chip: Upd933Core,
    controllers: Controllers,
    slots: [Slot; VOICES_PER_CHIP],
    resampler: CzSincResampler,
    divider: u8,
}

impl Default for Cz5000ChipHalf {
    fn default() -> Self {
        Self {
            chip: Upd933Core::new(MASTER_CLOCK_HZ),
            controllers: Controllers::default(),
            slots: [Slot::default(); VOICES_PER_CHIP],
            resampler: CzSincResampler::NEW,
            divider: 0,
        }
    }
}

impl Cz5000ChipHalf {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn active(&self) -> bool {
        self.controllers
            .slots
            .iter()
            .any(|ctrl| ctrl.is_sounding(&self.chip))
            || !self.resampler.history_empty()
    }

    fn configure_bindings(&mut self, slot: usize, tone: CzTonePatch) {
        let (odd, even) = LINE_PAIRS[slot];
        let ctrl = &mut self.controllers.slots[slot];
        let gain = (self.slots[slot].velocity_dca * 256.0 + 0.5) as u16;
        ctrl.tone = tone;
        ctrl.dcw_scale_q8 = (self.slots[slot].velocity_dcw * 256.0 + 0.5) as u16;
        ctrl.semitones_above_c4 = self.slots[slot].midi_note - 60.0;
        ctrl.bind_voice(odd, Some(if tone.mode == 1 { 1 } else { 0 }), gain);
        ctrl.bind_voice(
            even,
            match tone.mode {
                2 => Some(0),
                3 => Some(1),
                _ => None,
            },
            gain,
        );
        if tone.mode < 2 {
            self.chip.dca[even].current = 0;
            self.chip.write_reg(even as u8, 0x0080);
        }
    }

    pub fn trigger_slot(
        &mut self,
        slot: usize,
        midi_note: f32,
        velocity_dca: f32,
        velocity_dcw: f32,
        tone: &CzTonePatch,
    ) {
        if slot >= VOICES_PER_CHIP {
            return;
        }
        if !midi_note.is_finite()
            || !velocity_dca.is_finite()
            || velocity_dca <= 0.0
            || !valid_tone(tone)
        {
            self.release_slot(slot);
            return;
        }
        let was_silent = !self.controllers.slots[slot].is_sounding(&self.chip);
        self.slots[slot] = Slot {
            midi_note: midi_note.clamp(0.0, 127.0),
            velocity_dca: finite(velocity_dca, 0.0).clamp(0.0, 1.0),
            velocity_dcw: finite(velocity_dcw, 0.0).clamp(0.0, 1.0),
            initialized: true,
            ..Slot::default()
        };
        self.configure_bindings(slot, *tone);
        self.controllers.slots[slot].note_on(&mut self.chip, was_silent);
        self.configure_registers();
        self.update_pitch(slot);
    }

    pub fn release_slot(&mut self, slot: usize) {
        if slot < VOICES_PER_CHIP {
            self.controllers.slots[slot].note_off(&mut self.chip);
        }
    }

    pub fn set_slot_pitch(&mut self, slot: usize, midi_note: f32) {
        if slot >= VOICES_PER_CHIP || !midi_note.is_finite() {
            return;
        }
        let midi_note = midi_note.clamp(0.0, 127.0);
        if self.slots[slot].midi_note != midi_note {
            self.slots[slot].midi_note = midi_note;
            self.controllers.slots[slot].semitones_above_c4 = self.slots[slot].midi_note - 60.0;
            self.controllers.slots[slot].refresh_active_segments(&mut self.chip);
            self.update_pitch(slot);
        }
    }

    fn update_tone(&mut self, tone: &CzTonePatch) {
        let mut changed = false;
        for slot in 0..VOICES_PER_CHIP {
            if !self.slots[slot].initialized || self.controllers.slots[slot].tone == *tone {
                continue;
            }
            let old_mode = self.controllers.slots[slot].tone.mode;
            let held = self.controllers.slots[slot].gate_high;
            self.configure_bindings(slot, *tone);
            if old_mode != tone.mode {
                // A line-allocation change restarts a held pair. A released
                // pair is cleared rather than acquiring an unsolicited attack.
                let (odd, even) = LINE_PAIRS[slot];
                for voice in [odd, even] {
                    self.chip.dca[voice].current = 0;
                    self.chip.write_reg(voice as u8, 0x0080);
                }
                self.controllers.slots[slot].reset();
                if held {
                    self.controllers.slots[slot].note_on(&mut self.chip, true);
                }
            } else {
                self.controllers.slots[slot].refresh_active_segments(&mut self.chip);
            }
            self.update_pitch(slot);
            changed = true;
        }
        if changed {
            self.configure_registers();
        }
    }

    fn configure_registers(&mut self) {
        let mut words = [0u16; VOICE_COUNT];
        for slot in 0..VOICES_PER_CHIP {
            let tone = &self.controllers.slots[slot].tone;
            let (odd, even) = LINE_PAIRS[slot];
            let a = if tone.mode == 1 { 1 } else { 0 };
            let b = if tone.mode == 2 { 0 } else { 1 };
            words[odd] = tone.line[a].wave_register_word();
            words[even] = tone.line[b].wave_register_word();
        }
        for slot in 0..VOICES_PER_CHIP {
            let tone = &self.controllers.slots[slot].tone;
            let even = LINE_PAIRS[slot].1;
            let mut bits = match tone.mod_mode {
                1 => 0x0020,
                2 => 0x0018,
                _ => 0,
            };
            if tone.chip_pitch_mod != 0 {
                bits = (bits & 0x0020) | (u16::from(tone.chip_pitch_mod) << 3);
            }
            if tone.mute_other {
                bits |= 0x0004;
            }
            // Even waveform registers also configure the PREVIOUS pair's
            // modulation. Merge both fields before any write.
            words[usize::from(mod_reg_for_even_voice(even) - 0x68)] |= bits;
        }
        for (voice, word) in words.into_iter().enumerate() {
            let reg = 0x68 + voice as u8;
            if self.chip.read_reg_shadow(reg) != word {
                self.chip.write_reg(reg, word);
            }
        }
    }

    fn update_pitch(&mut self, slot: usize) {
        let tone = &self.controllers.slots[slot].tone;
        let note = &self.slots[slot];
        let delay = vibrato_delay(tone);
        let wave = if tone.vib_depth == 0 || note.age < delay {
            0.0
        } else {
            let phase = note.vib_phase;
            match tone.vib_wave {
                0 => 1.0 - 4.0 * (phase - 0.5).abs(),
                1 => 2.0 * phase - 1.0,
                2 => 1.0 - 2.0 * phase,
                _ => {
                    if phase < 0.5 {
                        1.0
                    } else {
                        -1.0
                    }
                }
            }
        };
        let vibrato = wave * (f32::from(tone.vib_depth) / 99.0) * 1.5;
        let base = note.midi_note + f32::from(tone.octave) * 12.0 + vibrato;
        let detune = f32::from(tone.detune_sign)
            * (f32::from(tone.detune_semi) + f32::from(tone.detune_fine) / 60.0);
        let (odd, even) = LINE_PAIRS[slot];
        for (voice, midi) in [(odd, base), (even, base + detune)] {
            let pitch = hz_to_pitch_reg(note_hz(midi));
            if self.chip.voices[voice].pitch != pitch {
                self.chip.write_reg(0x60 + voice as u8, pitch);
            }
        }
    }

    pub fn render(&mut self, tone: &CzTonePatch, dcw_offset: f32, sample_rate: f32) -> f32 {
        if !valid_tone(tone) {
            self.reset();
            return 0.0;
        }
        self.update_tone(tone);
        if !self.active() {
            return 0.0;
        }
        let offset = (finite(dcw_offset, 0.0).clamp(-1.0, 1.0) * 1023.0) as i16;
        let offsets = [offset; VOICE_COUNT];
        // Split the resampler borrow while clocking all eight lines together.
        let mut resampler = self.resampler;
        let output = resampler.step_with_scale(host_rate(sample_rate), CHIP_OUTPUT_SCALE, || {
            for slot in &mut self.slots {
                if slot.initialized {
                    slot.age = slot.age.saturating_add(1);
                }
            }
            self.divider = self.divider.wrapping_add(1);
            if self.divider >= CONTROL_TICK_SAMPLES {
                self.divider = 0;
                for slot in 0..VOICES_PER_CHIP {
                    let tone = &self.controllers.slots[slot].tone;
                    if self.slots[slot].initialized
                        && tone.vib_depth > 0
                        && self.slots[slot].age >= vibrato_delay(tone)
                    {
                        let frequency = 0.1 * fast_exp2_f32(f32::from(tone.vib_rate) / 13.0);
                        let phase = self.slots[slot].vib_phase
                            + frequency * f32::from(CONTROL_TICK_SAMPLES) / UPD933_SAMPLE_RATE_HZ;
                        self.slots[slot].vib_phase = phase - (phase as u32) as f32;
                    }
                    self.update_pitch(slot);
                }
            }
            self.chip
                .tick_sample_with_dcw_offsets(&mut self.controllers, &offsets)
        });
        self.resampler = resampler;
        output
    }
}

fn vibrato_delay(tone: &CzTonePatch) -> u32 {
    if tone.vib_delay == 0 {
        0
    } else {
        (0.01 * fast_exp2_f32(f32::from(tone.vib_delay) * 0.1) * UPD933_SAMPLE_RATE_HZ) as u32
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Cz5000FrameOut {
    pub stereo: [f32; 2],
    /// Host-rate reconstruction of the native 40 kHz buses, before chorus.
    pub dry_40k: [f32; 2],
    /// Chip B before its performance level and stereo spread.
    pub chip_b_tap: f32,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Cz5000Synth {
    pub chip_a: Cz5000ChipHalf,
    pub chip_b: Cz5000ChipHalf,
    pub chorus: Mn3209Chorus,
    rr_poly8: u8,
    rr_stack4: u8,
    rr_lower: u8,
    rr_upper: u8,
    held: u8,
    prev_gate_hi: bool,
    prev_bus_reset: bool,
    last_mode: Option<Cz5000PlayMode>,
    step_counters: [u8; 8],
}

impl Cz5000Synth {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn reset_dividers(&mut self) {
        self.step_counters = [0; 8];
    }

    pub fn note_off(&mut self) {
        for slot in 0..VOICES_PER_CHIP {
            if self.held & (1 << slot) != 0 {
                self.chip_a.release_slot(slot);
            }
            if self.held & (1 << (slot + 4)) != 0 {
                self.chip_b.release_slot(slot);
            }
        }
        self.held = 0;
    }

    fn select_mode(&mut self, mode: Cz5000PlayMode) {
        if self.last_mode.is_some_and(|previous| previous != mode) {
            self.reset();
        }
        self.last_mode = Some(mode);
    }

    /// Attack for the single Gate/CV event source. Releases the preceding
    /// event's held slots before allocating this one; earlier release tails
    /// remain active until their slots are reused. In Multi, a slot not due on
    /// this pulse enters release. This is not a per-note polyphonic MIDI API.
    pub fn note_on(
        &mut self,
        midi_note: f32,
        velocity: f32,
        tone_a: &CzTonePatch,
        tone_b: &CzTonePatch,
        perf: &Cz5000PerfRegs,
    ) {
        let perf = perf.sanitized();
        self.select_mode(perf.mode);
        self.note_off();
        if !midi_note.is_finite()
            || !velocity.is_finite()
            || velocity <= 0.0
            || !valid_tone(tone_a)
            || !valid_tone(tone_b)
        {
            return;
        }
        let velocity = velocity.clamp(0.0, 1.0);
        let dca = 1.0 - perf.vel_to_dca + perf.vel_to_dca * velocity;
        let dcw = 1.0 - perf.vel_to_dcw + perf.vel_to_dcw * velocity;
        let note_a = midi_note + f32::from(perf.chip_a_octave) * 12.0;
        let note_b =
            midi_note + f32::from(perf.chip_b_octave) * 12.0 + perf.tone_b_detune_cents * 0.01;
        match perf.mode {
            Cz5000PlayMode::Poly8Normal => {
                let slot = usize::from(self.rr_poly8);
                self.rr_poly8 = (self.rr_poly8 + 1) & 7;
                if slot < 4 {
                    self.chip_a.trigger_slot(slot, note_a, dca, dcw, tone_a);
                } else {
                    self.chip_b.trigger_slot(slot - 4, note_a, dca, dcw, tone_a);
                }
                self.held = 1 << slot;
            }
            Cz5000PlayMode::ToneMix4Stack => {
                let slot = usize::from(self.rr_stack4);
                self.rr_stack4 = (self.rr_stack4 + 1) & 3;
                self.chip_a.trigger_slot(slot, note_a, dca, dcw, tone_a);
                self.chip_b.trigger_slot(slot, note_b, dca, dcw, tone_b);
                self.held = (1 << slot) | (1 << (slot + 4));
            }
            Cz5000PlayMode::KeySplit => {
                if midi_note < f32::from(perf.split_note) {
                    let slot = usize::from(self.rr_lower);
                    self.rr_lower = (self.rr_lower + 1) & 3;
                    self.chip_a.trigger_slot(slot, note_a, dca, dcw, tone_a);
                    self.held = 1 << slot;
                } else {
                    let slot = usize::from(self.rr_upper);
                    self.rr_upper = (self.rr_upper + 1) & 3;
                    self.chip_b.trigger_slot(slot, note_b, dca, dcw, tone_b);
                    self.held = 1 << (slot + 4);
                }
            }
            Cz5000PlayMode::Multi8Polyrhythm => {
                for track in 0..8 {
                    let current = self.step_counters[track] % perf.track_loop_lens[track];
                    self.step_counters[track] = (current + 1) % perf.track_loop_lens[track];
                    if current != 0 || perf.track_enabled & (1 << track) == 0 {
                        continue;
                    }
                    let interval = f32::from(perf.track_transpose[track]);
                    if track < 4 {
                        self.chip_a
                            .trigger_slot(track, note_a + interval, dca, dcw, tone_a);
                    } else {
                        self.chip_b
                            .trigger_slot(track - 4, note_b + interval, dca, dcw, tone_b);
                    }
                    self.held |= 1 << track;
                }
            }
        }
    }

    fn update_held_pitch(&mut self, midi_a: f32, upper: Option<f32>, perf: &Cz5000PerfRegs) {
        let a = midi_a + f32::from(perf.chip_a_octave) * 12.0;
        let b = upper.unwrap_or(midi_a)
            + f32::from(perf.chip_b_octave) * 12.0
            + perf.tone_b_detune_cents * 0.01;
        for slot in 0..4 {
            if self.held & (1 << slot) != 0 {
                let transpose = if perf.mode == Cz5000PlayMode::Multi8Polyrhythm {
                    f32::from(perf.track_transpose[slot])
                } else {
                    0.0
                };
                self.chip_a.set_slot_pitch(slot, a + transpose);
            }
            if self.held & (1 << (slot + 4)) != 0 {
                let transpose = if perf.mode == Cz5000PlayMode::Multi8Polyrhythm {
                    f32::from(perf.track_transpose[slot + 4])
                } else {
                    0.0
                };
                self.chip_b.set_slot_pitch(
                    slot,
                    if perf.mode == Cz5000PlayMode::Poly8Normal {
                        a
                    } else {
                        b + transpose
                    },
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn step_patchbay(
        &mut self,
        tone_a: &CzTonePatch,
        tone_b: &CzTonePatch,
        perf: &Cz5000PerfRegs,
        gate_v: Option<f32>,
        voct_v: Option<f32>,
        dcw_cv: Option<f32>,
        upper_voct_cv: Option<f32>,
        chorus_cv: Option<f32>,
        bus_word: Option<u8>,
        sample_rate: f32,
    ) -> Cz5000FrameOut {
        self.step_patchbay_event(
            tone_a,
            tone_b,
            perf,
            gate_v,
            voct_v,
            dcw_cv,
            upper_voct_cv,
            chorus_cv,
            bus_word,
            sample_rate,
            false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn step_patchbay_event(
        &mut self,
        tone_a: &CzTonePatch,
        tone_b: &CzTonePatch,
        perf: &Cz5000PerfRegs,
        gate_v: Option<f32>,
        voct_v: Option<f32>,
        dcw_cv: Option<f32>,
        upper_voct_cv: Option<f32>,
        chorus_cv: Option<f32>,
        bus_word: Option<u8>,
        sample_rate: f32,
        retrigger: bool,
    ) -> Cz5000FrameOut {
        let perf = perf.sanitized();
        let previous_gate = self.prev_gate_hi;
        self.select_mode(perf.mode);
        if !valid_tone(tone_a) || !valid_tone(tone_b) {
            self.reset();
            return Cz5000FrameOut::default();
        }
        let bus_reset =
            perf.bytebus_reset_dividers && bus_word.is_some_and(|word| word & 0x80 != 0);
        if bus_reset && !self.prev_bus_reset {
            self.reset_dividers();
        }
        self.prev_bus_reset = bus_reset;
        let voltage = finite(gate_v.unwrap_or(0.0), 0.0);
        let gate = if previous_gate {
            voltage > 1.2
        } else {
            voltage > 2.5
        };
        let midi = 60.0 + finite(voct_v.unwrap_or(0.0), 0.0).clamp(-5.0, 5.0) * 12.0;
        let upper = upper_voct_cv
            .filter(|value| value.is_finite())
            .map(|value| 60.0 + value.clamp(-5.0, 5.0) * 12.0);
        if gate && (!self.prev_gate_hi || retrigger) {
            self.note_on(midi, (voltage * 0.1).clamp(0.0, 1.0), tone_a, tone_b, &perf);
        } else if !gate && self.prev_gate_hi {
            self.note_off();
        }
        if gate {
            self.update_held_pitch(midi, upper, &perf);
        }
        self.prev_gate_hi = gate;
        let bus = bus_word.map_or(0.0, |word| {
            (f32::from(word) / 127.5 - 1.0) * perf.bytebus_dcw_depth
        });
        let dcw = finite(dcw_cv.unwrap_or(0.0), 0.0).clamp(-5.0, 5.0) * 0.12 + bus;
        let rate = host_rate(sample_rate);
        let a = self.chip_a.render(tone_a, dcw, rate) * perf.tone_a_level;
        let b_raw = self.chip_b.render(
            if perf.mode == Cz5000PlayMode::Poly8Normal {
                tone_a
            } else {
                tone_b
            },
            dcw,
            rate,
        );
        let b = b_raw
            * if perf.mode == Cz5000PlayMode::Poly8Normal {
                perf.tone_a_level
            } else {
                perf.tone_b_level
            };
        let spread = perf.chip_pan_spread * 0.45;
        let dry = [
            a * (0.75 + spread) + b * (0.75 - spread),
            a * (0.75 - spread) + b * (0.75 + spread),
        ];
        let mut chorus = perf.chorus;
        if let Some(cv) = chorus_cv.filter(|value| value.is_finite()) {
            chorus.depth = (chorus.depth + cv * 0.1).clamp(0.0, 1.0);
        }
        let (stereo, _) = self.chorus.step_pair(dry, &chorus, rate);
        Cz5000FrameOut {
            stereo,
            dry_40k: dry,
            chip_b_tap: b_raw,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cz_env::{CzEnvSpec, CzPreset};

    #[test]
    fn tracker_macro_tone_with_zero_depth_returns_authored() {
        let mut authored = CzTonePatch::default();
        authored.mode = 3;
        let out = tracker_macro_tone(&authored, &[0.5_f32; 8], 0.0);
        assert_eq!(out.mode, authored.mode);
        assert_eq!(out.mute_other, authored.mute_other);
    }

    #[test]
    fn tracker_macro_tone_negative_depth_returns_authored() {
        let authored = CzTonePatch::default();
        let out = tracker_macro_tone(&authored, &[0.5_f32; 8], -1.0);
        assert_eq!(out.mode, authored.mode);
    }

    #[test]
    fn tracker_macro_tone_is_deterministic() {
        let authored = CzTonePatch::default();
        let params = [0.2_f32, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9];
        let a = tracker_macro_tone(&authored, &params, 0.8);
        let b = tracker_macro_tone(&authored, &params, 0.8);
        assert_eq!(a.mode, b.mode);
        assert_eq!(a.mute_other, b.mute_other);
        assert_eq!(a.mod_mode, b.mod_mode);
    }

    #[test]
    fn sanitized_perf_regs_clamps_out_of_range_values() {
        let mut regs = Cz5000PerfRegs::default();
        regs.split_note = 200;
        regs.chip_a_octave = 9;
        regs.chip_b_octave = -9;
        regs.tone_a_level = 5.0;
        regs.tone_b_level = -1.0;
        regs.tone_b_detune_cents = -1000.0;
        regs.chip_pan_spread = 2.0;
        regs.vel_to_dcw = -1.0;
        regs.vel_to_dca = 2.0;
        regs.bytebus_dcw_depth = 3.0;
        regs.track_loop_lens[0] = 0;
        regs.track_loop_lens[1] = 99;
        regs.track_transpose[0] = 100;
        regs.track_transpose[1] = -100;
        let s = regs.sanitized();
        assert!(s.split_note >= 24 && s.split_note <= 96);
        assert!(s.chip_a_octave >= -2 && s.chip_a_octave <= 2);
        assert!(s.chip_b_octave >= -2 && s.chip_b_octave <= 2);
        assert!(s.tone_a_level >= 0.0 && s.tone_a_level <= 1.0);
        assert!(s.tone_b_level >= 0.0 && s.tone_b_level <= 1.0);
        assert!(s.tone_b_detune_cents >= -50.0 && s.tone_b_detune_cents <= 50.0);
        assert!(s.chip_pan_spread >= 0.0 && s.chip_pan_spread <= 1.0);
        assert!(s.vel_to_dcw >= 0.0 && s.vel_to_dcw <= 1.0);
        assert!(s.vel_to_dca >= 0.0 && s.vel_to_dca <= 1.0);
        assert!(s.bytebus_dcw_depth >= 0.0 && s.bytebus_dcw_depth <= 1.0);
        assert!(s.track_loop_lens[0] >= 1 && s.track_loop_lens[0] <= 16);
        assert!(s.track_loop_lens[1] >= 1 && s.track_loop_lens[1] <= 16);
        assert!(s.track_transpose[0] >= -24 && s.track_transpose[0] <= 24);
        assert!(s.track_transpose[1] >= -24 && s.track_transpose[1] <= 24);
    }

    #[test]
    fn sanitized_perf_regs_replaces_non_finite_with_defaults() {
        let mut regs = Cz5000PerfRegs::default();
        regs.tone_a_level = f32::NAN;
        regs.tone_b_detune_cents = f32::INFINITY;
        regs.chip_pan_spread = f32::NEG_INFINITY;
        let s = regs.sanitized();
        assert!(s.tone_a_level.is_finite());
        assert!(s.tone_b_detune_cents.is_finite());
        assert!(s.chip_pan_spread.is_finite());
        assert_eq!(s.tone_a_level, 1.0);
        assert_eq!(s.tone_b_detune_cents, 0.0);
    }

    #[test]
    fn valid_tone_accepts_default_and_rejects_bad_mode() {
        let default = CzTonePatch::default();
        assert!(valid_tone(&default));
        let mut bad = CzTonePatch::default();
        bad.mode = 4;
        assert!(!valid_tone(&bad));
    }

    #[test]
    fn is_valid_true_for_already_sanitized_regs() {
        let regs = Cz5000PerfRegs {
            split_note: 60,
            chip_a_octave: 1,
            chip_b_octave: -1,
            tone_a_level: 0.5,
            tone_b_level: 0.75,
            tone_b_detune_cents: 12.0,
            chip_pan_spread: 0.25,
            vel_to_dcw: 0.5,
            vel_to_dca: 0.5,
            bytebus_dcw_depth: 0.5,
            ..Default::default()
        };
        assert!(regs.is_valid());
    }

    #[test]
    fn chip_half_active_false_after_reset() {
        let mut half = Cz5000ChipHalf::default();
        half.reset();
        assert!(!half.active());
    }

    #[test]
    fn note_on_with_invalid_velocity_or_note_is_safe() {
        let mut synth = Cz5000Synth::default();
        let tone = CzTonePatch::default();
        let perf = Cz5000PerfRegs::default();
        synth.note_on(60.0, 0.0, &tone, &tone, &perf);
        synth.note_on(60.0, -1.0, &tone, &tone, &perf);
        synth.note_on(60.0, f32::NAN, &tone, &tone, &perf);
        synth.note_on(f32::NAN, 0.5, &tone, &tone, &perf);
        synth.note_on(f32::INFINITY, 0.5, &tone, &tone, &perf);
    }

    #[test]
    fn reset_restores_fresh_state_and_note_on_still_works() {
        let mut synth = Cz5000Synth::default();
        let tone = CzTonePatch::default();
        let perf = Cz5000PerfRegs::default();
        synth.note_on(60.0, 0.8, &tone, &tone, &perf);
        synth.reset();
        synth.note_on(60.0, 0.8, &tone, &tone, &perf);
    }

    fn sustained_tone() -> CzTonePatch {
        let mut tone = CzTonePatch::default();
        tone.mode = 3;
        tone.detune_semi = 0;
        tone.detune_fine = 0;
        tone.vib_depth = 0;
        tone.mod_mode = 0;
        tone.chip_pitch_mod = 0;
        for line in &mut tone.line {
            line.wave = 0;
            line.second_wave = 0;
            line.window = 0;
            line.alternate = false;
            line.env[0] = CzEnvSpec::inactive();
            line.env[1] = CzEnvSpec::stages([99; 8], [70, 0, 0, 0, 0, 0, 0, 0], Some(0), 1);
            line.env[2] = CzEnvSpec::stages([99; 8], [99, 0, 0, 0, 0, 0, 0, 0], Some(0), 1);
        }
        tone
    }

    fn step(
        synth: &mut Cz5000Synth,
        tone: &CzTonePatch,
        perf: &Cz5000PerfRegs,
        gate: f32,
        pitch: f32,
        upper: Option<f32>,
        word: Option<u8>,
        trigger: bool,
    ) -> Cz5000FrameOut {
        synth.step_patchbay_event(
            tone,
            tone,
            perf,
            Some(gate),
            Some(pitch),
            None,
            upper,
            None,
            word,
            48_000.0,
            trigger,
        )
    }

    #[test]
    fn four_pairs_keep_neighbor_waveforms_and_own_modulation_registers() {
        let mut half = Cz5000ChipHalf::default();
        let mut tones = [sustained_tone(); 4];
        for (slot, tone) in tones.iter_mut().enumerate() {
            tone.line[0].wave = slot as u8;
            tone.line[1].wave = 7 - slot as u8;
            tone.line[1].window = slot as u8;
            tone.mod_mode = if slot & 1 == 0 { 1 } else { 2 };
            tone.mute_other = slot == 3;
            half.trigger_slot(slot, 48.0 + slot as f32 * 7.0, 1.0, 1.0, tone);
        }
        for (slot, tone) in tones.iter().enumerate() {
            let (odd, even) = LINE_PAIRS[slot];
            assert_eq!(half.chip.voices[odd].wave[0], tone.line[0].wave);
            assert_eq!(half.chip.voices[even].wave[0], tone.line[1].wave);
            assert_eq!(half.chip.voices[even].window, tone.line[1].window);
            assert_eq!(
                half.chip.voices[even].ring_mod,
                u8::from(tone.mod_mode == 1)
            );
            assert_eq!(
                half.chip.voices[even].pitch_mod,
                if tone.mod_mode == 2 { 3 } else { 0 }
            );
            assert_eq!(half.chip.voices[even].mute_other, u8::from(tone.mute_other));
        }
    }

    #[test]
    fn shared_bus_normalization_preserves_four_pair_sum_before_clipping() {
        let tone = sustained_tone();
        let mut single = Cz5000ChipHalf::default();
        let mut four = Cz5000ChipHalf::default();
        single.trigger_slot(0, 60.0, 1.0, 1.0, &tone);
        for slot in 0..4 {
            four.trigger_slot(slot, 60.0, 1.0, 1.0, &tone);
        }
        let mut peak = 0.0_f32;
        for _ in 0..4096 {
            let one = single.render(&tone, 0.0, 48_000.0);
            let all = four.render(&tone, 0.0, 48_000.0);
            assert!((all - 4.0 * one).abs() < 0.000_001, "one={one}, four={all}");
            peak = peak.max(all.abs());
        }
        assert!((0.1..1.0).contains(&peak), "peak={peak}");
    }

    #[test]
    fn all_eight_lines_advance_full_envelopes_and_release_only_their_owner() {
        let mut tone = sustained_tone();
        for line in &mut tone.line {
            for env in &mut line.env {
                *env = CzEnvSpec::stages([96; 8], [80, 20, 75, 30, 70, 40, 25, 0], Some(5), 7);
            }
        }
        let mut half = Cz5000ChipHalf::default();
        for slot in 0..4 {
            half.trigger_slot(slot, 60.0 + slot as f32, 1.0, 1.0, &tone);
        }
        let mut seen = [[false; 8]; 8];
        for entry in &mut seen {
            entry[0] = true;
        }
        for _ in 0..40_000 {
            half.chip.tick_sample_with_irq(&mut half.controllers);
            for (slot, &(odd, even)) in LINE_PAIRS.iter().enumerate() {
                for voice in [odd, even] {
                    seen[voice][half.controllers.slots[slot].runs[voice][2].step as usize] = true;
                }
            }
        }
        for (slot, &(odd, even)) in LINE_PAIRS.iter().enumerate() {
            for voice in [odd, even] {
                for env in &half.controllers.slots[slot].runs[voice] {
                    assert_eq!(env.step, 5);
                }
                assert!(seen[voice][..6].iter().all(|value| *value));
                assert!(!seen[voice][6]);
            }
        }
        half.release_slot(1);
        for _ in 0..10_000 {
            half.chip.tick_sample_with_irq(&mut half.controllers);
        }
        for (slot, &(odd, even)) in LINE_PAIRS.iter().enumerate() {
            for voice in [odd, even] {
                assert_eq!(half.controllers.slots[slot].runs[voice][2].done, slot == 1);
                if slot == 1 {
                    assert_eq!(half.chip.dca[voice].current, 0);
                } else {
                    assert_eq!(half.controllers.slots[slot].runs[voice][2].step, 5);
                }
            }
        }
    }

    #[test]
    fn held_retriggers_rotate_pairs_release_previous_gates_and_follow_only_held_pitch() {
        let mut synth = Cz5000Synth::default();
        let tone = sustained_tone();
        let mut perf = Cz5000PerfRegs {
            mode: Cz5000PlayMode::ToneMix4Stack,
            ..Cz5000PerfRegs::default()
        };
        step(&mut synth, &tone, &perf, 10.0, 0.0, Some(1.0), None, false);
        assert_eq!(synth.held, 0x11);
        assert_eq!(synth.chip_a.slots[0].midi_note, 60.0);
        assert_eq!(synth.chip_b.slots[0].midi_note, 72.0);
        step(&mut synth, &tone, &perf, 10.0, 0.5, Some(2.0), None, true);
        assert_eq!(synth.held, 0x22);
        assert!(!synth.chip_a.controllers.slots[0].gate_high);
        assert!(!synth.chip_b.controllers.slots[0].gate_high);
        assert_eq!(synth.chip_a.slots[0].midi_note, 60.0);
        assert_eq!(synth.chip_b.slots[0].midi_note, 72.0);
        assert_eq!(synth.chip_a.slots[1].midi_note, 66.0);
        assert_eq!(synth.chip_b.slots[1].midi_note, 84.0);
        step(&mut synth, &tone, &perf, 2.0, 0.5, None, None, false);
        assert_eq!(synth.held, 0x22); // Schmitt hysteresis retains the held gate.
        perf.mode = Cz5000PlayMode::KeySplit;
        step(&mut synth, &tone, &perf, 2.0, 0.5, None, None, false);
        assert_eq!(synth.held, 0x10); // Mode changes re-arm a logically held gate.
        step(&mut synth, &tone, &perf, 1.2, 0.5, None, None, false);
        assert_eq!(synth.held, 0);
        perf.mode = Cz5000PlayMode::Poly8Normal;
        step(&mut synth, &tone, &perf, 10.0, 0.0, Some(4.0), None, false);
        assert_eq!(synth.held, 1);
        assert!(!synth.chip_b.slots.iter().any(|slot| slot.initialized));
        synth.note_on(60.0, 0.0, &tone, &tone, &perf);
        assert_eq!(synth.held, 0);
        assert!(!synth.chip_a.controllers.slots[0].gate_high);
    }

    #[test]
    fn poly8_uses_a_on_both_chips_and_split_has_independent_four_slot_pools() {
        let tone_a = sustained_tone();
        let mut tone_b = tone_a;
        tone_b.line[0].wave = 6;
        let mut synth = Cz5000Synth::default();
        let mut perf = Cz5000PerfRegs::default();
        for note in 0..8 {
            synth.note_on(48.0 + note as f32, 1.0, &tone_a, &tone_b, &perf);
        }
        assert_eq!(synth.rr_poly8, 0);
        assert_eq!(synth.held, 0x80);
        assert!(synth
            .chip_a
            .slots
            .iter()
            .chain(synth.chip_b.slots.iter())
            .all(|slot| slot.initialized));
        assert!(synth
            .chip_b
            .controllers
            .slots
            .iter()
            .all(|ctrl| ctrl.tone == tone_a));
        perf.mode = Cz5000PlayMode::KeySplit;
        synth.note_on(59.0, 1.0, &tone_a, &tone_b, &perf);
        assert_eq!(synth.held, 1);
        synth.note_on(60.0, 1.0, &tone_a, &tone_b, &perf);
        assert_eq!(synth.held, 0x10);
        assert_eq!(synth.rr_lower, 1);
        assert_eq!(synth.rr_upper, 1);
        assert_eq!(synth.chip_b.controllers.slots[0].tone, tone_b);
    }

    #[test]
    fn multi_uses_explicit_intervals_and_bytebus_reset_is_opt_in_and_edge_only() {
        let tone = sustained_tone();
        let mut synth = Cz5000Synth::default();
        let mut perf = Cz5000PerfRegs {
            mode: Cz5000PlayMode::Multi8Polyrhythm,
            track_loop_lens: [3; 8],
            ..Cz5000PerfRegs::default()
        };
        step(&mut synth, &tone, &perf, 10.0, 0.0, None, Some(0), false);
        assert_eq!(synth.held, 0xff);
        assert!(synth
            .chip_a
            .slots
            .iter()
            .chain(synth.chip_b.slots.iter())
            .all(|slot| slot.midi_note == 60.0));
        let samples = synth.chip_a.chip.sample_count;
        step(&mut synth, &tone, &perf, 10.0, 0.0, None, Some(255), false);
        assert!(synth.chip_a.chip.sample_count >= samples);
        assert_eq!(synth.step_counters, [1; 8]);
        step(&mut synth, &tone, &perf, 10.0, 0.0, None, Some(255), true);
        assert_eq!(synth.held, 0);
        perf.bytebus_reset_dividers = true;
        perf.track_enabled = 0x21;
        perf.track_transpose[0] = -12;
        perf.track_transpose[5] = 7;
        step(&mut synth, &tone, &perf, 10.0, 0.0, None, Some(255), true);
        assert_eq!(synth.held, 0x21);
        assert_eq!(synth.chip_a.slots[0].midi_note, 48.0);
        assert_eq!(synth.chip_b.slots[1].midi_note, 67.0);
        step(&mut synth, &tone, &perf, 10.0, 0.0, None, Some(255), true);
        assert_eq!(synth.held, 0); // A held B7 does not repeatedly restart dividers.
        assert_eq!(synth.step_counters, [2; 8]);
    }

    #[test]
    fn invalid_controls_cannot_poison_audio_and_invalid_tones_fail_silent() {
        let tone = sustained_tone();
        let mut synth = Cz5000Synth::default();
        let mut perf = Cz5000PerfRegs::default();
        perf.tone_a_level = f32::NAN;
        perf.tone_b_detune_cents = f32::INFINITY;
        for mode in Cz5000PlayMode::ALL {
            perf.mode = mode;
            for rate in [8_000.0, 48_000.0, 384_000.0, f32::NAN] {
                let out = synth.step_patchbay_event(
                    &tone,
                    &tone,
                    &perf,
                    Some(10.0),
                    Some(f32::NAN),
                    Some(f32::INFINITY),
                    Some(f32::NEG_INFINITY),
                    Some(f32::NAN),
                    Some(255),
                    rate,
                    true,
                );
                assert!(out
                    .stereo
                    .iter()
                    .chain(out.dry_40k.iter())
                    .all(|value| value.is_finite()));
                assert!(out.chip_b_tap.is_finite());
            }
        }
        let mut invalid = tone;
        invalid.line[0].env[2].sustain = 7;
        assert!(!valid_tone(&invalid));
        let out = step(&mut synth, &invalid, &perf, 10.0, 0.0, None, None, false);
        assert_eq!(out.stereo, [0.0; 2]);
        assert_eq!(synth.held, 0);
    }

    #[test]
    fn tracker_overlay_is_neutral_by_default_and_keeps_all_envelope_topology() {
        let original = CzTonePatch::preset(CzPreset::ElectricPiano8Stage);
        assert_eq!(
            tracker_macro_tone(&original, &TRACKER_MACRO_NEUTRAL, 1.0),
            original
        );
        assert_eq!(tracker_macro_tone(&original, &[0.9; 8], 0.0), original);
        assert_eq!(tracker_macro_tone(&original, &[f32::NAN; 8], 1.0), original);
        for raw in [false, true] {
            let mut authored = original;
            authored.raw_hw_codes = raw;
            for params in [[0.0; 8], [1.0; 8], [0.9, 0.8, 0.3, 0.9, 0.7, 0.8, 0.6, 0.2]] {
                let effective = tracker_macro_tone(&authored, &params, 1.0);
                assert!(valid_tone(&effective));
                assert_eq!(effective.mode, authored.mode);
                for (before, after) in authored.line.iter().zip(effective.line.iter()) {
                    assert_eq!(before.env[0], after.env[0]);
                    assert_eq!(before.alternate, after.alternate);
                    assert_eq!(before.second_wave, after.second_wave);
                    for (a, b) in before.env.iter().zip(after.env.iter()) {
                        assert_eq!(a.end, b.end);
                        assert_eq!(a.sustain, b.sustain);
                    }
                }
            }
        }
    }
}
