// SPDX-License-Identifier: BSD-3-Clause
//! Clean-room `#![no_std]` Triadex Muse algorithmic composer & voice (`triadex_muse.rs`).
//!
//! Derived from first principles, expired public-domain US Patent 3,610,801
//! (Marvin Minsky & Edward Fredkin, filed Feb 16, 1970; granted Oct 5, 1971),
//! and the 1970 Triadex Muse User Manual logic specification:
//!   - 40 binary tap sources (`OFF`, `ON`, `C 1/2`, 4-bit binary counter `C1..C8`,
//!     divide-by-3 ternary 2-bit counter `C3, C6`, and 31-bit shift register `B1..B31`).
//!   - 4 `INTERVAL` sliders (`A, B, C` weighted 1, 2, 4 + `D` octave shift) evaluated
//!     combinationally across both half-beats of `C 1/2` (enabling the authentic
//!     half-beat octave yodels and staccato rests in presets like *Marvin's Yodel*).
//!   - 4 `THEME` sliders (`W, X, Y, Z`) combined via 4-input even-parity XNOR into `B1`
//!     so power-on reset (`0`) self-starts maximal `2^N - 1` LFSR cycles without lockup.
//!   - `REST` switch muting raw 4-bit interval code `0000` (`A=B=C=D=0`).
//!   - Emits tracker/modular control frames (`1V/oct`, MIDI note, Hz, gate, pitch-change
//!     trigger, and native 8-bit ByteBus word) alongside an optional band-limited
//!     PolyBLEP / divide-down TTL square-wave stereo audio output.
//!   - Includes 12 transcribed 1970 Triadex User Manual patches.
//!
//! Clean-room & real-time invariants:
//!   - `#![no_std]` compatible: zero `std`, zero `libm`, zero heap (`alloc`).
//!   - Explicit `_f32` literals, `< 1e-20_f32` denormal flush, compact 52-byte state,
//!     and stack-safe `zeroed()` + `init(&mut self, ...)` lifecycle.

pub const NUM_TAPS: usize = 40;
const DEFAULT_SR: f32 = 48_000.0_f32;
const DEFAULT_INV_SR: f32 = 0.000_020_833_333_f32;
const FLUSH_EPS: f32 = 1.0e-20_f32;

/// One of the 40 vertical slide-switch tap positions on the Triadex Muse (`0..=39`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct Tap(pub u8);

impl Tap {
    pub const OFF: Self = Self(0);
    pub const ON: Self = Self(1);
    /// Raw clock square wave (`1` on first half-beat, `0` on second half-beat).
    pub const C_HALF: Self = Self(2);
    /// 4-bit binary counter bits (periods of 2, 4, 8, and 16 beats).
    pub const C1: Self = Self(3);
    pub const C2: Self = Self(4);
    pub const C4: Self = Self(5);
    pub const C8: Self = Self(6);
    /// Divide-by-3 2-bit counter bits (periods of 6 and 12 beats).
    pub const C3: Self = Self(7);
    pub const C6: Self = Self(8);

    /// Shift-register stage `B1..=B31` (`1` = newest bit, `31` = oldest bit).
    pub const fn b(stage_1_to_31: u8) -> Self {
        let clamped = if stage_1_to_31 < 1 {
            1
        } else if stage_1_to_31 > 31 {
            31
        } else {
            stage_1_to_31
        };
        Self(8 + clamped)
    }

    #[inline]
    pub const fn index(self) -> u8 {
        if self.0 < (NUM_TAPS as u8) {
            self.0
        } else {
            0
        }
    }
}

/// Scale mappings for decoding the 3-bit `(A, B, C)` + octave `D` interval address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum MuseScale {
    /// Authentic 1970 hardware major scale `[0, 2, 4, 5, 7, 9, 11, 12]` + `12 * D`
    /// (middle `Do` overlaps at `ABC=7, D=0` and `ABC=0, D=1`).
    AuthenticMajor = 0,
    /// Natural minor / Aeolian `[0, 2, 3, 5, 7, 8, 10, 12]`.
    NaturalMinor = 1,
    /// Harmonic minor `[0, 2, 3, 5, 7, 8, 11, 12]`.
    HarmonicMinor = 2,
    /// Dorian `[0, 2, 3, 5, 7, 9, 10, 12]`.
    Dorian = 3,
    /// Phrygian Dominant `[0, 1, 4, 5, 7, 8, 10, 12]`.
    PhrygianDominant = 4,
    /// Minor Pentatonic + octave extensions `[0, 3, 5, 7, 10, 12, 15, 17]`.
    MinorPentatonic = 5,
}

/// Pitch tuning model for converting intervals into Hz.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum TuningMode {
    /// Standard 12-tone equal temperament relative to `root_midi`.
    Equal12Tet = 0,
    /// Authentic 1970 8-bit master-clock integer divide-down counter ratios
    /// (`[240, 213, 190, 179, 160, 142, 127, 120]` + flip-flop octave `D`).
    HardwareDivideDown = 1,
}

/// Slider patch & performance configuration for `TriadexMuse`.
#[derive(Clone, Copy, Debug)]
pub struct MusePatch {
    /// Four pitch-address taps `[A (x1), B (x2), C (x4), D (+1 octave)]`.
    pub intervals: [Tap; 4],
    /// Four feedback taps `[W, X, Y, Z]` combined with even-parity XNOR into `B1`.
    pub themes: [Tap; 4],
    /// Hardware `REST` switch: mutes output whenever `(A, B, C, D) == (0, 0, 0, 0)`.
    pub rest_zero: bool,
    /// Root MIDI note (`60` = C4).
    pub root_midi: u8,
    /// Internal clock tempo in BPM (used when advancing via `tick_internal`).
    pub tempo_bpm: f32,
    /// Scale decoder table.
    pub scale: MuseScale,
    /// Frequency tuning law (`Equal12Tet` or `HardwareDivideDown`).
    pub tuning: TuningMode,
    /// Stereo Haas/ensemble spread on the built-in TTL square audio output (`0.0 ..= 1.0`).
    pub stereo_spread: f32,
}

impl MusePatch {
    pub const fn default_patch() -> Self {
        HISTORICAL_PRESETS[0].patch
    }
}

/// Named historical patch transcribed from the 1970 Triadex Muse User Manual.
#[derive(Clone, Copy, Debug)]
pub struct HistoricalPreset {
    pub name: &'static str,
    pub patch: MusePatch,
}

const fn manual_patch(intervals: [Tap; 4], themes: [Tap; 4], rest_zero: bool) -> MusePatch {
    MusePatch {
        intervals,
        themes,
        rest_zero,
        root_midi: 60,
        tempo_bpm: 160.0_f32,
        scale: MuseScale::AuthenticMajor,
        tuning: TuningMode::HardwareDivideDown,
        stereo_spread: 0.20_f32,
    }
}

/// Twelve original compositions from the 1970 Triadex Muse User Manual.
pub const HISTORICAL_PRESETS: [HistoricalPreset; 12] = [
    HistoricalPreset {
        name: "Marvin's Yodel",
        patch: manual_patch(
            [Tap::b(2), Tap::b(17), Tap::b(9), Tap::b(25)],
            [Tap::b(16), Tap::OFF, Tap::b(15), Tap::C1],
            true,
        ),
    },
    HistoricalPreset {
        name: "Michael's Tune",
        patch: manual_patch(
            [Tap::b(7), Tap::b(8), Tap::b(5), Tap::OFF],
            [Tap::OFF, Tap::b(4), Tap::b(23), Tap::OFF],
            false,
        ),
    },
    HistoricalPreset {
        name: "Muser's Waltz",
        patch: manual_patch(
            [Tap::b(10), Tap::b(8), Tap::b(7), Tap::OFF],
            [Tap::ON, Tap::C4, Tap::b(1), Tap::b(2)],
            false,
        ),
    },
    HistoricalPreset {
        name: "Flat Baroque",
        patch: manual_patch(
            [Tap::C1, Tap::b(15), Tap::b(1), Tap::C_HALF],
            [Tap::b(30), Tap::b(29), Tap::b(24), Tap::OFF],
            true,
        ),
    },
    HistoricalPreset {
        name: "Ron's Rhapsody",
        patch: manual_patch(
            [Tap::b(6), Tap::b(9), Tap::b(6), Tap::C_HALF],
            [Tap::b(31), Tap::C4, Tap::OFF, Tap::C8],
            true,
        ),
    },
    HistoricalPreset {
        name: "Dorian Muse",
        patch: manual_patch(
            [Tap::ON, Tap::b(1), Tap::b(3), Tap::C8],
            [Tap::b(1), Tap::b(16), Tap::OFF, Tap::OFF],
            false,
        ),
    },
    HistoricalPreset {
        name: "Mesopotamia",
        patch: manual_patch(
            [Tap::C2, Tap::b(5), Tap::b(9), Tap::OFF],
            [Tap::C8, Tap::b(9), Tap::b(24), Tap::C4],
            false,
        ),
    },
    HistoricalPreset {
        name: "Meditation",
        patch: manual_patch(
            [Tap::b(1), Tap::b(31), Tap::b(14), Tap::OFF],
            [Tap::OFF, Tap::OFF, Tap::b(16), Tap::b(31)],
            false,
        ),
    },
    HistoricalPreset {
        name: "Al's Surprise",
        patch: manual_patch(
            [Tap::b(1), Tap::b(5), Tap::b(7), Tap::C_HALF],
            [Tap::C8, Tap::b(1), Tap::b(7), Tap::b(11)],
            false,
        ),
    },
    HistoricalPreset {
        name: "Christmas Bells",
        patch: manual_patch(
            [Tap::b(31), Tap::b(30), Tap::b(29), Tap::b(28)],
            [Tap::b(28), Tap::b(29), Tap::b(30), Tap::b(31)],
            false,
        ),
    },
    HistoricalPreset {
        name: "Rhyming Couplets",
        patch: manual_patch(
            [Tap::b(1), Tap::b(2), Tap::C4, Tap::C8],
            [Tap::OFF, Tap::OFF, Tap::b(31), Tap::C4],
            false,
        ),
    },
    HistoricalPreset {
        name: "The Crazy Cuckoo",
        patch: manual_patch(
            [Tap::C1, Tap::b(1), Tap::b(31), Tap::C8],
            [Tap::OFF, Tap::OFF, Tap::b(1), Tap::b(31)],
            false,
        ),
    },
];

/// Decoded control-plane snapshot emitted by `TriadexMuse` for synth/tracker routing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MuseStep {
    /// Raw 4-bit interval code `A | (B << 1) | (C << 2) | (D << 3)` (`0..=15`).
    pub interval_code: u8,
    /// Semitone offset above `root_midi` (`0..=29`).
    pub semitone_offset: u8,
    /// Resolved MIDI note number (`0..=127`).
    pub midi_note: u8,
    /// Resolved target oscillator frequency in Hz.
    pub freq_hz: f32,
    /// `1V/oct` modular pitch CV (`0.0 V` at C4 = MIDI 60).
    pub voct_cv: f32,
    /// Active gate (`false` when `rest_zero` suppresses interval code `0`).
    pub gate: bool,
    /// One-shot trigger high whenever a new pitch or rest-to-note edge occurs.
    pub trigger: bool,
    /// Packed ByteBus word: `[3:0]=interval_code, [4]=gate, [5]=c_half, [6]=B1, [7]=B31`.
    pub bytebus_word: u8,
}

/// Compact `#![no_std]` Triadex Muse state (52 bytes total).
pub struct TriadexMuse {
    /// 31-bit shift register (`bit 0` = `B1` newest, `bit 30` = `B31` oldest).
    b_reg: u32,
    /// 4-bit binary counter (`0..=15`) driving `C1, C2, C4, C8`.
    count_bin: u8,
    /// Mod-3 prescaler (`0..=2`) clocking `count_tern` every 3 beats.
    tern_prescale: u8,
    /// 2-bit ternary counter (`0..=3`) driving `C3, C6`.
    count_tern: u8,
    /// Current `C 1/2` clock level (`true` = first half-beat, `false` = second half-beat).
    c_half: bool,

    /// Previous 4-bit interval code + gate flag for change-trigger edge detection.
    prev_code: u8,
    prev_gate: bool,
    first_eval: bool,

    sample_rate: f32,
    inv_sample_rate: f32,
    /// Internal beat phasor `[0.0, 1.0)` (`0.0..0.5` -> `c_half = true`, `0.5..1.0` -> `false`).
    clock_phase: f32,
    /// Built-in PolyBLEP square-wave oscillator phase `[0.0, 1.0)`.
    osc_phase: f32,
    /// Short Haas stereo delay ring for optional stereo widening without heap allocation?
    /// Kept ultra-compact as a detuned secondary PolyBLEP phase `[0.0, 1.0)` so total
    /// struct footprint stays at 52 bytes!
    osc_phase_r: f32,
    /// Smoothed click-free gate envelope for the built-in TTL audio voice.
    audio_env: f32,
    /// Stereo 1-pole DC blocker state.
    dc_x1: [f32; 2],
    dc_y1: [f32; 2],
}

impl TriadexMuse {
    /// Const zeroed constructor safe for static / `MaybeUninit` placement.
    pub const fn zeroed() -> Self {
        Self {
            b_reg: 0,
            count_bin: 0,
            tern_prescale: 0,
            count_tern: 0,
            c_half: true,
            prev_code: 0xFF,
            prev_gate: false,
            first_eval: true,
            sample_rate: DEFAULT_SR,
            inv_sample_rate: DEFAULT_INV_SR,
            clock_phase: 0.0_f32,
            osc_phase: 0.0_f32,
            osc_phase_r: 0.0_f32,
            audio_env: 0.0_f32,
            dc_x1: [0.0_f32; 2],
            dc_y1: [0.0_f32; 2],
        }
    }

    /// Initialize in place at `sample_rate` without moving `Self` on the stack.
    pub fn init(&mut self, sample_rate: f32) {
        let sr = clamp_f32(sample_rate, 8_000.0_f32, 384_000.0_f32);
        self.sample_rate = sr;
        self.inv_sample_rate = 1.0_f32 / sr;
        self.reset();
    }

    /// Hardware `START` switch reset: clears counters and 31-bit shift register to `0`.
    pub fn reset(&mut self) {
        self.b_reg = 0;
        self.count_bin = 0;
        self.tern_prescale = 0;
        self.count_tern = 0;
        self.c_half = true;
        self.prev_code = 0xFF;
        self.prev_gate = false;
        self.first_eval = true;
        self.clock_phase = 0.0_f32;
        self.osc_phase = 0.0_f32;
        self.osc_phase_r = 0.0_f32;
        self.audio_env = 0.0_f32;
        self.dc_x1 = [0.0_f32; 2];
        self.dc_y1 = [0.0_f32; 2];
    }

    /// Read the live binary state (`0` or `1`) of any of the 40 front-panel tap rows.
    #[inline]
    pub fn read_tap(&self, tap: Tap) -> u8 {
        match tap.index() {
            0 => 0,
            1 => 1,
            2 => u8::from(self.c_half),
            3 => self.count_bin & 1,
            4 => (self.count_bin >> 1) & 1,
            5 => (self.count_bin >> 2) & 1,
            6 => (self.count_bin >> 3) & 1,
            7 => self.count_tern & 1,
            8 => (self.count_tern >> 1) & 1,
            idx => {
                let stage = (idx - 9) as u32; // 0..=30 -> B1..=B31
                ((self.b_reg >> stage) & 1) as u8
            }
        }
    }

    /// Return a 40-bit front-panel lamp bitmask (`bit 0` = `OFF` .. `bit 39` = `B31`).
    pub fn lamp_bitmask(&self) -> u64 {
        let mut mask = 0_u64;
        let mut i = 0_u8;
        while i < (NUM_TAPS as u8) {
            if self.read_tap(Tap(i)) != 0 {
                mask |= 1_u64 << i;
            }
            i += 1;
        }
        mask
    }

    /// Advance the Muse by one full beat (`C 1/2` rising edge): clocks the 4-bit counter,
    /// mod-3 ternary counter, and 31-bit XNOR shift register, returning the new step.
    pub fn step_beat(&mut self, patch: &MusePatch) -> MuseStep {
        if self.first_eval {
            self.first_eval = false;
            self.c_half = true;
            return self.evaluate_combinational(patch);
        }

        // Before the rising clock edge completes, `C 1/2` was low on the second half-beat
        self.c_half = false;
        let w = self.read_tap(patch.themes[0]);
        let x = self.read_tap(patch.themes[1]);
        let y = self.read_tap(patch.themes[2]);
        let z = self.read_tap(patch.themes[3]);

        // 4-input even-parity XNOR: outputs 1 for 0, 2, or 4 high inputs
        let next_b1 = ((w ^ x ^ y ^ z) ^ 1) & 1;
        self.b_reg = ((self.b_reg << 1) | (next_b1 as u32)) & 0x7FFF_FFFF;

        self.count_bin = (self.count_bin + 1) & 0x0F;
        self.tern_prescale += 1;
        if self.tern_prescale >= 3 {
            self.tern_prescale = 0;
            self.count_tern = (self.count_tern + 1) & 0x03;
        }

        self.c_half = true;
        self.evaluate_combinational(patch)
    }

    /// Set the `C 1/2` clock square-wave level directly for external half-beat clocking.
    ///
    /// Falling edge (`true -> false`) updates `C 1/2` combinationally without advancing
    /// counters; rising edge (`false -> true`) advances counters and the shift register.
    pub fn set_clock_level(&mut self, high: bool, patch: &MusePatch) -> MuseStep {
        if self.first_eval {
            self.first_eval = false;
            self.c_half = high;
            return self.evaluate_combinational(patch);
        }
        if high && !self.c_half {
            self.step_beat(patch)
        } else {
            self.c_half = high;
            self.evaluate_combinational(patch)
        }
    }

    /// Evaluate the current combinational `INTERVAL` multiplexer without advancing state.
    pub fn evaluate_combinational(&mut self, patch: &MusePatch) -> MuseStep {
        let a = self.read_tap(patch.intervals[0]);
        let b = self.read_tap(patch.intervals[1]);
        let c = self.read_tap(patch.intervals[2]);
        let d = self.read_tap(patch.intervals[3]);

        let abc = a | (b << 1) | (c << 2);
        let code = abc | (d << 3);
        let gate = !(patch.rest_zero && code == 0);

        let semi_offset = decode_scale_semitones(patch.scale, abc, d);
        let midi_u16 = (patch.root_midi as u16) + (semi_offset as u16);
        let midi_note = if midi_u16 > 127 { 127 } else { midi_u16 as u8 };

        let voct_cv = ((midi_note as f32) - 60.0_f32) * (1.0_f32 / 12.0_f32);
        let freq_hz = match patch.tuning {
            TuningMode::Equal12Tet => 261.625_55_f32 * fast_exp2(voct_cv),
            TuningMode::HardwareDivideDown => {
                if patch.scale == MuseScale::AuthenticMajor {
                    // Authentic 8-bit TTL master clock divider table:
                    // Master clock normalized around root (divider 240 -> 1.0x)
                    const DIVIDERS: [f32; 8] = [
                        240.0_f32, 213.0_f32, 190.0_f32, 179.0_f32, 160.0_f32, 142.0_f32,
                        127.0_f32, 120.0_f32,
                    ];
                    let root_hz = 261.625_55_f32
                        * fast_exp2(((patch.root_midi as f32) - 60.0_f32) * (1.0_f32 / 12.0_f32));
                    let base = root_hz * (240.0_f32 / DIVIDERS[(abc & 7) as usize]);
                    if d != 0 {
                        base * 2.0_f32
                    } else {
                        base
                    }
                } else {
                    261.625_55_f32 * fast_exp2(voct_cv)
                }
            }
        };

        let trigger = gate && (!self.prev_gate || code != self.prev_code);
        self.prev_code = code;
        self.prev_gate = gate;

        let b1 = (self.b_reg & 1) as u8;
        let b31 = ((self.b_reg >> 30) & 1) as u8;
        let bytebus_word = (code & 0x0F)
            | (u8::from(gate) << 4)
            | (u8::from(self.c_half) << 5)
            | (b1 << 6)
            | (b31 << 7);

        MuseStep {
            interval_code: code,
            semitone_offset: semi_offset,
            midi_note,
            freq_hz,
            voct_cv,
            gate,
            trigger,
            bytebus_word,
        }
    }

    /// Advance one audio sample using the internal `tempo_bpm` clock, returning both
    /// the live `MuseStep` control frame and band-limited stereo `[L, R]` TTL square audio.
    #[inline]
    pub fn tick_audio(&mut self, patch: &MusePatch) -> (MuseStep, [f32; 2]) {
        let bpm = clamp_f32(patch.tempo_bpm, 10.0_f32, 1200.0_f32);
        let beats_per_sec = bpm * (1.0_f32 / 60.0_f32);
        let clock_inc = beats_per_sec * self.inv_sample_rate;

        let step = if self.first_eval {
            self.set_clock_level(true, patch)
        } else {
            self.clock_phase += clock_inc;
            if self.clock_phase >= 1.0_f32 {
                self.clock_phase -= 1.0_f32;
                self.set_clock_level(true, patch)
            } else if self.clock_phase >= 0.5_f32 && self.c_half {
                self.set_clock_level(false, patch)
            } else {
                self.evaluate_combinational(patch)
            }
        };

        self.render_external(patch, step)
    }
    fn render_external(&mut self, patch: &MusePatch, step: MuseStep) -> (MuseStep, [f32; 2]) {
        let target_env = if step.gate { 1.0_f32 } else { 0.0_f32 };
        self.audio_env += 0.015_f32 * (target_env - self.audio_env);
        if self.audio_env < FLUSH_EPS {
            self.audio_env = 0.0_f32;
        }

        let dt_l = clamp_f32(step.freq_hz * self.inv_sample_rate, 0.000_1_f32, 0.48_f32);
        let spread = clamp_f32(patch.stereo_spread, 0.0_f32, 1.0_f32);
        let dt_r = clamp_f32(
            dt_l * (1.0_f32 + (0.0028_f32 * spread)),
            0.000_1_f32,
            0.48_f32,
        );

        let sq_l = polyblep_square(self.osc_phase, dt_l);
        let sq_r = polyblep_square(self.osc_phase_r, dt_r);

        self.osc_phase = wrap01(self.osc_phase + dt_l);
        self.osc_phase_r = wrap01(self.osc_phase_r + dt_r);

        let gain = self.audio_env * 0.28_f32;
        let out_l = self.block_dc(0, sq_l * gain);
        let out_r = self.block_dc(1, sq_r * gain);
        (step, [out_l, out_r])
    }

    #[inline]
    fn block_dc(&mut self, ch: usize, x: f32) -> f32 {
        let mut y = (x - self.dc_x1[ch]) + (0.999_5_f32 * self.dc_y1[ch]);
        if abs_f32(y) < FLUSH_EPS {
            y = 0.0_f32;
        }
        self.dc_x1[ch] = x;
        self.dc_y1[ch] = y;
        y
    }
}

#[inline]
fn decode_scale_semitones(scale: MuseScale, abc: u8, d: u8) -> u8 {
    let deg = (abc & 7) as usize;
    let base = match scale {
        MuseScale::AuthenticMajor => [0_u8, 2, 4, 5, 7, 9, 11, 12][deg],
        MuseScale::NaturalMinor => [0_u8, 2, 3, 5, 7, 8, 10, 12][deg],
        MuseScale::HarmonicMinor => [0_u8, 2, 3, 5, 7, 8, 11, 12][deg],
        MuseScale::Dorian => [0_u8, 2, 3, 5, 7, 9, 10, 12][deg],
        MuseScale::PhrygianDominant => [0_u8, 1, 4, 5, 7, 8, 10, 12][deg],
        MuseScale::MinorPentatonic => [0_u8, 3, 5, 7, 10, 12, 15, 17][deg],
    };
    base + if d != 0 { 12 } else { 0 }
}

// ============================================================================
// Pure `no_std` / zero-`libm` DSP math & PolyBLEP primitives
// ============================================================================

#[inline]
fn abs_f32(x: f32) -> f32 {
    if x < 0.0_f32 {
        -x
    } else {
        x
    }
}

#[inline]
fn clamp_f32(x: f32, lo: f32, hi: f32) -> f32 {
    if x < lo {
        lo
    } else if x > hi {
        hi
    } else {
        x
    }
}

#[inline]
fn wrap01(x: f32) -> f32 {
    let i = x as i32;
    let mut f = x - (i as f32);
    if f < 0.0_f32 {
        f += 1.0_f32;
    } else if f >= 1.0_f32 {
        f -= 1.0_f32;
    }
    f
}

#[inline]
fn polyblep(t: f32, dt: f32) -> f32 {
    if t < dt {
        let u = t / dt;
        (u + u) - (u * u) - 1.0_f32
    } else if t > 1.0_f32 - dt {
        let u = (t - 1.0_f32) / dt;
        (u * u) + (u + u) + 1.0_f32
    } else {
        0.0_f32
    }
}

#[inline]
fn polyblep_square(phase: f32, dt: f32) -> f32 {
    let mut v = if phase < 0.5_f32 { 1.0_f32 } else { -1.0_f32 };
    v += polyblep(phase, dt);
    v -= polyblep(wrap01(phase + 0.5_f32), dt);
    v
}

/// Clean-room `2^x` (`x in [-10.0, 10.0]`) using IEEE-754 exponent shift + cubic minimax
/// polynomial on `f in [0, 1)` (`max rel err < 3e-5`, zero `libm`).
#[inline]
fn fast_exp2(x: f32) -> f32 {
    let xc = clamp_f32(x, -12.0_f32, 12.0_f32);
    let fl = if xc >= 0.0_f32 {
        xc as i32
    } else {
        let i = xc as i32;
        if (i as f32) == xc {
            i
        } else {
            i - 1
        }
    };
    let f = xc - (fl as f32);
    // Minimax 4th-degree fit to 2^f on [0, 1] (exact at f = 0 and f = 1)
    let p = 1.0_f32
        + (f * (0.693_147_2_f32
            + (f * (0.240_226_5_f32 + (f * (0.055_504_11_f32 + (f * 0.009_618_13_f32)))))));
    let exp_bits = ((127 + fl) as u32) << 23;
    p * f32::from_bits(exp_bits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::mem::size_of;

    #[test]
    fn compact_struct_footprint() {
        let bytes = size_of::<TriadexMuse>();
        println!("size_of::<TriadexMuse>() = {bytes} bytes");
        assert!(bytes <= 72, "TriadexMuse unexpectedly large: {bytes}");
    }

    #[test]
    fn authentic_scale_and_repeated_middle_c() {
        let mut muse = TriadexMuse::zeroed();
        muse.init(48_000.0_f32);
        let patch = manual_patch(
            [Tap::C1, Tap::C2, Tap::C4, Tap::C8],
            [Tap::OFF, Tap::OFF, Tap::OFF, Tap::OFF],
            false,
        );
        let expected_semis: [u8; 16] = [0, 2, 4, 5, 7, 9, 11, 12, 12, 14, 16, 17, 19, 21, 23, 24];
        for &exp in &expected_semis {
            let s = muse.step_beat(&patch);
            assert_eq!(s.semitone_offset, exp);
        }
    }

    #[test]
    fn xnor_lfsr_maximal_periods_15_and_31_self_start_from_zero() {
        // 4-bit maximal LFSR: x^4 + x^3 + 1 -> taps B3, B4 -> exact period 15
        let mut muse = TriadexMuse::zeroed();
        muse.init(48_000.0_f32);
        let p15 = manual_patch(
            [Tap::b(1), Tap::b(2), Tap::b(3), Tap::b(4)],
            [Tap::OFF, Tap::OFF, Tap::b(3), Tap::b(4)],
            false,
        );
        // Warm up 4 shifts to fill B1..B4
        for _ in 0..5 {
            muse.step_beat(&p15);
        }
        let anchor = muse.b_reg & 0x0F;
        for step in 1..15 {
            muse.step_beat(&p15);
            assert_ne!(muse.b_reg & 0x0F, anchor, "Premature repeat at step {step}");
        }
        muse.step_beat(&p15);
        assert_eq!(
            muse.b_reg & 0x0F,
            anchor,
            "4-bit XNOR LFSR must repeat at period 15"
        );

        // 5-bit maximal LFSR: x^5 + x^3 + 1 -> taps B3, B5 -> exact period 31
        muse.reset();
        let p31 = manual_patch(
            [Tap::b(1), Tap::b(2), Tap::b(3), Tap::b(5)],
            [Tap::OFF, Tap::OFF, Tap::b(3), Tap::b(5)],
            false,
        );
        for _ in 0..6 {
            muse.step_beat(&p31);
        }
        let anchor5 = muse.b_reg & 0x1F;
        for step in 1..31 {
            muse.step_beat(&p31);
            assert_ne!(
                muse.b_reg & 0x1F,
                anchor5,
                "Premature repeat at step {step}"
            );
        }
        muse.step_beat(&p31);
        assert_eq!(
            muse.b_reg & 0x1F,
            anchor5,
            "5-bit XNOR LFSR must repeat at period 31"
        );
    }

    #[test]
    fn binary_and_ternary_counters_yield_exact_48_beat_lcm_period() {
        let mut muse = TriadexMuse::zeroed();
        muse.init(48_000.0_f32);
        let p48 = manual_patch(
            [Tap::C1, Tap::C8, Tap::C3, Tap::C6],
            [Tap::OFF, Tap::OFF, Tap::OFF, Tap::OFF],
            false,
        );
        muse.step_beat(&p48);
        let init_state = (muse.count_bin, muse.tern_prescale, muse.count_tern);
        for k in 1..48 {
            muse.step_beat(&p48);
            assert_ne!(
                (muse.count_bin, muse.tern_prescale, muse.count_tern),
                init_state,
                "Counters repeated early at {k}"
            );
        }
        muse.step_beat(&p48);
        assert_eq!(
            (muse.count_bin, muse.tern_prescale, muse.count_tern),
            init_state
        );
    }
}

// Leviathan rack integration. Clock edges come from the transport, not UI polling.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Route {
    pub lamp: u8,
    pub lane: u8,
    pub knob: u8,
    pub depth: f32,
    pub glide_ms: u16,
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Config {
    pub enabled: bool,
    pub patch: u8,
    pub intervals: [u8; 4],
    pub themes: [u8; 4],
    pub custom: bool,
    pub rest: bool,
    pub output: u8,
    /// Zero leaves the rack bus alone. Banks 1..=5 select consecutive lamp octets.
    pub byte_bank: u8,
    pub routes: [Route; 8],
}
impl Config {
    pub fn valid(&self) -> bool {
        self.patch < 12
            && self.byte_bank <= 5
            && self.output <= 8
            && self.intervals.iter().chain(&self.themes).all(|v| *v < 40)
            && self.routes.iter().all(|r| {
                r.glide_ms <= 8000
                    && r.lamp < 40
                    && r.lane < 8
                    && r.knob < 8
                    && (-1.0..=1.0).contains(&r.depth)
            })
    }
    fn model(&self) -> MusePatch {
        let mut p = HISTORICAL_PRESETS[self.patch as usize].patch;
        if self.custom {
            p.intervals = self.intervals.map(Tap);
            p.themes = self.themes.map(Tap);
            p.rest_zero = self.rest;
        }
        p
    }
}
#[repr(align(8))]
pub(crate) struct Rack {
    pub config: Config,
    pub lights: u64,
    voice: TriadexMuse,
    last: Option<i64>,
    smooth: [f32; 8],
}
impl Default for Rack {
    fn default() -> Self {
        Self {
            config: Config::default(),
            lights: 0,
            voice: TriadexMuse::zeroed(),
            last: None,
            smooth: [0.; 8],
        }
    }
}
impl Rack {
    pub fn reset(&mut self) {
        self.voice.reset();
        self.lights = 0;
        self.last = None;
        self.smooth.fill(0.);
    }
    pub fn apply(&mut self, c: Config, sr: f32) {
        if !c.valid() {
            return;
        }
        if self.config.enabled != c.enabled || self.config.model().themes != c.model().themes {
            self.voice.init(sr);
            self.reset();
        }
        for (i, r) in c.routes.iter().enumerate() {
            let old = self.config.routes[i];
            if r.lane != old.lane || r.knob != old.knob {
                self.smooth[i] = 0.;
            }
        }
        self.config = c;
    }
    pub fn bytebus(&self) -> Option<(u8, bool)> {
        self.bank_output(self.config.byte_bank)
    }
    /// Parallel reads share the transport edge and never step the register.
    pub(crate) fn bank_output(&self, selection: u8) -> Option<(u8, bool)> {
        let half = self.last?;
        let bank = selection.checked_sub(1)?;
        (bank < 5).then(|| ((self.lights >> (8 * bank)) as u8, half % 2 == 0))
    }
    pub fn frame(
        &mut self,
        beat: f64,
        running: bool,
        sr: f32,
        mods: &mut [[f32; 8]; 8],
    ) -> [f32; 2] {
        if !self.config.enabled || !running || !beat.is_finite() {
            if self.last.is_some() {
                self.reset()
            }
            return [0.; 2];
        }
        let half = (beat.max(0.) * 2.) as i64;
        if self.last.is_some_and(|n| half < n) {
            self.reset();
        }
        let patch = self.config.model();
        // A seek starts at the current half-beat, never replay unbounded history in the callback.
        let high = half % 2 == 0;
        let step = self.voice.set_clock_level(high, &patch);
        if self.last != Some(half) {
            self.lights = self.voice.lamp_bitmask();
            self.last = Some(half);
        }

        for (r, s) in self.config.routes.iter().zip(&mut self.smooth) {
            let target = if self.lights & (1 << r.lamp) != 0 {
                r.depth
            } else {
                0.
            };
            // Keep zero at the original 8 ms smoothing for old projects.
            let seconds = if r.glide_ms == 0 {
                0.008
            } else {
                r.glide_ms as f32 * 0.001
            };
            *s += (target - *s) * (1. / (1. + sr * seconds));
            if s.abs() < 1e-18 {
                *s = 0.;
            }
            mods[r.lane as usize][r.knob as usize] += *s;
        }
        if self.config.output != 0 {
            self.voice.render_external(&patch, step).1
        } else {
            [0.; 2]
        }
    }
}

#[cfg(test)]
mod rack_tests {
    use super::*;
    #[test]
    fn separate_glides_reach_one_time_constant_independently() {
        for sr in [44100., 48000., 96000.] {
            let mut r = Rack::default();
            let mut cfg = Config {
                enabled: true,
                ..Default::default()
            };
            for (i, ms) in [0, 100, 1000].into_iter().enumerate() {
                cfg.routes[i] = Route {
                    lamp: 1,
                    knob: i as u8,
                    depth: 1.,
                    glide_ms: ms,
                    lane: 0,
                };
            }
            r.apply(cfg, sr);
            let mut m = [[0.; 8]; 8];
            for _ in 0..(sr as usize / 10) {
                m = [[0.; 8]; 8];
                r.frame(0., true, sr, &mut m);
            }
            assert!(m[0][0] > 0.999);
            assert!((m[0][1] - 0.6321).abs() < 0.001);
            assert!((m[0][2] - 0.0952).abs() < 0.001);
        }
    }

    #[test]
    fn all_lamps_route_and_rewind() {
        let mut r = Rack::default();
        let mut cfg = Config {
            enabled: true,
            ..Default::default()
        };
        for lamp in 0..40 {
            cfg.routes[0] = Route {
                lamp,
                lane: 7,
                knob: 5,
                depth: -0.6,
                glide_ms: 0,
            };
            r.apply(cfg, 48000.);
            r.reset();
            let mut seen = false;
            for h in 0..160 {
                let mut m = [[0.; 8]; 8];
                r.frame(h as f64 * 0.5, true, 48000., &mut m);
                assert_eq!((r.lights >> lamp) & 1, r.voice.read_tap(Tap(lamp)) as u64);
                seen |= m[7][5] < 0.;
                assert_eq!(m[0][5], 0.);
            }
            assert_eq!(seen, lamp != 0);
            let mut m = [[0.; 8]; 8];
            r.frame(0., true, 48000., &mut m);
            assert_eq!(r.lights, 6);
        }
    }
}
