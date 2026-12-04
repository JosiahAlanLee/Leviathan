// SPDX-License-Identifier: BSD-3-Clause
//! Clean-room `#![no_std]` Beater-Algebra Transient Percussion engine.
//!
//! Synthesizes sample-accurate phase-reset transient clicks with approximately
//! `0.45–18 ms` exponential decay time constants (not finite impulse windows)
//! via six selectable phase algebras—Chowning feedback PM, split-window phase warp,
//! trigonometric wavefolding, Harriot `ByteBus` XOR phase-bit injection, hard-sync ring
//! modulation, and dual-spike fracture rebound—decoupled from a coupled-form resonant
//! body/plate stage. Hardware parity has not been established.

use core::f32::consts::PI;

use leviathan_core::SOUND_PARAMS;

use crate::bessel_membrane::sin_cos_turns;
use crate::fast_tanh;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BeaterAlgebra {
    #[default]
    SplitWindowWarp,
    PureChowning,
    FoldedImpulse,
    XorPhaseByte,
    CrossRingSync,
    DualSpikeFracture,
}

impl BeaterAlgebra {
    pub const ALL: [Self; 6] = [
        Self::SplitWindowWarp,
        Self::PureChowning,
        Self::FoldedImpulse,
        Self::XorPhaseByte,
        Self::CrossRingSync,
        Self::DualSpikeFracture,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::SplitWindowWarp => "Split-Window Warp",
            Self::PureChowning => "Chowning PM Click",
            Self::FoldedImpulse => "Folded Mallet",
            Self::XorPhaseByte => "ByteBus XOR Phase",
            Self::CrossRingSync => "Hard-Sync Clang",
            Self::DualSpikeFracture => "Dual-Spike Fracture",
        }
    }

    pub const fn from_index(idx: usize) -> Self {
        Self::ALL[idx % Self::ALL.len()]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BeaterPreset {
    #[default]
    SubPunchClick,
    XorGlitchTick,
    GlassMallet,
    IndustrialAnvil,
    FractureRimClap,
    RawExciterSpike,
}

impl BeaterPreset {
    pub const ALL: [Self; 6] = [
        Self::SubPunchClick,
        Self::XorGlitchTick,
        Self::GlassMallet,
        Self::IndustrialAnvil,
        Self::FractureRimClap,
        Self::RawExciterSpike,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::SubPunchClick => "Sub Punch + Warp Click",
            Self::XorGlitchTick => "ByteBus XOR Glitch Tick",
            Self::GlassMallet => "Folded Glass Mallet",
            Self::IndustrialAnvil => "Hard-Sync Industrial Anvil",
            Self::FractureRimClap => "Dual-Spike Fracture Rim",
            Self::RawExciterSpike => "Raw Exciter Mallet Spike",
        }
    }

    pub const fn params(self) -> BeaterParams {
        match self {
            Self::SubPunchClick => BeaterParams {
                algebra: BeaterAlgebra::SplitWindowWarp,
                body_decay: 0.48,
                click_window: 0.22,
                alg_index: 0.68,
                mod_ratio: 0.38,
                pitch_sweep: 0.74,
                click_mix: 0.52,
                body_character: 0.22,
                feedback: 0.34,
                byte_mask: 0xA5,
            },
            Self::XorGlitchTick => BeaterParams {
                algebra: BeaterAlgebra::XorPhaseByte,
                body_decay: 0.16,
                click_window: 0.35,
                alg_index: 0.78,
                mod_ratio: 0.66,
                pitch_sweep: 0.42,
                click_mix: 0.82,
                body_character: 0.48,
                feedback: 0.45,
                byte_mask: 0x5A,
            },
            Self::GlassMallet => BeaterParams {
                algebra: BeaterAlgebra::FoldedImpulse,
                body_decay: 0.56,
                click_window: 0.18,
                alg_index: 0.64,
                mod_ratio: 0.72,
                pitch_sweep: 0.20,
                click_mix: 0.46,
                body_character: 0.68,
                feedback: 0.25,
                byte_mask: 0x3C,
            },
            Self::IndustrialAnvil => BeaterParams {
                algebra: BeaterAlgebra::CrossRingSync,
                body_decay: 0.62,
                click_window: 0.44,
                alg_index: 0.84,
                mod_ratio: 0.83,
                pitch_sweep: 0.32,
                click_mix: 0.64,
                body_character: 0.88,
                feedback: 0.62,
                byte_mask: 0xC3,
            },
            Self::FractureRimClap => BeaterParams {
                algebra: BeaterAlgebra::DualSpikeFracture,
                body_decay: 0.30,
                click_window: 0.58,
                alg_index: 0.72,
                mod_ratio: 0.54,
                pitch_sweep: 0.46,
                click_mix: 0.76,
                body_character: 0.56,
                feedback: 0.38,
                byte_mask: 0x96,
            },
            Self::RawExciterSpike => BeaterParams {
                algebra: BeaterAlgebra::SplitWindowWarp,
                body_decay: 0.06,
                click_window: 0.14,
                alg_index: 0.88,
                mod_ratio: 0.60,
                pitch_sweep: 0.82,
                click_mix: 1.00,
                body_character: 0.10,
                feedback: 0.42,
                byte_mask: 0xFF,
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BeaterParams {
    pub algebra: BeaterAlgebra,
    pub body_decay: f32,
    pub click_window: f32,
    pub alg_index: f32,
    pub mod_ratio: f32,
    pub pitch_sweep: f32,
    pub click_mix: f32,
    pub body_character: f32,
    pub feedback: f32,
    pub byte_mask: u8,
}

impl Default for BeaterParams {
    fn default() -> Self {
        BeaterPreset::SubPunchClick.params()
    }
}

impl BeaterParams {
    #[inline]
    pub fn sanitized(self) -> Self {
        let clean = |v: f32, def: f32| {
            if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                def
            }
        };
        let d = Self::default();
        Self {
            algebra: self.algebra,
            body_decay: clean(self.body_decay, d.body_decay),
            click_window: clean(self.click_window, d.click_window),
            alg_index: clean(self.alg_index, d.alg_index),
            mod_ratio: clean(self.mod_ratio, d.mod_ratio),
            pitch_sweep: clean(self.pitch_sweep, d.pitch_sweep),
            click_mix: clean(self.click_mix, d.click_mix),
            body_character: clean(self.body_character, d.body_character),
            feedback: clean(self.feedback, d.feedback),
            byte_mask: self.byte_mask,
        }
    }

    pub fn is_valid(&self) -> bool {
        *self == self.sanitized()
    }

    /// Exponential transient time constant; the serialized click_window knob is normalized.
    #[inline]
    pub fn click_decay_seconds(&self) -> f32 {
        0.000_45_f32 + 0.017_5_f32 * self.click_window * self.click_window
    }

    #[inline]
    pub fn with_tracker_macros(mut self, macros: &[f32; SOUND_PARAMS]) -> Self {
        self.body_decay = macros[0].clamp(0.0, 1.0);
        let alg_slot = ((macros[1].clamp(0.0, 0.999_9) * 6.0) as usize).min(5);
        self.algebra = BeaterAlgebra::ALL[alg_slot];
        self.mod_ratio = macros[2].clamp(0.0, 1.0);
        self.click_mix = macros[3].clamp(0.0, 1.0);
        self.body_character = macros[4].clamp(0.0, 1.0);
        self.alg_index = macros[5].clamp(0.0, 1.0);
        self.feedback = macros[6].clamp(0.0, 1.0);
        self.pitch_sweep = macros[7].clamp(0.0, 1.0);
        self
    }
}

#[inline]
fn flush_subnormal(x: f32) -> f32 {
    if x.abs() < 1.0e-20_f32 {
        0.0_f32
    } else {
        x
    }
}

#[inline]
fn wrap_unit(x: f32) -> f32 {
    let t = x - (x as i32 as f32);
    if t < 0.0_f32 {
        t + 1.0_f32
    } else {
        t
    }
}

#[inline]
fn map_mod_ratio(norm: f32) -> f32 {
    let x = norm.clamp(0.0_f32, 1.0_f32);
    0.5_f32 + x * (2.5_f32 + 6.42_f32 * x * x)
}

#[inline]
fn split_window_warp(phase: f32, skew: f32) -> f32 {
    let p = wrap_unit(phase);
    let pivot = (0.5_f32 - 0.43_f32 * skew.clamp(0.0_f32, 1.0_f32)).max(0.05_f32);
    if p < pivot {
        0.5_f32 * (p / pivot)
    } else {
        0.5_f32 + 0.5_f32 * ((p - pivot) / (1.0_f32 - pivot).max(0.05_f32))
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct BeaterVoice {
    car_phi: f32,
    mod_phi: f32,
    sub_phi: f32,
    fb_prev1: f32,
    fb_prev2: f32,
    click_env: f32,
    pitch_env: f32,
    body_u1: f32,
    body_v1: f32,
    body_u2: f32,
    body_v2: f32,
    ap_state: f32,
    age_samples: u32,
    rebound_delay: u32,
    rebound_pending: bool,
    rebound_fired: bool,
    vel_gain: f32,
}

const _: () = assert!(core::mem::size_of::<BeaterVoice>() <= 96);

impl BeaterVoice {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    #[inline]
    pub fn step_pair(
        &mut self,
        hz: f32,
        sample_rate: f32,
        trigger: Option<f32>,
        bus_word: Option<u8>,
        params: &BeaterParams,
    ) -> (f32, f32) {
        let sr = sample_rate.max(8_000.0_f32);
        let inv_sr = 1.0_f32 / sr;
        let p = params.sanitized();

        if let Some(vel) = trigger {
            let v = vel.clamp(0.0_f32, 1.5_f32);
            self.car_phi = 0.0_f32;
            self.mod_phi = 0.25_f32;
            self.sub_phi = 0.0_f32;
            self.fb_prev1 = 0.0_f32;
            self.fb_prev2 = 0.0_f32;
            self.click_env = 1.0_f32;
            self.pitch_env = 1.0_f32;
            self.age_samples = 0;
            let reb_sec = 0.001_5_f32 + 0.012_0_f32 * p.click_window;
            self.rebound_delay = ((sr * reb_sec) as u32).max(8);
            self.rebound_pending = p.algebra == BeaterAlgebra::DualSpikeFracture && v > 0.0_f32;
            self.rebound_fired = false;
            self.vel_gain = v;
        }

        // Selecting an algebra does not create a new strike, and leaving
        // Fracture cancels its pending contact rather than postponing it.
        if p.algebra != BeaterAlgebra::DualSpikeFracture {
            self.rebound_pending = false;
        }
        if self.rebound_pending && self.age_samples >= self.rebound_delay {
            self.rebound_pending = false;
            self.rebound_fired = true;
            self.click_env = 0.72_f32;
            self.pitch_env = (self.pitch_env + 0.55_f32).min(1.0_f32);
            self.mod_phi = 0.5_f32;
        }

        let body_energy = self.body_u1 * self.body_u1
            + self.body_v1 * self.body_v1
            + self.body_u2 * self.body_u2
            + self.body_v2 * self.body_v2;
        if self.click_env < 1.0e-7_f32 && body_energy < 1.0e-18_f32 && !self.rebound_pending {
            return (0.0_f32, 0.0_f32);
        }

        self.age_samples = self.age_samples.saturating_add(1);

        let click_tau = p.click_decay_seconds();
        let pitch_tau = 0.001_8_f32 + 0.032_0_f32 * (0.25_f32 + 0.75_f32 * p.click_window);
        let click_pole = 1.0_f32 / (1.0_f32 + inv_sr / click_tau);
        let pitch_pole = 1.0_f32 / (1.0_f32 + inv_sr / pitch_tau);
        self.click_env = flush_subnormal(self.click_env * click_pole);
        self.pitch_env = flush_subnormal(self.pitch_env * pitch_pole);

        let base_hz = hz.clamp(24.0_f32, 3_200.0_f32);
        let swept_hz = (base_hz
            * (1.0_f32 + 10.0_f32 * p.pitch_sweep * self.pitch_env * self.pitch_env))
            .min(0.44_f32 * sr);
        let mod_hz = (swept_hz * map_mod_ratio(p.mod_ratio)).min(0.46_f32 * sr);

        let car_inc = swept_hz * inv_sr;
        let mod_inc = mod_hz * inv_sr;
        let prev_car = self.car_phi;
        self.car_phi = wrap_unit(self.car_phi + car_inc);
        self.mod_phi = wrap_unit(self.mod_phi + mod_inc);
        self.sub_phi = wrap_unit(self.sub_phi + 0.5_f32 * car_inc);

        let fb_sig = 0.5_f32 * (self.fb_prev1 + self.fb_prev2) * (p.feedback * 0.68_f32);
        let (mod_sin, _) = sin_cos_turns(self.mod_phi + fb_sig);
        let idx_depth = (0.15_f32 + 2.85_f32 * p.alg_index * p.alg_index)
            * (0.25_f32 + 0.75_f32 * self.click_env);

        let raw_click = match p.algebra {
            BeaterAlgebra::PureChowning => {
                let (s, _) = sin_cos_turns(self.car_phi + idx_depth * mod_sin);
                s
            }
            BeaterAlgebra::SplitWindowWarp => {
                let warped = split_window_warp(
                    self.car_phi + 0.45_f32 * idx_depth * mod_sin,
                    p.alg_index * self.click_env,
                );
                let (win, _) = sin_cos_turns(0.5_f32 * self.car_phi);
                let (s, _) = sin_cos_turns(warped);
                s * (0.35_f32 + 0.65_f32 * win)
            }
            BeaterAlgebra::FoldedImpulse => {
                let (base_s, _) = sin_cos_turns(self.car_phi + 0.35_f32 * mod_sin);
                let fold_gain = 1.0_f32 + 4.5_f32 * p.alg_index * self.click_env;
                let (folded, _) = sin_cos_turns(0.25_f32 * fold_gain * base_s);
                folded
            }
            BeaterAlgebra::XorPhaseByte => {
                let phase_byte = ((wrap_unit(self.car_phi + 0.30_f32 * mod_sin) * 256.0_f32) as u8)
                    ^ bus_word.unwrap_or(0).wrapping_mul(3)
                    ^ p.byte_mask;
                let xor_wave = (f32::from(phase_byte) * (1.0_f32 / 127.5_f32)) - 1.0_f32;
                let (clean_s, _) = sin_cos_turns(self.car_phi + 0.55_f32 * mod_sin);
                let blend =
                    (p.alg_index * (0.35_f32 + 0.65_f32 * self.click_env)).clamp(0.0_f32, 1.0_f32);
                clean_s * (1.0_f32 - blend) + xor_wave * blend
            }
            BeaterAlgebra::CrossRingSync => {
                if self.car_phi < prev_car {
                    self.mod_phi = 0.0_f32;
                }
                let (sync_m, _) = sin_cos_turns(self.mod_phi * (1.0_f32 + 2.2_f32 * p.alg_index));
                let (sub_s, _) = sin_cos_turns(self.sub_phi);
                let ring = sync_m * sub_s;
                sync_m * (1.0_f32 - 0.65_f32 * p.alg_index) + ring * (0.85_f32 * p.alg_index)
            }
            BeaterAlgebra::DualSpikeFracture => {
                let sign = if self.rebound_fired {
                    -0.85_f32
                } else {
                    1.0_f32
                };
                let warped =
                    split_window_warp(self.car_phi + 0.65_f32 * idx_depth * mod_sin, p.alg_index);
                let (s, _) = sin_cos_turns(warped);
                s * sign
            }
        };

        self.fb_prev2 = self.fb_prev1;
        self.fb_prev1 = flush_subnormal(mod_sin);

        let transient_spike = flush_subnormal(raw_click * self.click_env * self.vel_gain);

        let body_hz_1 =
            (base_hz * (1.0_f32 + 1.4_f32 * p.pitch_sweep * self.pitch_env)).min(0.42_f32 * sr);
        let body_ratio_2 = 1.498_f32 + 0.916_f32 * p.body_character;
        let body_hz_2 = (body_hz_1 * body_ratio_2).min(0.45_f32 * sr);

        let body_tau_1 = 0.018_f32 + 0.95_f32 * p.body_decay * p.body_decay;
        let body_tau_2 = body_tau_1 * (0.42_f32 + 0.38_f32 * p.body_character);
        let d1 = 1.0_f32 / (1.0_f32 + inv_sr / body_tau_1);
        let d2 = 1.0_f32 / (1.0_f32 + inv_sr / body_tau_2);

        let (s1, c1) = sin_cos_turns(body_hz_1 * inv_sr);
        let (s2, c2) = sin_cos_turns(body_hz_2 * inv_sr);

        // Integrate the same force per second at every rate, preserving the
        // authored 48 kHz excitation gain. The isolated click is unchanged.
        let exc_body = transient_spike * 0.14_f32 * (48_000.0_f32 * inv_sr);
        let u1 = flush_subnormal(d1 * (c1 * self.body_u1 - s1 * self.body_v1) + exc_body);
        let v1 = flush_subnormal(d1 * (s1 * self.body_u1 + c1 * self.body_v1));
        self.body_u1 = u1;
        self.body_v1 = v1;

        let u2 = flush_subnormal(
            d2 * (c2 * self.body_u2 - s2 * self.body_v2)
                + exc_body * (0.25_f32 + 0.65_f32 * p.body_character),
        );
        let v2 = flush_subnormal(d2 * (s2 * self.body_u2 + c2 * self.body_v2));
        self.body_u2 = u2;
        self.body_v2 = v2;

        let body_raw = 0.74_f32 * u1 + (0.22_f32 + 0.45_f32 * p.body_character) * u2;
        let ap_g = 0.15_f32 + 0.55_f32 * p.body_character;
        let ap_out = -ap_g * body_raw + self.ap_state;
        self.ap_state = flush_subnormal(body_raw + ap_g * ap_out);
        let body_sig = body_raw * (1.0_f32 - 0.5_f32 * p.body_character)
            + ap_out * (0.5_f32 * p.body_character);

        let full = fast_tanh(
            (body_sig * (1.25_f32 - 0.75_f32 * p.click_mix)
                + transient_spike * (0.35_f32 + 1.15_f32 * p.click_mix))
                * (1.15_f32 + 0.45_f32 * (PI * 0.15_f32)),
        );
        let click_out = fast_tanh(transient_spike * 1.45_f32);
        (full, click_out)
    }

    #[inline]
    pub fn step(
        &mut self,
        hz: f32,
        sample_rate: f32,
        trigger: Option<f32>,
        bus_word: Option<u8>,
        params: &BeaterParams,
    ) -> f32 {
        self.step_pair(hz, sample_rate, trigger, bus_word, params).0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitized_clamps_out_of_range_and_non_finite_values() {
        let p = BeaterParams {
            algebra: BeaterAlgebra::XorPhaseByte,
            body_decay: f32::NAN,
            click_window: f32::INFINITY,
            alg_index: -1.0,
            mod_ratio: 2.5,
            pitch_sweep: f32::NEG_INFINITY,
            click_mix: 0.5,
            body_character: f32::NAN,
            feedback: 10.0,
            byte_mask: 0x42,
        };
        assert!(!p.is_valid());
        let s = p.sanitized();
        assert!(s.body_decay.is_finite() && (0.0..=1.0).contains(&s.body_decay));
        assert!(s.click_window.is_finite() && (0.0..=1.0).contains(&s.click_window));
        assert_eq!(s.alg_index, 0.0);
        assert_eq!(s.mod_ratio, 1.0);
        assert!(s.pitch_sweep.is_finite() && (0.0..=1.0).contains(&s.pitch_sweep));
        assert_eq!(s.click_mix, 0.5);
        assert!(s.body_character.is_finite() && (0.0..=1.0).contains(&s.body_character));
        assert_eq!(s.feedback, 1.0);
        assert_eq!(s.byte_mask, 0x42);
        assert_eq!(s.algebra, BeaterAlgebra::XorPhaseByte);
    }

    #[test]
    fn sanitized_is_idempotent_and_default_is_valid() {
        let d = BeaterParams::default();
        assert!(d.is_valid());
        for preset in BeaterPreset::ALL {
            let p = preset.params();
            assert!(p.is_valid(), "preset {preset:?} should be valid");
            assert_eq!(p.sanitized(), p.sanitized().sanitized());
        }
        // Non-finite values fall back to defaults on first pass.
        let messy = BeaterParams {
            body_decay: f32::NAN,
            ..BeaterParams::default()
        };
        let once = messy.sanitized();
        assert_eq!(once, once.sanitized());
    }

    #[test]
    fn click_decay_seconds_is_positive_and_monotonic() {
        let mut p = BeaterParams::default();
        p.click_window = 0.0;
        let lo = p.click_decay_seconds();
        p.click_window = 1.0;
        let hi = p.click_decay_seconds();
        assert!(lo > 0.0 && hi > lo);
        p.click_window = 0.5;
        assert!(p.click_decay_seconds() > lo);
    }

    #[test]
    fn from_index_wraps_around() {
        assert_eq!(BeaterAlgebra::from_index(0), BeaterAlgebra::ALL[0]);
        assert_eq!(
            BeaterAlgebra::from_index(BeaterAlgebra::ALL.len() + 2),
            BeaterAlgebra::ALL[2 % BeaterAlgebra::ALL.len()]
        );
    }

    #[test]
    fn step_is_deterministic_for_identical_sequences() {
        let p = BeaterPreset::GlassMallet.params();
        let mut a = BeaterVoice::default();
        let mut b = BeaterVoice::default();
        for n in 0..256 {
            let trig = (n % 37 == 0).then_some(0.75);
            let out_a = a.step(130.0, 48_000.0, trig, Some(0xA5), &p);
            let out_b = b.step(130.0, 48_000.0, trig, Some(0xA5), &p);
            assert_eq!(out_a.to_bits(), out_b.to_bits());
        }
    }

    #[test]
    fn step_stays_finite_across_presets_and_sample_rates() {
        for preset in BeaterPreset::ALL {
            let p = preset.params();
            for sr in [8_000.0, 44_100.0, 96_000.0] {
                let mut voice = BeaterVoice::default();
                for n in 0..128 {
                    let trig = (n == 0).then_some(1.0);
                    let out = voice.step(95.0, sr, trig, Some(0x3C), &p);
                    assert!(out.is_finite(), "{preset:?} sr={sr} n={n} produced {out}");
                }
            }
        }
    }

    #[test]
    fn step_with_zero_sample_rate_and_zero_pitch_is_finite() {
        let p = BeaterPreset::SubPunchClick.params();
        let mut voice = BeaterVoice::default();
        for n in 0..64 {
            let out = voice.step(0.0, 0.0, (n == 0).then_some(1.0), None, &p);
            assert!(out.is_finite());
        }
    }

    #[test]
    fn reset_restores_fresh_voice_behaviour() {
        let p = BeaterPreset::RawExciterSpike.params();
        let mut warmed = BeaterVoice::default();
        for _ in 0..200 {
            warmed.step(140.0, 48_000.0, Some(1.0), Some(0x11), &p);
        }
        warmed.reset();
        let mut fresh = BeaterVoice::default();
        let out_warmed = warmed.step_pair(140.0, 48_000.0, Some(1.0), Some(0x11), &p);
        let out_fresh = fresh.step_pair(140.0, 48_000.0, Some(1.0), Some(0x11), &p);
        assert_eq!(out_warmed.0.to_bits(), out_fresh.0.to_bits());
        assert_eq!(out_warmed.1.to_bits(), out_fresh.1.to_bits());
    }

    #[test]
    fn with_tracker_macros_clamps_and_selects_algebra() {
        let mut macros = [0.0_f32; SOUND_PARAMS];
        macros[0] = 2.0; // clamped to 1.0
        macros[1] = f32::NAN; // NaN propagates; (NaN * 6.0) as usize == 0 -> algebra slot 0
        macros[5] = -5.0; // clamped to 0.0
        macros[7] = 1.5; // clamped to 1.0
        let p = BeaterParams::default().with_tracker_macros(&macros);
        assert!((p.body_decay - 1.0).abs() < f32::EPSILON);
        assert_eq!(p.algebra, BeaterAlgebra::ALL[0]);
        assert_eq!(p.alg_index, 0.0);
        assert!((p.pitch_sweep - 1.0).abs() < f32::EPSILON);
    }
    #[test]
    fn quiet_body_level_is_stable_across_sample_rates() {
        let p = BeaterParams {
            algebra: BeaterAlgebra::PureChowning,
            body_decay: 0.30,
            click_window: 0.20,
            alg_index: 0.0,
            mod_ratio: 0.0,
            pitch_sweep: 0.0,
            click_mix: 0.0,
            body_character: 0.0,
            feedback: 0.0,
            ..BeaterParams::default()
        };
        let mean_square = |sr: f32| {
            let mut voice = BeaterVoice::default();
            let start = (sr * 0.020_f32) as usize;
            let end = (sr * 0.100_f32) as usize;
            let mut energy = 0.0_f64;
            for n in 0..end {
                // Keep the body below the output limiter so clipping cannot
                // conceal a gain error. The click has decayed before 20 ms.
                let (full, click) = voice.step_pair(110.0, sr, (n == 0).then_some(0.01), None, &p);
                if n >= start {
                    assert!(click.abs() < 1.0e-6_f32);
                    energy += f64::from(full) * f64::from(full);
                }
            }
            energy / (end - start) as f64
        };
        let reference = mean_square(48_000.0);
        assert!(reference > 1.0e-4_f64);
        for sr in [8_000.0, 22_050.0, 44_100.0, 96_000.0, 192_000.0] {
            let measured = mean_square(sr);
            assert!(
                (measured / reference - 1.0_f64).abs() < 0.02_f64,
                "body gain changed at {sr} Hz: mean square {measured}, 48 kHz {reference}"
            );
        }
    }

    #[test]
    fn selecting_fracture_after_a_silent_tail_does_not_create_a_strike() {
        let mut p = BeaterParams {
            body_decay: 0.0,
            click_window: 0.0,
            pitch_sweep: 0.0,
            feedback: 0.0,
            ..BeaterParams::default()
        };
        let mut voice = BeaterVoice::default();
        for n in 0..48_000 {
            let out = voice.step_pair(110.0, 48_000.0, (n == 0).then_some(1.0), None, &p);
            if n >= 47_000 {
                assert_eq!(out, (0.0, 0.0));
            }
        }
        let idle_age = voice.age_samples;
        p.algebra = BeaterAlgebra::DualSpikeFracture;
        for _ in 0..1_024 {
            assert_eq!(voice.step_pair(110.0, 48_000.0, None, None, &p), (0.0, 0.0));
        }
        assert_eq!(voice.age_samples, idle_age);
        assert!(!voice.rebound_pending && !voice.rebound_fired);
    }

    #[test]
    fn fracture_retrigger_replaces_the_pending_contact_at_each_sample_rate() {
        let p = BeaterParams {
            algebra: BeaterAlgebra::DualSpikeFracture,
            click_window: 0.5, // 7.5 ms rebound, truncated to a sample boundary.
            ..BeaterParams::default()
        };
        for (sr, delay) in [
            (8_000.0, 60),
            (44_100.0, 330),
            (48_000.0, 360),
            (96_000.0, 720),
        ] {
            let mut voice = BeaterVoice::default();
            for n in 0..delay {
                voice.step_pair(110.0, sr, (n == 0).then_some(1.0), None, &p);
                assert!(voice.rebound_pending && !voice.rebound_fired);
            }
            // A new strike on the old contact's due sample starts a fresh
            // contact schedule, while the previously excited body can ring.
            voice.step_pair(110.0, sr, Some(0.6), None, &p);
            assert!(voice.rebound_pending && !voice.rebound_fired);
            for _ in 1..delay {
                voice.step_pair(110.0, sr, None, None, &p);
                assert!(voice.rebound_pending && !voice.rebound_fired);
            }
            let before = voice.click_env;
            voice.step_pair(110.0, sr, None, None, &p);
            assert!(!voice.rebound_pending && voice.rebound_fired);
            assert!(voice.click_env > before * 2.0_f32);
            let mut last = voice.click_env;
            for _ in 0..2 * delay {
                voice.step_pair(110.0, sr, None, None, &p);
                assert!(!voice.rebound_pending);
                assert!(
                    voice.click_env <= last,
                    "a second rebound fired without a trigger"
                );
                last = voice.click_env;
            }
        }
    }

    #[test]
    fn switching_away_from_fracture_cancels_its_pending_contact() {
        let mut p = BeaterPreset::FractureRimClap.params();
        let mut voice = BeaterVoice::default();
        voice.step_pair(110.0, 48_000.0, Some(1.0), None, &p);
        assert!(voice.rebound_pending);
        p.algebra = BeaterAlgebra::PureChowning;
        voice.step_pair(110.0, 48_000.0, None, None, &p);
        assert!(!voice.rebound_pending);
        p.algebra = BeaterAlgebra::DualSpikeFracture;
        let mut last = voice.click_env;
        for _ in 0..2 * voice.rebound_delay {
            voice.step_pair(110.0, 48_000.0, None, None, &p);
            assert!(!voice.rebound_pending && !voice.rebound_fired);
            assert!(voice.click_env <= last);
            last = voice.click_env;
        }
    }

    #[test]
    fn untriggered_and_zero_velocity_fracture_voices_reach_the_idle_fast_path() {
        let p = BeaterParams {
            algebra: BeaterAlgebra::DualSpikeFracture,
            click_window: 1.0,
            ..BeaterParams::default()
        };
        let mut voice = BeaterVoice::default();
        for _ in 0..1_024 {
            assert_eq!(voice.step_pair(110.0, 48_000.0, None, None, &p), (0.0, 0.0));
        }
        assert_eq!(voice.age_samples, 0);
        assert_eq!(voice.car_phi, 0.0);
        assert!(!voice.rebound_pending);
        for n in 0..48_000 {
            assert_eq!(
                voice.step_pair(110.0, 48_000.0, (n == 0).then_some(0.0), None, &p),
                (0.0, 0.0)
            );
            assert!(!voice.rebound_pending && !voice.rebound_fired);
        }
        let idle_age = voice.age_samples;
        for _ in 0..1_024 {
            assert_eq!(voice.step_pair(110.0, 48_000.0, None, None, &p), (0.0, 0.0));
        }
        assert_eq!(voice.age_samples, idle_age);
    }

    #[test]
    fn extreme_controls_stay_finite_bounded_and_repeat_after_reset() {
        for sr in [8_000.0, 44_100.0, 48_000.0, 96_000.0, 192_000.0] {
            for algebra in BeaterAlgebra::ALL {
                for edge in [0.0, 1.0] {
                    let p = BeaterParams {
                        algebra,
                        body_decay: edge,
                        click_window: edge,
                        alg_index: edge,
                        mod_ratio: edge,
                        pitch_sweep: edge,
                        click_mix: edge,
                        body_character: edge,
                        feedback: edge,
                        byte_mask: 0xFF,
                    };
                    for hz in [24.0, 3_200.0] {
                        let mut voice = BeaterVoice::default();
                        let mut reference = [(0_u32, 0_u32); 2_048];
                        for pass in 0..2 {
                            voice.reset();
                            for (n, expected) in reference.iter_mut().enumerate() {
                                let trigger = matches!(n, 0 | 257 | 1_024).then_some(1.5);
                                let (full, click) =
                                    voice.step_pair(hz, sr, trigger, Some((n / 31) as u8), &p);
                                for out in [full, click] {
                                    assert!(
                                        out.is_finite() && out.abs() <= 1.000_001_f32,
                                        "{algebra:?}, sr={sr}, hz={hz}, edge={edge}: {out}"
                                    );
                                }
                                assert!([
                                    voice.body_u1,
                                    voice.body_v1,
                                    voice.body_u2,
                                    voice.body_v2,
                                    voice.ap_state
                                ]
                                .iter()
                                .all(|x| x.is_finite()));
                                let bits = (full.to_bits(), click.to_bits());
                                if pass == 0 {
                                    *expected = bits;
                                } else {
                                    assert_eq!(bits, *expected);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn all_six_beater_algebras_render_finite_distinct_transients() {
        let mut signatures = [0.0_f32; 6];
        for (idx, alg) in BeaterAlgebra::ALL.into_iter().enumerate() {
            let mut voice = BeaterVoice::default();
            let mut p = BeaterPreset::SubPunchClick.params();
            p.algebra = alg;
            p.click_window = 0.45;
            p.alg_index = 0.78;
            let mut energy = 0.0_f32;
            let mut weighted = 0.0_f32;
            for n in 0..2048 {
                let (full, click) =
                    voice.step_pair(95.0, 48_000.0, (n == 0).then_some(1.0), Some(0x6D), &p);
                assert!(full.is_finite() && click.is_finite());
                energy += full * full;
                weighted += full.abs() * (1.0 + (n as f32) * 0.001);
            }
            assert!(
                energy > 0.05,
                "algebra {alg:?} produced too little energy: {energy}"
            );
            signatures[idx] = weighted;
        }
        for i in 0..6 {
            for j in (i + 1)..6 {
                assert!(
                    (signatures[i] - signatures[j]).abs() > 1e-2,
                    "algebras {i} and {j} collided: {} vs {}",
                    signatures[i],
                    signatures[j]
                );
            }
        }
    }

    #[test]
    fn xor_phase_byte_reacts_to_live_bytebus_word_and_fracture_fires_rebound() {
        let p_xor = BeaterPreset::XorGlitchTick.params();
        let mut v_a = BeaterVoice::default();
        let mut v_b = BeaterVoice::default();
        let mut byte_diff = 0.0_f32;
        for n in 0..512 {
            let a = v_a.step(140.0, 48_000.0, (n == 0).then_some(1.0), Some(0x00), &p_xor);
            let b = v_b.step(140.0, 48_000.0, (n == 0).then_some(1.0), Some(0xF3), &p_xor);
            byte_diff += (a - b).abs();
        }
        assert!(
            byte_diff > 1.0,
            "XorPhaseByte must respond audibly to ByteBus word changes"
        );

        let mut p_frac = BeaterPreset::FractureRimClap.params();
        p_frac.click_window = 0.50;
        let mut v_frac = BeaterVoice::default();
        let mut early_tail_peak = 0.0_f32;
        let mut rebound_peak = 0.0_f32;
        for n in 0..800 {
            let (_, click) =
                v_frac.step_pair(180.0, 48_000.0, (n == 0).then_some(1.0), None, &p_frac);
            if (260..340).contains(&n) {
                early_tail_peak = early_tail_peak.max(click.abs());
            }
            if (350..460).contains(&n) {
                rebound_peak = rebound_peak.max(click.abs());
            }
        }
        assert!(
            rebound_peak > early_tail_peak * 1.25,
            "expected fracture rebound spike ({rebound_peak}) > pre-rebound decay ({early_tail_peak})"
        );
    }
}
