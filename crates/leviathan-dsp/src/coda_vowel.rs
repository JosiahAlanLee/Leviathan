// SPDX-License-Identifier: BSD-3-Clause
// Copyright (c) 2026, Josiah Alan Lee

//! Time-stretched sperm whale (*Physeter macrocephalus*) distal air-sac vowel
//! resonator and spermaceti organ inter-pulse interval (IPI) waveguide.
//!
//! # Acoustic and musical model
//!
//! Grounded in the source-filter analysis of Eastern Caribbean (EC1) sperm whale
//! codas by Beguš et al. (2025, *Open Mind* 9: 1849-1874; 2026, *Proc. R. Soc. B*
//! 293: 20252994):
//!
//! - **Phonic lips (excitation source)**: Short bi-exponential broadband flow-derivative
//!   pulses (zero DC net area), triggered either as individual clicks (`SingleClick`)
//!   or across culturally learned multi-click coda rhythms (`1+1+3`, `5R`, `9i`).
//! - **Distal air sac (cavity formant filter)**: Modeled as a variable-length
//!   closed air cavity (`2.0..=5.0 cm`, speed of sound in air `c = 34,300 cm/s`,
//!   standing-wave modes `f_n = n * c / (2 * L)` for single-formant `a-coda` vowels,
//!   morphing continuously into coupled dual-formant `i-coda` modes calibrated to
//!   tagged focal Dominica whales: EC1 Corpus, Atwood, Fork, Pinchy, and TBB).
//! - **8x vocal register time-stretch (`time_stretch = 8.0` default)**: At native
//!   hydrophone speed (`1.0x`), coda formants sit at `3.5..8.0 kHz` with a `3.1 ms`
//!   spermaceti IPI (`322.6 Hz` comb spacing). At `8.0x` slowdown, formants drop
//!   into the human vocal band (`440..980 Hz`) and the spermaceti delay expands to
//!   `24.8 ms` (`40.3 Hz` sub-bass comb waveguide), playable chromatically via 1 V/Oct.
//! - **Coarticulation & diphthongs**: `diphthong_cm` glides effective distal-sac
//!   length across a coda phrase (reproducing rising and falling coda diphthongs
//!   such as coda `6889`: `2.19 cm -> 2.68 cm`), while `coarticulation` applies
//!   biomechanical carryover inertia across vowel transitions.
//! - **First-pulse isolation (`first_pulse_gate`)**: Crossfades from full multi-pulse
//!   spermaceti IPI comb-echo feedback (`0.0`) to isolated single-pulse distal-sac
//!   formant radiation (`1.0`, analogous to the `3.5 ms` pre-IPI Welch window).
//!
//! All processing is `#![no_std]`, zero-allocation, unconditionally contractive in
//! its complex modal resonators, and initialized in-place without large stack copies.

use core::f64::consts::{PI, TAU};
use core::mem::MaybeUninit;
use core::ptr;

use crate::droid_math::{exp, tanh};

/// Clean-room approximation notice required until physical hydrophone/bench validation.
pub const CODA_VOWEL_PARITY_NOTICE: &str =
    "Time-stretched source-filter and spermaceti waveguide approximation inspired by Begus et al. (2025, 2026); biological and hydrophone parity have not been established.";

/// Power-of-two spermaceti waveguide delay buffer (`8192` frames = `170.6 ms` @ 48 kHz).
pub const SPERMACETI_BUF_LEN: usize = 8192;
const SPERMACETI_MASK: usize = SPERMACETI_BUF_LEN - 1;

const SPEED_OF_SOUND_AIR_CM_S: f32 = 34_300.0_f32;
const MIN_SAMPLE_RATE: f32 = 8_000.0_f32;
const MAX_SAMPLE_RATE: f32 = 384_000.0_f32;
const DEFAULT_SAMPLE_RATE: f32 = 48_000.0_f32;
const SUBNORMAL_FLOOR_F32: f32 = 1.0e-20_f32;
const SUBNORMAL_FLOOR_F64: f64 = 1.0e-30_f64;
/// Below this the stereo side is folded towards mono, so the low end stays centred.
const SIDE_MONO_HZ: f32 = 200.0_f32;

/// Tagged focal Dominica EC1 sperm whale LPC formant calibrations (Hz at `1.0x` native scale)
/// from Table 2 of Beguš et al. (2025), *Open Mind* 9: 1849-1874.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum WhaleProfile {
    Ec1Corpus = 0,
    Atwood = 1,
    Fork = 2,
    Pinchy = 3,
    Tbb = 4,
}

impl Default for WhaleProfile {
    fn default() -> Self {
        Self::Ec1Corpus
    }
}

impl WhaleProfile {
    pub const ALL: [Self; 5] = [
        Self::Ec1Corpus,
        Self::Atwood,
        Self::Fork,
        Self::Pinchy,
        Self::Tbb,
    ];

    pub const fn id(self) -> u8 {
        self as u8
    }

    pub const fn from_id(id: u8) -> Option<Self> {
        match id {
            0 => Some(Self::Ec1Corpus),
            1 => Some(Self::Atwood),
            2 => Some(Self::Fork),
            3 => Some(Self::Pinchy),
            4 => Some(Self::Tbb),
            _ => None,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Ec1Corpus => "EC1 Corpus",
            Self::Atwood => "Atwood",
            Self::Fork => "Fork",
            Self::Pinchy => "Pinchy",
            Self::Tbb => "TBB",
        }
    }

    /// Returns `(a_f1_hz, i_f1_hz, i_f2_hz)` at native `1.0x` hydrophone scale.
    #[inline]
    pub const fn native_formants_hz(self) -> (f32, f32, f32) {
        match self {
            Self::Ec1Corpus => (5780.0_f32, 3757.0_f32, 6579.0_f32),
            Self::Atwood => (6266.0_f32, 3586.0_f32, 6563.0_f32),
            Self::Fork => (5738.0_f32, 3830.0_f32, 6414.0_f32),
            Self::Pinchy => (6015.0_f32, 3649.0_f32, 6497.0_f32),
            Self::Tbb => (5464.0_f32, 4386.0_f32, 7290.0_f32),
        }
    }

    /// Reference closed-tube distal air-sac length (cm) corresponding to `a_f1_hz`.
    #[inline]
    pub fn reference_length_cm(self) -> f32 {
        let (a_f1, _, _) = self.native_formants_hz();
        SPEED_OF_SOUND_AIR_CM_S / (2.0_f32 * a_f1)
    }
}

/// Phonic-lip click trigger pattern per Strike gate edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum CodaRhythm {
    /// Fires one multi-pulse phonic-lip click per Strike (for row-by-row tracker sequencing).
    SingleClick = 0,
    /// Eastern Caribbean `1+1+3` 5-click rhythm (`click ... click ... click-click-click`).
    Coda113 = 1,
    /// Isochronous `5R` 5-click regular rhythm.
    Regular5R = 2,
    /// Decelerating `9i` 9-click rhythm with increasing inter-click intervals.
    Increasing9i = 3,
}

impl Default for CodaRhythm {
    fn default() -> Self {
        Self::Coda113
    }
}

impl CodaRhythm {
    pub const ALL: [Self; 4] = [
        Self::SingleClick,
        Self::Coda113,
        Self::Regular5R,
        Self::Increasing9i,
    ];

    pub const fn id(self) -> u8 {
        self as u8
    }

    pub const fn from_id(id: u8) -> Option<Self> {
        match id {
            0 => Some(Self::SingleClick),
            1 => Some(Self::Coda113),
            2 => Some(Self::Regular5R),
            3 => Some(Self::Increasing9i),
            _ => None,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::SingleClick => "Single Click",
            Self::Coda113 => "1+1+3 Coda",
            Self::Regular5R => "5R Regular",
            Self::Increasing9i => "9i Decelerating",
        }
    }

    /// Normalized click onset times in `0.0..=1.0` across `coda_duration_s`.
    #[inline]
    pub const fn onsets(self) -> &'static [f32] {
        match self {
            Self::SingleClick => &[0.0_f32],
            Self::Coda113 => &[0.0_f32, 0.327_f32, 0.655_f32, 0.827_f32, 1.0_f32],
            Self::Regular5R => &[0.0_f32, 0.25_f32, 0.50_f32, 0.75_f32, 1.0_f32],
            Self::Increasing9i => &[
                0.0_f32, 0.072_f32, 0.154_f32, 0.248_f32, 0.355_f32, 0.478_f32, 0.619_f32,
                0.780_f32, 0.965_f32,
            ],
        }
    }
}

/// Curated acoustic presets spanning the 8x slowed diphthong, monophthongs, and native click.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum CodaPreset {
    SlowedDiphthong8x = 0,
    SlowedVowelA8x = 1,
    SlowedVowelI8x = 2,
    NativeHydrophone1x = 3,
    AbyssalDrone16x = 4,
}

impl CodaPreset {
    pub const ALL: [Self; 5] = [
        Self::SlowedDiphthong8x,
        Self::SlowedVowelA8x,
        Self::SlowedVowelI8x,
        Self::NativeHydrophone1x,
        Self::AbyssalDrone16x,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::SlowedDiphthong8x => "8x Slowed Diphthong (1+1+3)",
            Self::SlowedVowelA8x => "8x EC1 a-Vowel Click",
            Self::SlowedVowelI8x => "8x EC1 i-Vowel Click",
            Self::NativeHydrophone1x => "1x Native Hydrophone Coda",
            Self::AbyssalDrone16x => "16x Abyssal Spermaceti Comb",
        }
    }

    pub fn params(self) -> CodaVowelParams {
        let base = CodaVowelParams::default();
        match self {
            Self::SlowedDiphthong8x => base,
            Self::SlowedVowelA8x => CodaVowelParams {
                rhythm: CodaRhythm::SingleClick,
                sac_length_cm: 2.97_f32,
                diphthong_cm: 0.0_f32,
                vowel_morph: 0.0_f32,
                ..base
            },
            Self::SlowedVowelI8x => CodaVowelParams {
                rhythm: CodaRhythm::SingleClick,
                sac_length_cm: 2.97_f32,
                diphthong_cm: 0.0_f32,
                vowel_morph: 1.0_f32,
                formant_q: 7.5_f32,
                ..base
            },
            Self::NativeHydrophone1x => CodaVowelParams {
                time_stretch: 1.0_f32,
                rhythm: CodaRhythm::Coda113,
                sac_length_cm: 2.85_f32,
                diphthong_cm: 0.0_f32,
                profile: WhaleProfile::Pinchy,
                vowel_morph: 1.0_f32,
                ..base
            },
            Self::AbyssalDrone16x => CodaVowelParams {
                time_stretch: 16.0_f32,
                rhythm: CodaRhythm::Increasing9i,
                sac_length_cm: 3.40_f32,
                diphthong_cm: -0.90_f32,
                vowel_morph: 0.65_f32,
                echo_decay: 0.78_f32,
                formant_q: 10.5_f32,
                coda_duration_s: 2.40_f32,
                stereo_spread: 0.70_f32,
                ..base
            },
        }
    }
}

/// Authored parameters for a [`CodaVowel`] Patch Studio node.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CodaVowelParams {
    pub profile: WhaleProfile,
    pub rhythm: CodaRhythm,
    /// Temporal slowdown factor (`1.0..=16.0`; `8.0` shifts `4-8 kHz` whale formants to `500-1000 Hz`).
    pub time_stretch: f32,
    /// Initial distal air-sac cavity length in centimeters (`2.0..=5.0`).
    pub sac_length_cm: f32,
    /// Cavity length delta across a coda phrase (`-1.5..=1.5 cm`; positive = falling formant diphthong).
    pub diphthong_cm: f32,
    /// Continuous vowel quality (`0.0` = single-formant `a-coda`, `1.0` = dual-formant `i-coda`).
    pub vowel_morph: f32,
    /// Inter-coda biomechanical air-sac carryover slew (`0.0..=1.0`).
    pub coarticulation: f32,
    /// Native spermaceti organ inter-pulse interval in milliseconds (`1.5..=6.0`, focal mean `3.1`).
    pub ipi_ms: f32,
    /// Spermaceti reflection feedback gain (`0.0..=0.88`).
    pub echo_decay: f32,
    /// First-pulse isolation (`0.0` = full IPI comb echoes, `1.0` = un-combed distal-sac tap).
    pub first_pulse_gate: f32,
    /// Resonator quality factor `Q` (`3.0..=16.0`).
    pub formant_q: f32,
    /// Total duration of multi-click coda rhythms in seconds (`0.08..=4.0`).
    pub coda_duration_s: f32,
    /// Gain applied to external `Excite L/R` audio entering the distal air sac (`0.0..=2.0`).
    pub input_gain: f32,
    /// Off-axis junk radiation stereo tap offset (`0.0..=1.0`; `0.0` = exact dual mono).
    pub stereo_spread: f32,
    /// Phonic-lip strike excitation level (`0.0..=1.0`).
    pub strike_level: f32,
}

impl Default for CodaVowelParams {
    fn default() -> Self {
        Self {
            profile: WhaleProfile::Ec1Corpus,
            rhythm: CodaRhythm::Coda113,
            time_stretch: 8.0_f32,
            sac_length_cm: 2.19_f32,
            diphthong_cm: 0.66_f32,
            vowel_morph: 0.0_f32,
            coarticulation: 0.35_f32,
            ipi_ms: 3.10_f32,
            echo_decay: 0.45_f32,
            first_pulse_gate: 0.0_f32,
            formant_q: 6.5_f32,
            coda_duration_s: 1.15_f32,
            input_gain: 1.0_f32,
            stereo_spread: 0.35_f32,
            strike_level: 0.85_f32,
        }
    }
}

impl CodaVowelParams {
    #[inline]
    pub fn is_valid(&self) -> bool {
        let range = |x: f32, lo: f32, hi: f32| x.is_finite() && (lo..=hi).contains(&x);
        range(self.time_stretch, 1.0_f32, 16.0_f32)
            && range(self.sac_length_cm, 2.0_f32, 5.0_f32)
            && range(self.diphthong_cm, -1.5_f32, 1.5_f32)
            && range(self.vowel_morph, 0.0_f32, 1.0_f32)
            && range(self.coarticulation, 0.0_f32, 1.0_f32)
            && range(self.ipi_ms, 1.5_f32, 6.0_f32)
            && range(self.echo_decay, 0.0_f32, 0.88_f32)
            && range(self.first_pulse_gate, 0.0_f32, 1.0_f32)
            && range(self.formant_q, 3.0_f32, 16.0_f32)
            && range(self.coda_duration_s, 0.08_f32, 4.0_f32)
            && range(self.input_gain, 0.0_f32, 2.0_f32)
            && range(self.stereo_spread, 0.0_f32, 1.0_f32)
            && range(self.strike_level, 0.0_f32, 1.0_f32)
    }

    #[inline]
    fn sanitized(&self) -> Self {
        let defaults = Self::default();
        let clean = |x: f32, lo: f32, hi: f32, def: f32| {
            if x.is_finite() {
                x.clamp(lo, hi)
            } else {
                def
            }
        };
        Self {
            profile: self.profile,
            rhythm: self.rhythm,
            time_stretch: clean(self.time_stretch, 1.0_f32, 16.0_f32, defaults.time_stretch),
            sac_length_cm: clean(self.sac_length_cm, 2.0_f32, 5.0_f32, defaults.sac_length_cm),
            diphthong_cm: clean(self.diphthong_cm, -1.5_f32, 1.5_f32, defaults.diphthong_cm),
            vowel_morph: clean(self.vowel_morph, 0.0_f32, 1.0_f32, defaults.vowel_morph),
            coarticulation: clean(
                self.coarticulation,
                0.0_f32,
                1.0_f32,
                defaults.coarticulation,
            ),
            ipi_ms: clean(self.ipi_ms, 1.5_f32, 6.0_f32, defaults.ipi_ms),
            echo_decay: clean(self.echo_decay, 0.0_f32, 0.88_f32, defaults.echo_decay),
            first_pulse_gate: clean(
                self.first_pulse_gate,
                0.0_f32,
                1.0_f32,
                defaults.first_pulse_gate,
            ),
            formant_q: clean(self.formant_q, 3.0_f32, 16.0_f32, defaults.formant_q),
            coda_duration_s: clean(
                self.coda_duration_s,
                0.08_f32,
                4.0_f32,
                defaults.coda_duration_s,
            ),
            input_gain: clean(self.input_gain, 0.0_f32, 2.0_f32, defaults.input_gain),
            stereo_spread: clean(self.stereo_spread, 0.0_f32, 1.0_f32, defaults.stereo_spread),
            strike_level: clean(self.strike_level, 0.0_f32, 1.0_f32, defaults.strike_level),
        }
    }

    /// Compute scaled `(f1_hz, f2_hz, mode2_weight, effective_ipi_ms)` for UI and DSP readouts.
    #[inline]
    pub fn effective_acoustics(&self, sac_cm: f32, pitch_ratio: f32) -> (f32, f32, f32, f32) {
        let p = self.sanitized();
        let len = if sac_cm.is_finite() {
            sac_cm.clamp(1.25_f32, 6.5_f32)
        } else {
            p.sac_length_cm
        };
        let pitch = if pitch_ratio.is_finite() {
            pitch_ratio.clamp(0.125_f32, 8.0_f32)
        } else {
            1.0_f32
        };

        // Closed-tube single-formant `a-coda` modes at native 1x scale
        let a_f1_native = SPEED_OF_SOUND_AIR_CM_S / (2.0_f32 * len);
        let a_f2_native = 2.0_f32 * a_f1_native;

        // Coupled dual-formant `i-coda` modes scaled inversely by cavity length
        let (_, i_f1_ref, i_f2_ref) = p.profile.native_formants_hz();
        let len_scale = p.profile.reference_length_cm() / len;
        let i_f1_native = i_f1_ref * len_scale;
        let i_f2_native = i_f2_ref * len_scale;

        let morph = p.vowel_morph;
        let f1_native = a_f1_native + (i_f1_native - a_f1_native) * morph;
        let f2_native = a_f2_native + (i_f2_native - a_f2_native) * morph;
        let amp2 = 0.34_f32 + (0.90_f32 - 0.34_f32) * morph;

        let scale = pitch / p.time_stretch;
        let eff_ipi_ms = (p.ipi_ms * p.time_stretch) / pitch;
        (f1_native * scale, f2_native * scale, amp2, eff_ipi_ms)
    }
}

/// Per-sample outputs emitted by [`CodaVowel::process`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CodaVowelFrame {
    /// Stereo junk/water-radiated signal (distal air sac + spermaceti IPI comb echoes).
    pub stereo: [f32; 2],
    /// Direct first-pulse distal air-sac tap prior to spermaceti waveguide feedback.
    pub distal_sac: [f32; 2],
    /// Normalized `0.0..=1.0` vocal amplitude follower (`0..10 V` on the `Envelope` CV jack).
    pub envelope: f32,
}

#[inline]
fn flush_f32(x: f32) -> f32 {
    if !x.is_finite() || x.abs() < SUBNORMAL_FLOOR_F32 {
        0.0_f32
    } else {
        x
    }
}

#[inline]
fn sin_cos_wide(angle_rad: f64) -> (f64, f64) {
    use core::f64::consts::FRAC_PI_2;
    let mut x = angle_rad - ((angle_rad / TAU) as i64 as f64) * TAU;
    if x > PI {
        x -= TAU;
    } else if x < -PI {
        x += TAU;
    }
    let (xr, sign_cos) = if x > FRAC_PI_2 {
        (PI - x, -1.0_f64)
    } else if x < -FRAC_PI_2 {
        (-PI - x, -1.0_f64)
    } else {
        (x, 1.0_f64)
    };
    let xx = xr * xr;
    let s = xr
        * (1.0_f64
            + xx * (-1.0_f64 / 6.0_f64
                + xx * (1.0_f64 / 120.0_f64
                    + xx * (-1.0_f64 / 5040.0_f64
                        + xx * (1.0_f64 / 362_880.0_f64
                            + xx * (-1.0_f64 / 39_916_800.0_f64
                                + xx * (1.0_f64 / 6_227_020_800.0_f64)))))));
    let c_mag = (1.0_f64 - s * s).max(0.0_f64);
    // Newton-Raphson sqrt in pure core f64 (no libm / std)
    let c = if c_mag <= 0.0_f64 {
        0.0_f64
    } else {
        let mut g = if c_mag > 0.25_f64 { 0.85_f64 } else { 0.35_f64 };
        g = 0.5_f64 * (g + c_mag / g);
        g = 0.5_f64 * (g + c_mag / g);
        g = 0.5_f64 * (g + c_mag / g);
        g = 0.5_f64 * (g + c_mag / g);
        0.5_f64 * (g + c_mag / g)
    };
    (s, c * sign_cos)
}

/// Real-time `#![no_std]` sperm whale distal air-sac & spermaceti IPI synthesizer.
#[derive(Clone)]
pub struct CodaVowel {
    spermaceti_line: [f32; SPERMACETI_BUF_LEN],
    write_pos: usize,
    z1_re: f64,
    z1_im: f64,
    z2_re: f64,
    z2_im: f64,
    phonic_fast: f32,
    phonic_slow: f32,
    phonic_norm: f32,
    oil_lp: f32,
    side_lp: f32,
    env_follow: f32,
    slewed_vowel: f32,
    slewed_sac_cm: f32,
    slew_initialized: bool,
    phrase_active: bool,
    phrase_elapsed_s: f32,
    single_glide_s: f32,
    phrase_vel: f32,
    next_click_idx: u8,
}

impl Default for CodaVowel {
    fn default() -> Self {
        Self {
            spermaceti_line: [0.0_f32; SPERMACETI_BUF_LEN],
            write_pos: 0,
            z1_re: 0.0_f64,
            z1_im: 0.0_f64,
            z2_re: 0.0_f64,
            z2_im: 0.0_f64,
            phonic_fast: 0.0_f32,
            phonic_slow: 0.0_f32,
            phonic_norm: 0.0_f32,
            oil_lp: 0.0_f32,
            side_lp: 0.0_f32,
            env_follow: 0.0_f32,
            slewed_vowel: 0.0_f32,
            slewed_sac_cm: 0.0_f32,
            slew_initialized: false,
            phrase_active: false,
            phrase_elapsed_s: 0.0_f32,
            single_glide_s: 0.0_f32,
            phrase_vel: 0.0_f32,
            next_click_idx: 0,
        }
    }
}

impl core::fmt::Debug for CodaVowel {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("CodaVowel")
            .field("write_pos", &self.write_pos)
            .field("env_follow", &self.env_follow)
            .field("phrase_active", &self.phrase_active)
            .finish()
    }
}

impl CodaVowel {
    /// Stack-safe in-place zero initialization for heap-allocated `PatchState` pools (PR `#202`).
    #[inline]
    pub fn init(slot: &mut MaybeUninit<Self>) -> &mut Self {
        // SAFETY: Every field of `CodaVowel` has an all-zero quiescent representation
        // (`0.0` floats, `0` indices, `false` booleans) and no Drop implementation.
        unsafe {
            ptr::write_bytes(slot.as_mut_ptr(), 0, 1);
            slot.assume_init_mut()
        }
    }

    /// Clear all ringing air-sac modes, spermaceti waveguide echoes, and active coda schedules
    /// in place without placing a `32 KB` temporary struct on the call stack.
    pub fn reset(&mut self) {
        self.spermaceti_line.fill(0.0_f32);
        self.write_pos = 0;
        self.z1_re = 0.0_f64;
        self.z1_im = 0.0_f64;
        self.z2_re = 0.0_f64;
        self.z2_im = 0.0_f64;
        self.phonic_fast = 0.0_f32;
        self.phonic_slow = 0.0_f32;
        self.phonic_norm = 0.0_f32;
        self.oil_lp = 0.0_f32;
        self.side_lp = 0.0_f32;
        self.env_follow = 0.0_f32;
        self.slewed_vowel = 0.0_f32;
        self.slewed_sac_cm = 0.0_f32;
        self.slew_initialized = false;
        self.phrase_active = false;
        self.phrase_elapsed_s = 0.0_f32;
        self.single_glide_s = 0.0_f32;
        self.phrase_vel = 0.0_f32;
        self.next_click_idx = 0;
    }

    /// Instantaneous envelope follower reading (`0.0..=1.0`).
    #[inline]
    pub fn envelope(&self) -> f32 {
        self.env_follow
    }

    #[inline]
    fn trigger_phonic_click(&mut self, amp: f32, tau_fast_s: f32, tau_slow_s: f32) {
        // Zero-DC bi-exponential impulse: integral of (a_fast * e^(-t/tf) - a_slow * e^(-t/ts)) = 0
        // when a_slow = a_fast * (tf / ts).
        let ratio = (tau_fast_s / tau_slow_s.max(1.0e-6_f32)).clamp(0.05_f32, 0.85_f32);
        self.phonic_fast += amp;
        self.phonic_slow += amp * ratio;
        self.phonic_norm = (1.0_f32 / (1.0_f32 - ratio)).min(4.0_f32);
    }

    #[inline]
    fn read_fractional(&self, delay_samples: f32) -> f32 {
        let max_d = (SPERMACETI_BUF_LEN - 4) as f32;
        let d = delay_samples.clamp(1.0_f32, max_d);
        let whole = d as usize;
        let frac = d - (whole as f32);
        let idx0 = (self.write_pos + SPERMACETI_BUF_LEN - whole) & SPERMACETI_MASK;
        let idx1 = (self.write_pos + SPERMACETI_BUF_LEN - whole - 1) & SPERMACETI_MASK;
        let s0 = self.spermaceti_line[idx0];
        let s1 = self.spermaceti_line[idx1];
        s0 + frac * (s1 - s0)
    }

    /// Advance one sample frame.
    ///
    /// - `pitch_ratio`: `1.0` at `0 V` (`C4 = 261.62558 Hz`), `2.0` at `+1 V`, `0.5` at `-1 V`.
    /// - `strike`: rising Strike gate / tracker retrigger edge.
    /// - `velocity`: `0.0..=1.0` strike velocity (`Strength / 10 V`).
    /// - `ext_in`: external stereo audio blown into the distal air-sac cavity.
    pub fn process(
        &mut self,
        pitch_ratio: f32,
        sample_rate: f32,
        strike: bool,
        velocity: f32,
        ext_in: [f32; 2],
        params: &CodaVowelParams,
    ) -> CodaVowelFrame {
        let sr = if sample_rate.is_finite() {
            sample_rate.clamp(MIN_SAMPLE_RATE, MAX_SAMPLE_RATE)
        } else {
            DEFAULT_SAMPLE_RATE
        };
        let dt = 1.0_f32 / sr;
        let p = params.sanitized();
        let pitch = if pitch_ratio.is_finite() {
            pitch_ratio.clamp(0.125_f32, 8.0_f32)
        } else {
            1.0_f32
        };
        let vel = if velocity.is_finite() {
            velocity.clamp(0.0_f32, 1.0_f32)
        } else {
            0.0_f32
        };
        let ext_l = if ext_in[0].is_finite() {
            ext_in[0].clamp(-8.0_f32, 8.0_f32)
        } else {
            0.0_f32
        };
        let ext_r = if ext_in[1].is_finite() {
            ext_in[1].clamp(-8.0_f32, 8.0_f32)
        } else {
            0.0_f32
        };

        // Phonic-lip pulse constants scale mildly with time_stretch / pitch so
        // 8x slowed clicks have rich vocal body while 1x clicks stay crisp impulses.
        let pulse_scale = (p.time_stretch / pitch).clamp(0.25_f32, 24.0_f32);
        let tau_fast = 0.000_065_f32 * (1.0_f32 + 0.35_f32 * (pulse_scale - 1.0_f32).max(0.0_f32));
        let tau_slow = 0.000_260_f32 * (1.0_f32 + 0.45_f32 * (pulse_scale - 1.0_f32).max(0.0_f32));

        let onsets = p.rhythm.onsets();
        if strike {
            let amp = vel * p.strike_level;
            self.phrase_vel = amp;
            self.phrase_elapsed_s = 0.0_f32;
            self.single_glide_s = 0.0_f32;
            if amp > 0.0_f32 {
                self.trigger_phonic_click(amp, tau_fast, tau_slow);
            }
            if onsets.len() > 1 && amp > 0.0_f32 {
                self.phrase_active = true;
                self.next_click_idx = 1;
            } else {
                self.phrase_active = false;
                self.next_click_idx = 0;
            }
        } else if self.phrase_active {
            self.phrase_elapsed_s += dt;
            while (self.next_click_idx as usize) < onsets.len() {
                let target_t = onsets[self.next_click_idx as usize] * p.coda_duration_s;
                if self.phrase_elapsed_s >= target_t {
                    self.trigger_phonic_click(self.phrase_vel, tau_fast, tau_slow);
                    self.next_click_idx += 1;
                } else {
                    break;
                }
            }
            if (self.next_click_idx as usize) >= onsets.len()
                && self.phrase_elapsed_s >= p.coda_duration_s
            {
                self.phrase_active = false;
            }
        } else {
            self.single_glide_s = (self.single_glide_s + dt).min(10.0_f32);
        }

        // Normalized diphthong progress `u in 0..=1` across coda phrase (or single-click tail)
        let dip_u = if onsets.len() > 1 {
            (self.phrase_elapsed_s / p.coda_duration_s.max(0.05_f32)).clamp(0.0_f32, 1.0_f32)
        } else {
            let single_span = (0.018_f32 * pulse_scale).max(0.008_f32);
            (self.single_glide_s / single_span).clamp(0.0_f32, 1.0_f32)
        };

        let target_sac_cm = (p.sac_length_cm + p.diphthong_cm * dip_u).clamp(1.35_f32, 6.25_f32);
        let target_vowel = p.vowel_morph;

        if !self.slew_initialized {
            self.slewed_sac_cm = target_sac_cm;
            self.slewed_vowel = target_vowel;
            self.slew_initialized = true;
        } else {
            // Coarticulation slew: 1.5 ms minimum anti-zipper up to 180 ms inter-coda carryover
            let tau_coart = 0.0015_f32 + 0.180_f32 * p.coarticulation * p.coarticulation;
            let alpha = 1.0_f32 - exp(-dt / tau_coart);
            self.slewed_sac_cm += alpha * (target_sac_cm - self.slewed_sac_cm);
            self.slewed_vowel += alpha * (target_vowel - self.slewed_vowel);
        }

        // Step phonic-lip bi-exponential source pulse
        let phonic_pulse =
            flush_f32((self.phonic_fast - self.phonic_slow) * self.phonic_norm.max(1.0_f32));
        self.phonic_fast = flush_f32(self.phonic_fast * exp(-dt / tau_fast));
        self.phonic_slow = flush_f32(self.phonic_slow * exp(-dt / tau_slow));

        let ext_mono = (ext_l + ext_r) * 0.5_f32 * p.input_gain;
        let excite = f64::from(phonic_pulse * 2.4_f32 + ext_mono);

        // Instantaneous distal air-sac formant frequencies
        let mut temp_params = p;
        temp_params.vowel_morph = self.slewed_vowel;
        let (raw_f1, raw_f2, amp2, eff_ipi_ms) =
            temp_params.effective_acoustics(self.slewed_sac_cm, pitch);
        let max_hz = 0.45_f32 * sr;
        let f1_hz = raw_f1.clamp(20.0_f32, max_hz);
        let f2_hz = raw_f2.clamp(20.0_f32, max_hz);
        let mode2_gain = if raw_f2 <= max_hz {
            f64::from(amp2)
        } else {
            0.0_f64
        };

        // Contractive 2-mode complex distal-sac resonators in f64
        let bw1 = (f1_hz / p.formant_q).max(4.0_f32);
        let r1 = f64::from(exp(-core::f32::consts::PI * bw1 * dt)).clamp(0.0_f64, 0.999_95_f64);
        let (s1, c1) = sin_cos_wide(TAU * f64::from(f1_hz) * f64::from(dt));
        let g1 = (1.0_f64 - r1) * 1.65_f64;
        let next_z1_re = r1 * (self.z1_re * c1 - self.z1_im * s1) + g1 * excite;
        let next_z1_im = r1 * (self.z1_re * s1 + self.z1_im * c1);
        if next_z1_re * next_z1_re + next_z1_im * next_z1_im < SUBNORMAL_FLOOR_F64 {
            self.z1_re = 0.0_f64;
            self.z1_im = 0.0_f64;
        } else {
            self.z1_re = next_z1_re;
            self.z1_im = next_z1_im;
        }

        let bw2 = (f2_hz / (p.formant_q * 1.08_f32)).max(6.0_f32);
        let r2 = f64::from(exp(-core::f32::consts::PI * bw2 * dt)).clamp(0.0_f64, 0.999_95_f64);
        let (s2, c2) = sin_cos_wide(TAU * f64::from(f2_hz) * f64::from(dt));
        let g2 = (1.0_f64 - r2) * 1.45_f64;
        let next_z2_re = r2 * (self.z2_re * c2 - self.z2_im * s2) + g2 * excite;
        let next_z2_im = r2 * (self.z2_re * s2 + self.z2_im * c2);
        if next_z2_re * next_z2_re + next_z2_im * next_z2_im < SUBNORMAL_FLOOR_F64 {
            self.z2_re = 0.0_f64;
            self.z2_im = 0.0_f64;
        } else {
            self.z2_re = next_z2_re;
            self.z2_im = next_z2_im;
        }

        let distal_mono = flush_f32((self.z1_im + mode2_gain * self.z2_im) as f32);

        // Spermaceti organ IPI waveguide delay loop
        let delay_center = ((eff_ipi_ms * 0.001_f32) * sr).clamp(2.0_f32, (SPERMACETI_BUF_LEN - 8) as f32);
        let fb = (p.echo_decay * (1.0_f32 - p.first_pulse_gate)).clamp(0.0_f32, 0.88_f32);

        let delayed_center = self.read_fractional(delay_center);
        // Gentle spermaceti oil high-frequency damping so echoes warm progressively
        let oil_cutoff = (11_000.0_f32 / (1.0_f32 + 0.35_f32 * (p.time_stretch - 1.0_f32)))
            .clamp(900.0_f32, 0.42_f32 * sr);
        let oil_g = 1.0_f32 - exp(-core::f32::consts::TAU * oil_cutoff * dt);
        self.oil_lp = flush_f32(self.oil_lp + oil_g * (delayed_center - self.oil_lp));

        let loop_write = distal_mono + fb * self.oil_lp;
        // Linear under normal headroom; soft guard only on extreme feedback + external overdrive
        let guarded_write = if loop_write.abs() <= 2.5_f32 {
            flush_f32(loop_write)
        } else {
            2.5_f32 * tanh(loop_write * 0.4_f32)
        };
        self.spermaceti_line[self.write_pos] = guarded_write;

        // Stereo junk/frontal-sac radiation taps (exact dual-mono when `stereo_spread == 0.0`)
        let (echo_l, echo_r) = if p.stereo_spread <= 0.0_f32 {
            (self.oil_lp, self.oil_lp)
        } else {
            let spread_delta = delay_center * (0.045_f32 * p.stereo_spread);
            let tap_l = self.read_fractional(delay_center - spread_delta);
            let tap_r = self.read_fractional(delay_center + spread_delta);
            (tap_l, tap_r)
        };

        self.write_pos = (self.write_pos + 1) & SPERMACETI_MASK;

        let ext_side = (ext_l - ext_r) * 0.25_f32 * p.input_gain * p.stereo_spread;
        let wide_l = distal_mono + fb * echo_l + ext_side;
        let wide_r = distal_mono + fb * echo_r - ext_side;
        // Fold the side below SIDE_MONO_HZ towards mono: the lows stay centred, the highs keep their width.
        let mid = 0.5_f32 * (wide_l + wide_r);
        let side = 0.5_f32 * (wide_l - wide_r);
        let side_g = 1.0_f32 - exp(-core::f32::consts::TAU * SIDE_MONO_HZ * dt);
        self.side_lp = flush_f32(self.side_lp + side_g * (side - self.side_lp));
        let side_hp = side - self.side_lp;
        let out_l = flush_f32(mid + side_hp);
        let out_r = flush_f32(mid - side_hp);

        // Peak-attack / smooth-release vocal envelope follower (0..=1)
        let inst_peak = out_l.abs().max(out_r.abs());
        let env_coeff = if inst_peak > self.env_follow {
            1.0_f32 - exp(-dt / 0.002_f32)
        } else {
            1.0_f32 - exp(-dt / 0.045_f32)
        };
        self.env_follow = flush_f32(self.env_follow + env_coeff * (inst_peak - self.env_follow))
            .clamp(0.0_f32, 1.0_f32);

        CodaVowelFrame {
            stereo: [out_l, out_r],
            distal_sac: [distal_mono, distal_mono],
            envelope: self.env_follow,
        }
    }
}

#[cfg(test)]
mod extended_tests {
    use super::*;

    fn assert_frame_finite(frame: &CodaVowelFrame) {
        for v in frame.stereo {
            assert!(v.is_finite(), "stereo sample must be finite, got {v}");
        }
    }

    #[test]
    fn whale_profile_ids_roundtrip() {
        for p in WhaleProfile::ALL {
            assert_eq!(WhaleProfile::from_id(p.id()), Some(p));
            assert!(p.reference_length_cm() > 0.0_f32);
            assert!(!p.name().is_empty());
        }
        assert_eq!(WhaleProfile::from_id(99), None);
    }

    #[test]
    fn rhythm_onsets_stay_within_unit_interval() {
        for r in CodaRhythm::ALL {
            let onsets = r.onsets();
            assert!(!onsets.is_empty());
            for &o in onsets {
                assert!((0.0_f32..=1.0_f32).contains(&o), "onset {o} out of range");
            }
            assert_eq!(onsets[0], 0.0_f32);
            assert!(!r.name().is_empty());
        }
    }

    #[test]
    fn presets_are_valid_params() {
        for preset in CodaPreset::ALL {
            assert!(preset.params().is_valid(), "preset {:?} invalid", preset);
        }
    }

    #[test]
    fn invalid_params_are_rejected() {
        let mut p = CodaVowelParams::default();
        assert!(p.is_valid());
        p.time_stretch = 0.0_f32;
        assert!(!p.is_valid());
        p.time_stretch = 8.0_f32;
        p.sac_length_cm = 99.0_f32;
        assert!(!p.is_valid());
        p.sac_length_cm = CodaVowelParams::default().sac_length_cm;
        p.echo_decay = 2.0_f32;
        assert!(!p.is_valid());
    }

    #[test]
    fn process_is_deterministic_for_same_inputs() {
        let params = CodaVowelParams::default();
        let mut a = CodaVowel::default();
        let mut b = CodaVowel::default();
        for i in 0..500 {
            let strike = i == 0;
            let fa = a.process(1.5_f32, 48_000.0_f32, strike, 0.8_f32, [0.1_f32; 2], &params);
            let fb = b.process(1.5_f32, 48_000.0_f32, strike, 0.8_f32, [0.1_f32; 2], &params);
            assert_eq!(fa, fb);
        }
    }

    #[test]
    fn process_is_finite_for_extreme_inputs() {
        let mut eng = CodaVowel::default();
        let params = CodaVowelParams::default();
        for &pitch in &[0.125_f32, 0.5_f32, 1.0_f32, 4.0_f32, 8.0_f32] {
            for &vel in &[0.0_f32, 0.5_f32, 1.0_f32] {
                let frame = eng.process(pitch, 48_000.0_f32, true, vel, [1.0_f32; 2], &params);
                assert_frame_finite(&frame);
            }
        }
    }

    #[test]
    fn process_handles_non_finite_pitch_and_rate() {
        let mut eng = CodaVowel::default();
        let params = CodaVowelParams::default();
        let frame = eng.process(f32::NAN, f32::NAN, true, 1.0_f32, [0.0; 2], &params);
        assert_frame_finite(&frame);
        let frame = eng.process(f32::INFINITY, 0.0_f32, true, 1.0_f32, [0.0; 2], &params);
        assert_frame_finite(&frame);
    }

    #[test]
    fn reset_clears_envelope_and_restores_initial_state() {
        let params = CodaVowelParams::default();
        let mut eng = CodaVowel::default();
        for i in 0..200 {
            eng.process(1.0_f32, 48_000.0_f32, i == 0, 1.0_f32, [0.0; 2], &params);
        }
        eng.reset();
        let mut fresh = CodaVowel::default();
        let a = eng.process(1.0_f32, 48_000.0_f32, true, 1.0_f32, [0.0; 2], &params);
        let b = fresh.process(1.0_f32, 48_000.0_f32, true, 1.0_f32, [0.0; 2], &params);
        assert_eq!(a, b);
    }

    #[test]
    fn idle_process_without_strike_produces_finite_output() {
        let mut eng = CodaVowel::default();
        let params = CodaVowelParams::default();
        for _ in 0..100 {
            let frame = eng.process(1.0_f32, 48_000.0_f32, false, 0.0_f32, [0.0; 2], &params);
            assert_frame_finite(&frame);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_params_are_valid_and_anchored_to_8x_slowed_diphthong() {
        let p = CodaVowelParams::default();
        assert!(p.is_valid());
        assert_eq!(p.time_stretch, 8.0_f32);
        let (f1_start, _, _, ipi_eff) = p.effective_acoustics(p.sac_length_cm, 1.0_f32);
        let (f1_end, _, _, _) =
            p.effective_acoustics(p.sac_length_cm + p.diphthong_cm, 1.0_f32);
        // 7,831 Hz / 8 ~= 978.9 Hz down to ~752.2 Hz, IPI 3.1 ms * 8 = 24.8 ms
        assert!((f1_start - 978.9_f32).abs() < 2.0_f32);
        assert!((f1_end - 752.2_f32).abs() < 2.0_f32);
        assert!((ipi_eff - 24.8_f32).abs() < 0.05_f32);
        for preset in CodaPreset::ALL {
            assert!(preset.params().is_valid());
        }
    }

    #[test]
    fn parameter_validation_rejects_nan_and_out_of_bounds_fields() {
        let base = CodaVowelParams::default();
        assert!(!(CodaVowelParams { time_stretch: 0.5, ..base }).is_valid());
        assert!(!(CodaVowelParams { sac_length_cm: 5.5, ..base }).is_valid());
        assert!(!(CodaVowelParams { echo_decay: 0.95, ..base }).is_valid());
        assert!(!(CodaVowelParams { ipi_ms: f32::NAN, ..base }).is_valid());
    }

    #[test]
    fn in_place_init_matches_default_and_zero_spread_is_exact_dual_mono() {
        let mut slot = MaybeUninit::<CodaVowel>::uninit();
        let engine = CodaVowel::init(&mut slot);
        let params = CodaVowelParams {
            rhythm: CodaRhythm::SingleClick,
            stereo_spread: 0.0_f32,
            ..CodaVowelParams::default()
        };
        let mut peak = 0.0_f32;
        for frame in 0..2400 {
            let out = engine.process(1.0_f32, 48_000.0_f32, frame == 0, 1.0_f32, [0.0; 2], &params);
            assert_eq!(out.stereo[0], out.stereo[1], "zero spread must stay dual mono");
            peak = peak.max(out.stereo[0].abs());
        }
        assert!(peak > 0.01_f32 && peak < 2.5_f32);
        assert!(engine.envelope() > 0.0_f32);
    }

    #[test]
    fn spermaceti_echo_arrives_at_stretched_ipi_and_first_pulse_gate_suppresses_it() {
        // At 4x stretch and 3.0 ms IPI -> effective echo delay = 12.0 ms = 576 samples @ 48 kHz.
        let base = CodaVowelParams {
            rhythm: CodaRhythm::SingleClick,
            time_stretch: 4.0_f32,
            ipi_ms: 3.0_f32,
            echo_decay: 0.75_f32,
            formant_q: 4.0_f32,
            sac_length_cm: 2.5_f32,
            diphthong_cm: 0.0_f32,
            stereo_spread: 0.0_f32,
            ..CodaVowelParams::default()
        };
        let gated = CodaVowelParams {
            first_pulse_gate: 1.0_f32,
            ..base
        };

        let mut full_eng = CodaVowel::default();
        let mut gate_eng = CodaVowel::default();
        let mut echo_window_diff = 0.0_f32;
        for i in 0..900 {
            let a = full_eng.process(1.0_f32, 48_000.0_f32, i == 0, 1.0_f32, [0.0; 2], &base);
            let b = gate_eng.process(1.0_f32, 48_000.0_f32, i == 0, 1.0_f32, [0.0; 2], &gated);
            // Before p1 arrives (< 560 samples), both outputs must match identically!
            if i < 560 {
                assert_eq!(a.stereo, b.stereo, "pre-echo frame {i}");
            }
            if i >= 576 && i < 720 {
                echo_window_diff += (a.stereo[0] - b.stereo[0]).abs();
            }
            // The isolated Distal Sac tap never contains spermaceti feedback
            assert_eq!(a.distal_sac, b.stereo, "distal tap must match un-combed gate");
        }
        assert!(
            echo_window_diff > 0.25_f32,
            "spermaceti p1 echo must appear at stretched IPI"
        );
    }

    #[test]
    fn coda_113_fires_multiple_clicks_and_reset_restores_exact_determinism() {
        let params = CodaVowelParams {
            rhythm: CodaRhythm::Coda113,
            coda_duration_s: 0.12_f32,
            time_stretch: 4.0_f32,
            ..CodaVowelParams::default()
        };
        let mut eng = CodaVowel::default();
        let mut early_energy = 0.0_f32;
        let mut late_click_energy = 0.0_f32;
        let first_run_first_sample =
            eng.process(1.0_f32, 48_000.0_f32, true, 0.9_f32, [0.0; 2], &params);
        for i in 1..6400 {
            let f = eng.process(1.0_f32, 48_000.0_f32, false, 0.9_f32, [0.0; 2], &params);
            if i < 400 {
                early_energy += f.distal_sac[0].abs();
            }
            if i > 5600 {
                late_click_energy += f.distal_sac[0].abs();
            }
        }
        assert!(early_energy > 0.1_f32);
        assert!(
            late_click_energy > 0.05_f32,
            "final click of 1+1+3 must re-excite distal sac near coda_duration_s"
        );

        eng.reset();
        assert_eq!(eng.envelope(), 0.0_f32);
        let after_reset = eng.process(1.0_f32, 48_000.0_f32, true, 0.9_f32, [0.0; 2], &params);
        assert_eq!(first_run_first_sample, after_reset);
    }

    #[test]
    fn non_finite_inputs_sanitize_cleanly_without_nan_propagation() {
        let mut eng = CodaVowel::default();
        let bad = CodaVowelParams {
            time_stretch: f32::NAN,
            sac_length_cm: f32::INFINITY,
            echo_decay: f32::NEG_INFINITY,
            ..CodaVowelParams::default()
        };
        for i in 0..128 {
            let out = eng.process(
                f32::NAN,
                f32::NAN,
                i == 0,
                f32::INFINITY,
                [f32::NAN, f32::INFINITY],
                &bad,
            );
            assert!(out.stereo[0].is_finite() && out.stereo[1].is_finite());
            assert!(out.distal_sac[0].is_finite() && out.envelope.is_finite());
        }
    }
}
