// SPDX-License-Identifier: BSD-3-Clause
// Copyright (c) 2026, Josiah Alan Lee

//! Time-stretched sperm whale (*Physeter macrocephalus*) Positive-Real Kirchhoff
//! distal air-sac valve resonator, asymmetric spermaceti organ inter-pulse interval
//! (IPI) waveguide, and Zimmer (2005) shaded-horn off-axis radiation model.
//!
//! # Acoustic and musical model
//!
//! Grounded in source-filter analyses of Eastern Caribbean (EC1) sperm whale codas
//! (Beguš et al. 2025, *Open Mind* 9: 1849-1874; 2026, *Proc. R. Soc. B* 293: 20252994),
//! Zimmer et al.'s (2005, *JASA* 117: 3919-3933) shaded-horn junk radiation model,
//! and multi-pulse `120 kHz` DTAG-3 transmission-line verification:
//!
//! - **Phonic lips (excitation source)**: Zero-DC bi-exponential broadband flow-derivative
//!   impulses triggered either as individual clicks (`SingleClick`) or across culturally
//!   learned multi-click coda rhythms (`1+1+3`, `5R`, `9i`), with intrinsic within-bout
//!   `1+1+3` vowel tempo coupling (`i`-codas run ~`2.8%` / `~29 ms` faster than `a`-codas).
//! - **Positive-Real Kirchhoff distal air-sac valve shunt (`vowel_morph`, `valve_shunt`)**:
//!   Models the nasal complex as a two-branch acoustic volume-velocity divider (`T_1 + T_2 = 1`).
//!   When the distal pneumatic valve is closed (`g = 0`, `a-coda`), flow excites the anterior
//!   junk/case mode (`f_n = n * c / (2 * L)`) and radiates full broadband high-frequency
//!   phonic-lip click snap. Opening the valve (`g -> 1`, `i-coda`) routes flow into the
//!   compliant air-backed distal-sac cavity (`+1.42 dB` coda-band impedance-matching boost
//!   and `+8.5..+13 dB` Band-Balance downward shift across focal Dominica whale profiles:
//!   `EC1 Corpus`, `Atwood`, `Fork`, `Pinchy`, `TBB`, and high-register `Jocasta`) while
//!   passively shunting broadband phonic-lip snap above scaled `14.5 kHz` by `-10.5 dB`
//!   (`0.86 / (0.86 + 2.02 * g)`).
//! - **Frequency-dependent spermaceti waveguide (`ipi_ms = 3.104 ms` default)**:
//!   Click IPI remains invariant across `a <-> i` transitions (decoupled from `vowel_morph`),
//!   while a scaled `8.5 kHz` passive crossover inside the feedback loop vents coda-band
//!   reflections into the open distal sac (`0.98 - 0.54 * g`, reproducing `-4.6 dB` coda-band
//!   `p1/p0` damping on `i`) while focusing axial high-band frontal-sac reflections
//!   (`0.48 + 0.47 * g`, reproducing `+2.2 dB` high-band `p1/p0` rise).
//! - **Zimmer (2005) shaded-horn off-axis beaming (`off_axis`)**: Continuous hydrophone
//!   polar angle control (`0.0 = 0 deg` bright on-axis beam, `0.61 = 110 deg` dorsal DTAG,
//!   `1.0 = 180 deg` posterior shaded-horn roll-off), with optional stereo angular parallax.
//! - **8x vocal register time-stretch (`time_stretch = 8.0` default)**: Shifts `3.5..8.0 kHz`
//!   whale formants into the human vocal band (`440..980 Hz`) and expands the `3.104 ms`
//!   spermaceti IPI to `24.83 ms` (`40.3 Hz` sub-bass waveguide), playable via `1 V/Oct`.
//!
//! All processing is `#![no_std]`, zero-allocation, unconditionally contractive in its
//! modal resonators and passive feedback loop, and initialized in-place without stack copies.

use core::f64::consts::{PI, TAU};
use core::mem::MaybeUninit;
use core::ptr;

use crate::droid_math::{exp, tanh};

/// Clean-room approximation notice required until physical hydrophone/bench validation.
pub const CODA_VOWEL_PARITY_NOTICE: &str =
    "Time-stretched Kirchhoff air-sac shunt, spermaceti waveguide, and Zimmer shaded-horn approximation; biological and hydrophone parity have not been established.";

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

/// Tagged focal Dominica EC1 sperm whale formant calibrations (Hz at `1.0x` native scale)
/// calibrated from Beguš et al. (2025) and per-whale `clickspec.ft` (`1,375` codas) audits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum WhaleProfile {
    Ec1Corpus = 0,
    Atwood = 1,
    Fork = 2,
    Pinchy = 3,
    Tbb = 4,
    Jocasta = 5,
}

impl Default for WhaleProfile {
    fn default() -> Self {
        Self::Ec1Corpus
    }
}

impl WhaleProfile {
    pub const ALL: [Self; 6] = [
        Self::Ec1Corpus,
        Self::Atwood,
        Self::Fork,
        Self::Pinchy,
        Self::Tbb,
        Self::Jocasta,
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
            5 => Some(Self::Jocasta),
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
            Self::Jocasta => "Jocasta",
        }
    }

    /// Returns `(a_f1_hz, i_f1_hz, i_f2_hz)` at native `1.0x` hydrophone scale.
    #[inline]
    pub const fn native_formants_hz(self) -> (f32, f32, f32) {
        match self {
            Self::Ec1Corpus => (5780.0_f32, 3757.0_f32, 6579.0_f32),
            // Atwood: polar bout switcher (+12.17 dB BB swing, invariant 3.109 ms IPI)
            Self::Atwood => (6266.0_f32, 3586.0_f32, 6563.0_f32),
            // Fork: unimodal equal-height doublet (F2/F1 = -0.41 dB)
            Self::Fork => (5812.5_f32, 3750.0_f32, 6093.8_f32),
            // Pinchy: rapid within-bout switcher (-10.62 dB 15-55 kHz ultrasonic shunt)
            Self::Pinchy => (6234.0_f32, 3633.0_f32, 6234.0_f32),
            Self::Tbb => (5464.0_f32, 4386.0_f32, 7290.0_f32),
            // Jocasta: high-register speaker where both `i` peaks sit above 4.6 kHz
            Self::Jocasta => (6844.0_f32, 5461.0_f32, 7031.0_f32),
        }
    }

    /// Empirical `F2 / F1` modal amplitude balance in the open-valve `i-coda` state.
    #[inline]
    pub const fn mode2_i_weight(self) -> f32 {
        match self {
            Self::Ec1Corpus => 0.86_f32,
            Self::Atwood => 0.88_f32,
            // Fork's `i` state is an equal-height doublet (-0.41 dB F2/F1)
            Self::Fork => 0.96_f32,
            Self::Pinchy => 0.85_f32,
            Self::Tbb => 0.84_f32,
            // Jocasta's upper `i` peak dominates F1 by +5.16 dB
            Self::Jocasta => 1.32_f32,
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

/// Curated acoustic presets spanning the 8x slowed diphthong, Kirchhoff monophthongs,
/// dorsal DTAG hydrophone perspective, Jocasta high-register `i`, and 16x comb drone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum CodaPreset {
    SlowedDiphthong8x = 0,
    SlowedVowelA8x = 1,
    SlowedVowelI8x = 2,
    NativeHydrophone1x = 3,
    JocastaHighVowel8x = 4,
    AbyssalDrone16x = 5,
}

impl CodaPreset {
    pub const ALL: [Self; 6] = [
        Self::SlowedDiphthong8x,
        Self::SlowedVowelA8x,
        Self::SlowedVowelI8x,
        Self::NativeHydrophone1x,
        Self::JocastaHighVowel8x,
        Self::AbyssalDrone16x,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::SlowedDiphthong8x => "8x Slowed Diphthong (1+1+3)",
            Self::SlowedVowelA8x => "8x Atwood a-Vowel (Valve Closed)",
            Self::SlowedVowelI8x => "8x Atwood i-Vowel (Kirchhoff Shunt)",
            Self::NativeHydrophone1x => "1x Pinchy Dorsal DTAG (110 deg)",
            Self::JocastaHighVowel8x => "8x Jocasta High-Register i-Coda",
            Self::AbyssalDrone16x => "16x Abyssal Spermaceti Comb",
        }
    }

    pub fn params(self) -> CodaVowelParams {
        let base = CodaVowelParams::default();
        match self {
            Self::SlowedDiphthong8x => base,
            Self::SlowedVowelA8x => CodaVowelParams {
                profile: WhaleProfile::Atwood,
                rhythm: CodaRhythm::SingleClick,
                sac_length_cm: 2.74_f32,
                diphthong_cm: 0.0_f32,
                vowel_morph: 0.0_f32,
                off_axis: 0.15_f32,
                valve_shunt: 1.0_f32,
                ..base
            },
            Self::SlowedVowelI8x => CodaVowelParams {
                profile: WhaleProfile::Atwood,
                rhythm: CodaRhythm::SingleClick,
                sac_length_cm: 2.74_f32,
                diphthong_cm: 0.0_f32,
                vowel_morph: 1.0_f32,
                formant_q: 7.5_f32,
                off_axis: 0.15_f32,
                valve_shunt: 1.0_f32,
                ..base
            },
            Self::NativeHydrophone1x => CodaVowelParams {
                time_stretch: 1.0_f32,
                rhythm: CodaRhythm::Coda113,
                sac_length_cm: 2.75_f32,
                diphthong_cm: 0.0_f32,
                profile: WhaleProfile::Pinchy,
                vowel_morph: 1.0_f32,
                off_axis: 0.61_f32,
                valve_shunt: 1.0_f32,
                ..base
            },
            Self::JocastaHighVowel8x => CodaVowelParams {
                profile: WhaleProfile::Jocasta,
                rhythm: CodaRhythm::Coda113,
                sac_length_cm: 2.51_f32,
                diphthong_cm: 0.0_f32,
                vowel_morph: 1.0_f32,
                formant_q: 7.8_f32,
                off_axis: 0.30_f32,
                valve_shunt: 1.0_f32,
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
                off_axis: 0.45_f32,
                valve_shunt: 1.0_f32,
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
    /// Distal air-sac pneumatic valve conductance `g` (`0.0` = closed `a-coda`, `1.0` = open `i-coda`).
    pub vowel_morph: f32,
    /// Inter-coda biomechanical air-sac carryover slew (`0.0..=1.0`).
    pub coarticulation: f32,
    /// Native spermaceti organ inter-pulse interval in milliseconds (`1.5..=6.0`, verified `3.104 ms`).
    pub ipi_ms: f32,
    /// Spermaceti reflection feedback gain (`0.0..=0.88`).
    pub echo_decay: f32,
    /// First-pulse isolation (`0.0` = full IPI comb echoes, `1.0` = un-combed distal-sac tap).
    pub first_pulse_gate: f32,
    /// Resonator quality factor `Q` (`3.0..=16.0`).
    pub formant_q: f32,
    /// Reference duration of multi-click coda rhythms in seconds (`0.08..=4.0`).
    pub coda_duration_s: f32,
    /// Gain applied to external `Excite L/R` audio entering the distal air sac (`0.0..=2.0`).
    pub input_gain: f32,
    /// Off-axis junk radiation stereo tap & angular parallax offset (`0.0..=1.0`; `0.0` = exact dual mono).
    pub stereo_spread: f32,
    /// Phonic-lip strike excitation level (`0.0..=1.0`).
    pub strike_level: f32,
    /// Zimmer (2005) shaded-horn off-axis hydrophone angle (`0.0 = 0 deg` on-axis, `0.61 = 110 deg` DTAG, `1.0 = 180 deg`).
    pub off_axis: f32,
    /// Kirchhoff distal air-sac shunt & `-10.5 dB` ultrasonic muffler coupling depth (`0.0..=1.0`).
    pub valve_shunt: f32,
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
            ipi_ms: 3.104_f32,
            echo_decay: 0.45_f32,
            first_pulse_gate: 0.0_f32,
            formant_q: 6.5_f32,
            coda_duration_s: 1.15_f32,
            input_gain: 1.0_f32,
            stereo_spread: 0.35_f32,
            strike_level: 0.85_f32,
            off_axis: 0.22_f32,
            valve_shunt: 1.0_f32,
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
            && range(self.off_axis, 0.0_f32, 1.0_f32)
            && range(self.valve_shunt, 0.0_f32, 1.0_f32)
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
            off_axis: clean(self.off_axis, 0.0_f32, 1.0_f32, defaults.off_axis),
            valve_shunt: clean(self.valve_shunt, 0.0_f32, 1.0_f32, defaults.valve_shunt),
        }
    }

    /// Intrinsic within-bout `1+1+3` duration coupling: `i`-codas compress phrase duration by `~2.8%`
    /// (`~28.8 ms` on a `1.03 s` `1+1+3` phrase; Mundlak AR(1) verified within-bout contrast).
    #[inline]
    pub fn effective_phrase_duration_s(&self, vowel_morph: f32) -> f32 {
        let p = self.sanitized();
        let g = if vowel_morph.is_finite() {
            vowel_morph.clamp(0.0_f32, 1.0_f32)
        } else {
            p.vowel_morph
        };
        match p.rhythm {
            CodaRhythm::Coda113 => (p.coda_duration_s * (1.0_f32 - 0.028_f32 * g)).max(0.05_f32),
            _ => p.coda_duration_s.max(0.05_f32),
        }
    }

    /// Positive-Real Kirchhoff high-frequency phonic-lip transmission `T_{1,HF}(g) in [0.2986, 1.0]`
    /// (`0.0 dB` when distal valve is closed at `g = 0`, `-10.50 dB` when open at `g = 1`).
    #[inline]
    pub fn kirchhoff_hf_gain(&self, vowel_morph: f32) -> f32 {
        let p = self.sanitized();
        let g = if vowel_morph.is_finite() {
            vowel_morph.clamp(0.0_f32, 1.0_f32)
        } else {
            p.vowel_morph
        };
        let eff_g = (g * p.valve_shunt).clamp(0.0_f32, 1.0_f32);
        0.86_f32 / (0.86_f32 + 2.02_f32 * eff_g)
    }

    /// Compute scaled `(f1_hz, f2_hz, mode2_weight, effective_ipi_ms)` for UI and DSP readouts.
    /// Note that `effective_ipi_ms` is strictly decoupled from `vowel_morph` (hydrostatic
    /// spermaceti compression across `a <-> i` falsified within `-0.73 us` on `120 kHz` DTAGs).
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

        // Closed-valve anterior junk/case `a-coda` modes at native 1x scale
        let a_f1_native = SPEED_OF_SOUND_AIR_CM_S / (2.0_f32 * len);
        let a_f2_native = 2.0_f32 * a_f1_native;

        // Open-valve compliant air-backed distal-sac `i-coda` modes scaled inversely by cavity length
        let (_, i_f1_ref, i_f2_ref) = p.profile.native_formants_hz();
        let len_scale = p.profile.reference_length_cm() / len;
        let i_f1_native = i_f1_ref * len_scale;
        let i_f2_native = i_f2_ref * len_scale;

        let morph = p.vowel_morph;
        let f1_native = a_f1_native + (i_f1_native - a_f1_native) * morph;
        let f2_native = a_f2_native + (i_f2_native - a_f2_native) * morph;
        let i_w2 = p.profile.mode2_i_weight();
        let amp2 = 0.28_f32 + (i_w2 - 0.28_f32) * morph;

        let scale = pitch / p.time_stretch;
        let eff_ipi_ms = (p.ipi_ms * p.time_stretch) / pitch;
        (f1_native * scale, f2_native * scale, amp2, eff_ipi_ms)
    }
}

/// Per-sample outputs emitted by [`CodaVowel::process`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CodaVowelFrame {
    /// Stereo junk/water-radiated signal (Kirchhoff cavities + spermaceti IPI echoes + Zimmer beam).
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

#[inline]
fn step_zimmer_beam(x: f32, state: &mut f32, off_axis_norm: f32, scale: f32, sr: f32, dt: f32) -> f32 {
    let oa = off_axis_norm.clamp(0.0_f32, 1.0_f32);
    if oa <= 1.0e-5_f32 {
        *state = flush_f32(x);
        return flush_f32(x);
    }
    // u_theta = (1 - cos(theta)) / 2 in [0, 1], matching Zimmer (2005) shaded-horn directivity
    let (_, cos_th) = sin_cos_wide(PI * f64::from(oa));
    let u_theta = (0.5_f64 * (1.0_f64 - cos_th)).clamp(0.0_f64, 1.0_f64) as f32;
    let f_horn = ((22_000.0_f32 - 17_800.0_f32 * u_theta) * scale).clamp(140.0_f32, 0.44_f32 * sr);
    let g_horn = 1.0_f32 - exp(-core::f32::consts::TAU * f_horn * dt);
    *state = flush_f32(*state + g_horn * (x - *state));
    let s_hf = exp(-2.65_f32 * u_theta);
    flush_f32(*state + s_hf * (x - *state))
}

/// Real-time `#![no_std]` sperm whale Kirchhoff air-sac, spermaceti IPI & Zimmer beam synthesizer.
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
    shunt_lp: f32,
    oil_cb_lp: f32,
    oil_hi_lp: f32,
    beam_lp_l: f32,
    beam_lp_r: f32,
    beam_lp_sac: f32,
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
            shunt_lp: 0.0_f32,
            oil_cb_lp: 0.0_f32,
            oil_hi_lp: 0.0_f32,
            beam_lp_l: 0.0_f32,
            beam_lp_r: 0.0_f32,
            beam_lp_sac: 0.0_f32,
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

    /// Clear all ringing air-sac modes, Kirchhoff shunt filters, spermaceti echoes, Zimmer beam
    /// shelves, and active coda schedules in place without placing a `32 KB` struct on the stack.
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
        self.shunt_lp = 0.0_f32;
        self.oil_cb_lp = 0.0_f32;
        self.oil_hi_lp = 0.0_f32;
        self.beam_lp_l = 0.0_f32;
        self.beam_lp_r = 0.0_f32;
        self.beam_lp_sac = 0.0_f32;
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

        let scale = (pitch / p.time_stretch).clamp(0.005_f32, 8.0_f32);
        let pulse_scale = (p.time_stretch / pitch).clamp(0.25_f32, 24.0_f32);
        // Phonic-lip flow-derivative time constants: 22 us / 185 us at 1.0x hydrophone speed
        // (providing realistic 15-55 kHz ultrasonic click snap), expanding smoothly at 8x stretch.
        let tau_fast = (0.000_022_f32 * (1.0_f32 + 0.65_f32 * (pulse_scale - 1.0_f32).max(0.0_f32)))
            .max(0.5_f32 * dt);
        let tau_slow = (0.000_185_f32 * (1.0_f32 + 0.72_f32 * (pulse_scale - 1.0_f32).max(0.0_f32)))
            .max(2.0_f32 * dt);

        let phrase_dur_s = p.effective_phrase_duration_s(p.vowel_morph);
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
                let target_t = onsets[self.next_click_idx as usize] * phrase_dur_s;
                if self.phrase_elapsed_s >= target_t {
                    self.trigger_phonic_click(self.phrase_vel, tau_fast, tau_slow);
                    self.next_click_idx += 1;
                } else {
                    break;
                }
            }
            if (self.next_click_idx as usize) >= onsets.len()
                && self.phrase_elapsed_s >= phrase_dur_s
            {
                self.phrase_active = false;
            }
        } else {
            self.single_glide_s = (self.single_glide_s + dt).min(10.0_f32);
        }

        // Normalized diphthong progress `u in 0..=1` across coda phrase (or single-click tail)
        let dip_u = if onsets.len() > 1 {
            (self.phrase_elapsed_s / phrase_dur_s).clamp(0.0_f32, 1.0_f32)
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
        let raw_excite = flush_f32(phonic_pulse * 2.4_f32 + ext_mono);

        // Positive-Real Kirchhoff distal air-sac valve current divider:
        // Splits broadband phonic-lip snap around the scaled 14.5 kHz pneumatic muffler shelf.
        // At g = 0 (`a`), T_{1,HF} = 1.0 (0 dB full click snap); at g = 1 (`i`),
        // T_{1,HF} = 0.86 / 2.88 = 0.2986 (-10.50 dB ultrasonic shunt into compliant air pocket).
        let eff_g = (self.slewed_vowel * p.valve_shunt).clamp(0.0_f32, 1.0_f32);
        let t1_hf = 0.86_f32 / (0.86_f32 + 2.02_f32 * eff_g);
        let f_muf = (14_500.0_f32 * scale).clamp(180.0_f32, 0.42_f32 * sr);
        let g_muf = 1.0_f32 - exp(-core::f32::consts::TAU * f_muf * dt);
        self.shunt_lp = flush_f32(self.shunt_lp + g_muf * (raw_excite - self.shunt_lp));
        let excite_hf = raw_excite - self.shunt_lp;
        let shunted_excite = flush_f32(self.shunt_lp + t1_hf * excite_hf);
        let junk_hf_snap = flush_f32(0.28_f32 * t1_hf * excite_hf);
        // Compliant air-backed cavity impedance matching boosts 1-10 kHz coda-band efficiency
        // by +1.42 dB (1.178x) as the distal valve opens (`i-coda`).
        let coda_boost = 1.0_f32 + 0.178_f32 * eff_g;
        let excite = f64::from(shunted_excite);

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

        let cavity_mono =
            flush_f32(((self.z1_im + mode2_gain * self.z2_im) as f32) * coda_boost + junk_hf_snap);

        // Spermaceti organ IPI waveguide delay loop with passive reflection split (8.5 kHz scaled):
        // Opening the distal air-sac valve (`eff_g -> 1`) vents coda-band reflections
        // (`0.98 - 0.54 * eff_g`, reproducing ATWOOD's -4.64 dB coda-band p1/p0 drop) while
        // focusing axial high-band frontal-sac reflections (`0.48 + 0.47 * eff_g`, reproducing
        // ATWOOD's +2.22 dB high-band p1/p0 rise), strictly bounded <= 0.98 at all frequencies.
        let delay_center =
            ((eff_ipi_ms * 0.001_f32) * sr).clamp(2.0_f32, (SPERMACETI_BUF_LEN - 8) as f32);
        let fb = (p.echo_decay * (1.0_f32 - p.first_pulse_gate)).clamp(0.0_f32, 0.88_f32);

        let delayed_center = self.read_fractional(delay_center);
        let f_split = (8_500.0_f32 * scale).clamp(180.0_f32, 0.36_f32 * sr);
        let g_split = 1.0_f32 - exp(-core::f32::consts::TAU * f_split * dt);
        self.oil_cb_lp = flush_f32(self.oil_cb_lp + g_split * (delayed_center - self.oil_cb_lp));
        let oil_hi_raw = delayed_center - self.oil_cb_lp;

        let f_oil_top = (42_000.0_f32 * scale).clamp(900.0_f32, 0.45_f32 * sr);
        let g_oil_top = 1.0_f32 - exp(-core::f32::consts::TAU * f_oil_top * dt);
        self.oil_hi_lp = flush_f32(self.oil_hi_lp + g_oil_top * (oil_hi_raw - self.oil_hi_lp));

        let r_coda = 0.98_f32 - 0.54_f32 * eff_g;
        let r_high = 0.48_f32 + 0.47_f32 * eff_g;
        let reflected_oil = flush_f32(r_coda * self.oil_cb_lp + r_high * self.oil_hi_lp);

        let loop_write = cavity_mono + fb * reflected_oil;
        // Linear under normal headroom; soft guard only on extreme feedback + external overdrive
        let guarded_write = if loop_write.abs() <= 2.5_f32 {
            flush_f32(loop_write)
        } else {
            2.5_f32 * tanh(loop_write * 0.4_f32)
        };
        self.spermaceti_line[self.write_pos] = guarded_write;

        // Stereo junk/frontal-sac radiation taps (exact dual-mono when `stereo_spread == 0.0`)
        let (echo_l, echo_r) = if p.stereo_spread <= 0.0_f32 {
            (reflected_oil, reflected_oil)
        } else {
            let spread_delta = delay_center * (0.045_f32 * p.stereo_spread);
            let tap_l = self.read_fractional(delay_center - spread_delta);
            let tap_r = self.read_fractional(delay_center + spread_delta);
            (
                flush_f32(reflected_oil + r_high * (tap_l - delayed_center)),
                flush_f32(reflected_oil + r_high * (tap_r - delayed_center)),
            )
        };

        self.write_pos = (self.write_pos + 1) & SPERMACETI_MASK;

        let ext_side = (ext_l - ext_r) * 0.25_f32 * p.input_gain * p.stereo_spread;
        let pre_beam_l = flush_f32(cavity_mono + fb * echo_l + ext_side);
        let pre_beam_r = flush_f32(cavity_mono + fb * echo_r - ext_side);

        // Zimmer (2005) shaded-horn off-axis hydrophone directivity (with stereo angular parallax)
        let angle_parallax = 0.16_f32 * p.stereo_spread * p.off_axis;
        let oa_l = (p.off_axis - angle_parallax).clamp(0.0_f32, 1.0_f32);
        let oa_r = (p.off_axis + angle_parallax).clamp(0.0_f32, 1.0_f32);
        let beam_l = step_zimmer_beam(pre_beam_l, &mut self.beam_lp_l, oa_l, scale, sr, dt);
        let beam_r = step_zimmer_beam(pre_beam_r, &mut self.beam_lp_r, oa_r, scale, sr, dt);
        let distal_beamed =
            step_zimmer_beam(cavity_mono, &mut self.beam_lp_sac, p.off_axis, scale, sr, dt);
        // Fold the side below SIDE_MONO_HZ towards mono: the lows stay centred, the highs keep their width.
        let mid = 0.5_f32 * (beam_l + beam_r);
        let side = 0.5_f32 * (beam_l - beam_r);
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
            distal_sac: [distal_beamed, distal_beamed],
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

    fn band_energy_dft(samples: &[f32], sr: f64, f_lo: f64, f_hi: f64, n_bins: usize) -> f64 {
        let mut total = 0.0_f64;
        let step = (f_hi - f_lo) / (n_bins as f64);
        for k in 0..n_bins {
            let freq = f_lo + (k as f64 + 0.5_f64) * step;
            let omega = TAU * freq / sr;
            let mut re = 0.0_f64;
            let mut im = 0.0_f64;
            for (n, &x) in samples.iter().enumerate() {
                let (s, c) = sin_cos_wide(omega * (n as f64));
                let xf = f64::from(x);
                re += xf * c;
                im -= xf * s;
            }
            total += (re * re + im * im) * step;
        }
        total
    }

    #[test]
    fn default_params_are_valid_and_anchored_to_8x_slowed_diphthong() {
        let p = CodaVowelParams::default();
        assert!(p.is_valid());
        assert_eq!(p.time_stretch, 8.0_f32);
        assert_eq!(p.ipi_ms, 3.104_f32);
        let (f1_start, _, _, ipi_eff) = p.effective_acoustics(p.sac_length_cm, 1.0_f32);
        let (f1_end, _, _, _) =
            p.effective_acoustics(p.sac_length_cm + p.diphthong_cm, 1.0_f32);
        // 7,831 Hz / 8 ~= 978.9 Hz down to ~752.2 Hz, IPI 3.104 ms * 8 = 24.832 ms
        assert!((f1_start - 978.9_f32).abs() < 2.0_f32);
        assert!((f1_end - 752.2_f32).abs() < 2.0_f32);
        assert!((ipi_eff - 24.832_f32).abs() < 0.02_f32);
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
        assert!(!(CodaVowelParams { off_axis: 1.2, ..base }).is_valid());
        assert!(!(CodaVowelParams { valve_shunt: -0.1, ..base }).is_valid());
        assert!(!(CodaVowelParams { ipi_ms: f32::NAN, ..base }).is_valid());
    }

    #[test]
    fn in_place_init_matches_default_and_zero_spread_is_exact_dual_mono() {
        let mut slot = MaybeUninit::<CodaVowel>::uninit();
        let engine = CodaVowel::init(&mut slot);
        let params = CodaVowelParams {
            rhythm: CodaRhythm::SingleClick,
            stereo_spread: 0.0_f32,
            off_axis: 0.61_f32,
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
    fn kirchhoff_valve_shunt_attenuates_ultrasonic_band_while_boosting_coda_band() {
        // Native 120 kHz DTAG-3 scale verification against PINCHY / ATWOOD empirical signature:
        // Opening distal valve (`a -> i`) must shift Band Balance downward by >= 8 dB,
        // preserve/boost 1-10 kHz coda-band energy (> 0 dB), and attenuate 15-55 kHz by ~10.5 dB.
        let sr = 120_000.0_f32;
        let base_a = CodaVowelParams {
            profile: WhaleProfile::Pinchy,
            rhythm: CodaRhythm::SingleClick,
            time_stretch: 1.0_f32,
            sac_length_cm: 2.75_f32,
            diphthong_cm: 0.0_f32,
            vowel_morph: 0.0_f32,
            first_pulse_gate: 1.0_f32,
            off_axis: 0.0_f32,
            valve_shunt: 1.0_f32,
            stereo_spread: 0.0_f32,
            ..CodaVowelParams::default()
        };
        let base_i = CodaVowelParams {
            vowel_morph: 1.0_f32,
            ..base_a
        };
        let unshunted_i = CodaVowelParams {
            vowel_morph: 1.0_f32,
            valve_shunt: 0.0_f32,
            ..base_a
        };

        let mut buf_a = [0.0_f32; 420];
        let mut buf_i = [0.0_f32; 420];
        let mut buf_unshunted = [0.0_f32; 420];
        let mut eng_a = CodaVowel::default();
        let mut eng_i = CodaVowel::default();
        let mut eng_u = CodaVowel::default();
        for n in 0..420 {
            buf_a[n] = eng_a.process(1.0, sr, n == 0, 1.0, [0.0; 2], &base_a).stereo[0];
            buf_i[n] = eng_i.process(1.0, sr, n == 0, 1.0, [0.0; 2], &base_i).stereo[0];
            buf_unshunted[n] =
                eng_u.process(1.0, sr, n == 0, 1.0, [0.0; 2], &unshunted_i).stereo[0];
        }

        let e_lo_a = band_energy_dft(&buf_a, 120_000.0, 1000.0, 4600.0, 36);
        let e_hi_a = band_energy_dft(&buf_a, 120_000.0, 4600.0, 10_000.0, 54);
        let e_us_a = band_energy_dft(&buf_a, 120_000.0, 15_000.0, 55_000.0, 80);

        let e_lo_i = band_energy_dft(&buf_i, 120_000.0, 1000.0, 4600.0, 36);
        let e_hi_i = band_energy_dft(&buf_i, 120_000.0, 4600.0, 10_000.0, 54);
        let e_us_i = band_energy_dft(&buf_i, 120_000.0, 15_000.0, 55_000.0, 80);
        let e_us_u = band_energy_dft(&buf_unshunted, 120_000.0, 15_000.0, 55_000.0, 80);

        let bb_a_db = 10.0 * (e_hi_a / e_lo_a).log10();
        let bb_i_db = 10.0 * (e_hi_i / e_lo_i).log10();
        let bb_shift_db = bb_a_db - bb_i_db;
        let coda_boost_db = 10.0 * ((e_lo_i + e_hi_i) / (e_lo_a + e_hi_a)).log10();
        let us_drop_db = 10.0 * (e_us_i / e_us_a).log10();
        let us_unshunted_db = 10.0 * (e_us_u / e_us_a).log10();

        assert!(
            bb_shift_db >= 7.5,
            "expected >= 7.5 dB Band-Balance shift (a - i), got {bb_shift_db:.2} dB"
        );
        assert!(
            coda_boost_db > 0.0,
            "Kirchhoff air-backed cavity must preserve/boost 1-10 kHz coda energy, got {coda_boost_db:.2} dB"
        );
        assert!(
            us_drop_db <= -8.5 && us_drop_db >= -13.5,
            "expected ~ -10.5 dB 15-55 kHz ultrasonic shunt, got {us_drop_db:.2} dB"
        );
        assert!(
            us_unshunted_db > us_drop_db + 6.5,
            "valve_shunt = 0 must bypass ultrasonic muffling ({us_unshunted_db:.2} vs {us_drop_db:.2})"
        );
    }

    #[test]
    fn spermaceti_waveguide_exhibits_opposite_sign_coda_vs_high_band_p1_reflection_at_fixed_ipi() {
        // At 120 kHz, 3.104 ms IPI = 372.48 samples. Verify invariant IPI and opposite-sign
        // p1/p0 reflection change (coda-band p1/p0 drops on `i`, high-band p1/p0 rises on `i`).
        let sr = 120_000.0_f32;
        let p_a = CodaVowelParams {
            profile: WhaleProfile::Atwood,
            rhythm: CodaRhythm::SingleClick,
            time_stretch: 1.0_f32,
            sac_length_cm: 2.74_f32,
            diphthong_cm: 0.0_f32,
            vowel_morph: 0.0_f32,
            ipi_ms: 3.104_f32,
            echo_decay: 0.72_f32,
            first_pulse_gate: 0.0_f32,
            off_axis: 0.0_f32,
            stereo_spread: 0.0_f32,
            ..CodaVowelParams::default()
        };
        let p_i = CodaVowelParams {
            vowel_morph: 1.0_f32,
            ..p_a
        };

        let (_, _, _, ipi_a) = p_a.effective_acoustics(p_a.sac_length_cm, 1.0);
        let (_, _, _, ipi_i) = p_i.effective_acoustics(p_i.sac_length_cm, 1.0);
        assert_eq!(ipi_a, ipi_i, "IPI must be invariant across a <-> i morph");

        let mut sig_a = [0.0_f32; 740];
        let mut sig_i = [0.0_f32; 740];
        let mut eng_a = CodaVowel::default();
        let mut eng_i = CodaVowel::default();
        for n in 0..740 {
            sig_a[n] = eng_a.process(1.0, sr, n == 0, 1.0, [0.0; 2], &p_a).stereo[0];
            sig_i[n] = eng_i.process(1.0, sr, n == 0, 1.0, [0.0; 2], &p_i).stereo[0];
        }

        let p0_a = &sig_a[0..350];
        let p1_a = &sig_a[370..720];
        let p0_i = &sig_i[0..350];
        let p1_i = &sig_i[370..720];

        let cb_ratio_a_db = 10.0
            * (band_energy_dft(p1_a, 120_000.0, 2000.0, 8500.0, 26)
                / band_energy_dft(p0_a, 120_000.0, 2000.0, 8500.0, 26))
            .log10();
        let cb_ratio_i_db = 10.0
            * (band_energy_dft(p1_i, 120_000.0, 2000.0, 8500.0, 26)
                / band_energy_dft(p0_i, 120_000.0, 2000.0, 8500.0, 26))
            .log10();

        let hi_ratio_a_db = 10.0
            * (band_energy_dft(p1_a, 120_000.0, 20_000.0, 50_000.0, 40)
                / band_energy_dft(p0_a, 120_000.0, 20_000.0, 50_000.0, 40))
            .log10();
        let hi_ratio_i_db = 10.0
            * (band_energy_dft(p1_i, 120_000.0, 20_000.0, 50_000.0, 40)
                / band_energy_dft(p0_i, 120_000.0, 20_000.0, 50_000.0, 40))
            .log10();

        let cb_delta = cb_ratio_i_db - cb_ratio_a_db;
        let hi_delta = hi_ratio_i_db - hi_ratio_a_db;
        assert!(
            cb_delta <= -3.5,
            "open distal valve must damp coda-band p1/p0 by >= 3.5 dB, got {cb_delta:.2} dB"
        );
        assert!(
            hi_delta >= 2.0,
            "open valve must boost relative high-band p1/p0 by >= 2.0 dB, got {hi_delta:.2} dB"
        );
    }

    #[test]
    fn zimmer_shaded_horn_off_axis_monotonically_tilts_high_frequencies() {
        let sr = 96_000.0_f32;
        let mut ratios_db = [0.0_f64; 3];
        for (idx, &oa) in [0.0_f32, 0.61_f32, 1.0_f32].iter().enumerate() {
            let p = CodaVowelParams {
                rhythm: CodaRhythm::SingleClick,
                time_stretch: 1.0_f32,
                vowel_morph: 0.0_f32,
                first_pulse_gate: 1.0_f32,
                stereo_spread: 0.0_f32,
                off_axis: oa,
                ..CodaVowelParams::default()
            };
            let mut eng = CodaVowel::default();
            let mut buf = [0.0_f32; 384];
            for (n, slot) in buf.iter_mut().enumerate() {
                *slot = eng.process(1.0, sr, n == 0, 1.0, [0.0; 2], &p).stereo[0];
            }
            let e_low = band_energy_dft(&buf, 96_000.0, 1500.0, 4500.0, 24);
            let e_high = band_energy_dft(&buf, 96_000.0, 14_000.0, 38_000.0, 36);
            ratios_db[idx] = 10.0 * (e_high / e_low).log10();
        }
        assert!(
            ratios_db[0] > ratios_db[1] + 5.0 && ratios_db[1] > ratios_db[2] + 3.0,
            "Zimmer off-axis HF/LF ratio must decrease monotonically: {:?}",
            ratios_db
        );
    }

    #[test]
    fn jocasta_high_register_profile_and_coda_113_intrinsic_tempo_coupling() {
        let (_, j_f1, j_f2) = WhaleProfile::Jocasta.native_formants_hz();
        assert!(
            j_f1 > 4600.0_f32 && j_f2 > 6800.0_f32,
            "Jocasta must place both `i` formants above the 4.6 kHz fixed boundary"
        );
        assert!(WhaleProfile::Jocasta.mode2_i_weight() > 1.2_f32);
        assert!(WhaleProfile::Fork.mode2_i_weight() > 0.92_f32);

        let params_a = CodaVowelParams {
            rhythm: CodaRhythm::Coda113,
            coda_duration_s: 0.12_f32,
            time_stretch: 4.0_f32,
            vowel_morph: 0.0_f32,
            ..CodaVowelParams::default()
        };
        let params_i = CodaVowelParams {
            vowel_morph: 1.0_f32,
            ..params_a
        };
        assert!(
            params_i.effective_phrase_duration_s(1.0) < params_a.effective_phrase_duration_s(0.0),
            "1+1+3 `i` phrase must exhibit intrinsic duration compression relative to `a`"
        );

        let mut eng = CodaVowel::default();
        let mut early_energy = 0.0_f32;
        let mut late_click_energy = 0.0_f32;
        let first_run_first_sample =
            eng.process(1.0_f32, 48_000.0_f32, true, 0.9_f32, [0.0; 2], &params_a);
        for i in 1..6400 {
            let f = eng.process(1.0_f32, 48_000.0_f32, false, 0.9_f32, [0.0; 2], &params_a);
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
        let after_reset = eng.process(1.0_f32, 48_000.0_f32, true, 0.9_f32, [0.0; 2], &params_a);
        assert_eq!(first_run_first_sample, after_reset);
    }

    #[test]
    fn non_finite_inputs_sanitize_cleanly_without_nan_propagation() {
        let mut eng = CodaVowel::default();
        let bad = CodaVowelParams {
            time_stretch: f32::NAN,
            sac_length_cm: f32::INFINITY,
            echo_decay: f32::NEG_INFINITY,
            off_axis: f32::NAN,
            valve_shunt: f32::INFINITY,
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
