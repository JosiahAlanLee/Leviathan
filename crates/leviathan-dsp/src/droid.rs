// SPDX-License-Identifier: BSD-3-Clause
// Copyright (c) 2026, Josiah Alan Lee
//
// Rust ports of the author's Leviathan_Droid synth.hpp engines 0..3 at
// 455a9a300db925c5640ad34080f2a59b0a8a6970. See docs/DROID_PORTS.md for the
// source boundary, numerical comparisons and deliberate host differences.
// The oscillator equations, phase order and increment caps are preserved.
// This module does not change the rack's mixer, pan or existing voice math.

use crate::wrap_turns;
use core::f32::consts::TAU;
use leviathan_core::SOUND_PARAMS;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    FoldedPhase,
    Fm,
    Inharmonic,
    PhaseFeedback,
}

const DEFAULT_PARAMS: [f32; SOUND_PARAMS] =
    [32.0 / 127.0, 45.0 / 127.0, 0.1, 0.2, 0.5, 0.5, 0.5, 0.7];

#[derive(Clone, Debug, Default)]
struct Oscillator {
    phase: f32,
    mod_phase: f32,
    aux_phase: f32,
    last: f32,
}

impl Oscillator {
    #[inline]
    fn step(&mut self, mode: Mode, inc: f32, x: f32, y: f32, phase_mod: f32) -> f32 {
        self.phase = wrap_turns(self.phase + inc);
        let phase = wrap_turns(self.phase + 0.25 * phase_mod);
        match mode {
            Mode::FoldedPhase => {
                let knee = 0.12 + 0.76 * x;
                let warped = if phase < knee {
                    0.5 * phase / knee
                } else {
                    0.5 + 0.5 * (phase - knee) / (1.0 - knee)
                };
                let source = sin_radians(TAU * warped);
                sin_radians(source * (1.57 + 5.0 * y))
            }
            Mode::Fm => {
                self.mod_phase = wrap_turns(self.mod_phase + (inc * (1.0 + 5.0 * y)).min(0.35));
                sin_radians(TAU * phase + (0.1 + 7.0 * x) * sin_radians(TAU * self.mod_phase))
            }
            Mode::Inharmonic => {
                self.mod_phase = wrap_turns(self.mod_phase + (inc * (2.01 + 1.5 * x)).min(0.35));
                self.aux_phase = wrap_turns(self.aux_phase + (inc * (3.79 + 2.0 * y)).min(0.4));
                0.57 * sin_radians(TAU * phase)
                    + 0.28 * sin_radians(TAU * self.mod_phase)
                    + 0.15 * sin_radians(TAU * self.aux_phase)
            }
            Mode::PhaseFeedback => {
                self.mod_phase = wrap_turns(self.mod_phase + (inc * (0.5 + 3.0 * y)).min(0.35));
                let out = sin_radians(
                    TAU * phase + 3.0 * x * self.last + 1.5 * y * sin_radians(TAU * self.mod_phase),
                );
                self.last = out;
                out
            }
        }
    }
}

#[derive(Clone, Debug, Default)]
struct Rates {
    sample_rate: f32,
    attack_seconds: f32,
    release_seconds: f32,
    attack: f32,
    release: f32,
    smooth: f32,
    steal: f32,
}

impl Rates {
    #[inline]
    fn update(&mut self, sample_rate: f32, attack_seconds: f32, release_seconds: f32) {
        if self.sample_rate != sample_rate {
            self.smooth = 1.0 - exp_small(-1.0 / (0.012 * sample_rate));
            self.steal = exp_small(-1.0 / (0.003 * sample_rate));
        }
        if self.sample_rate != sample_rate || self.attack_seconds != attack_seconds {
            self.attack = 1.0 - exp_small(-1.0 / (attack_seconds * sample_rate));
        }
        if self.sample_rate != sample_rate || self.release_seconds != release_seconds {
            self.release = exp_small(-1.0 / (release_seconds * sample_rate));
        }
        self.sample_rate = sample_rate;
        self.attack_seconds = attack_seconds;
        self.release_seconds = release_seconds;
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct Voice {
    oscillator: Oscillator,
    mode: Option<Mode>,
    rates: Rates,
    controls: [f32; 2],
    controls_ready: bool,
    envelope: f32,
    velocity: f32,
    active: bool,
    stolen: f32,
    steal_weight: f32,
    previous: f32,
    bend: f32,
    bend_ratio: f32,
}

const _: () = assert!(core::mem::size_of::<Voice>() <= 128);

impl Voice {
    /// Detach a new note after the host has saved the previous release tail.
    /// Droid's X/Y controls belong to the lane, so stealing a synthesis voice
    /// must not restart their slew. Explicit engine/reset paths use Default.
    pub(super) fn fresh_note(&self) -> Self {
        Self {
            mode: self.mode,
            rates: self.rates.clone(),
            controls: self.controls,
            controls_ready: self.controls_ready,
            bend: self.bend,
            bend_ratio: self.bend_ratio,
            ..Self::default()
        }
    }

    #[cfg(test)]
    pub(super) fn xy(&self) -> [f32; 2] {
        self.controls
    }

    /// P0/P1 retain the source X/Y controls and 12 ms smoothing. P2/P3 expose
    /// its attack/release constants; P4..P7 expose the original bend, phase,
    /// amplitude modulation and part level, in the host's normalized units.
    #[inline]
    pub(super) fn step(
        &mut self,
        mode: Mode,
        hz: f32,
        sample_rate: f32,
        gate: bool,
        trigger: Option<f32>,
        params: &[f32; SOUND_PARAMS],
    ) -> f32 {
        if self.mode != Some(mode) {
            *self = Self::default();
            self.mode = Some(mode);
        }
        let p: [f32; SOUND_PARAMS] = core::array::from_fn(|i| {
            if params[i].is_finite() {
                params[i].clamp(0.0, 1.0)
            } else {
                DEFAULT_PARAMS[i]
            }
        });
        let sr = if sample_rate.is_finite() && (8_000.0..=768_000.0).contains(&sample_rate) {
            sample_rate
        } else {
            48_000.0
        };
        self.rates
            .update(sr, crate::macro_units::droid_attack(p[2]), crate::macro_units::droid_release(p[3]));
        // A newly assigned lane starts at its authored patch, with no glide
        // from an unrelated default. Subsequent controls slew across notes.
        if !self.controls_ready {
            self.controls = [p[0], p[1]];
            self.controls_ready = true;
        }
        for (value, target) in self.controls.iter_mut().zip(p) {
            let difference = target - *value;
            if difference.abs() < 1e-20 {
                *value = target;
            } else {
                *value += difference * self.rates.smooth;
            }
        }
        if let Some(velocity) = trigger {
            let velocity = if velocity.is_finite() {
                velocity.clamp(0.0, 1.0)
            } else {
                0.0
            };
            let stealing = self.active && velocity > 0.0;
            self.stolen = if stealing { self.previous } else { 0.0 };
            self.steal_weight = if stealing { 1.0 } else { 0.0 };
            self.oscillator = Oscillator::default();
            self.envelope = 0.0;
            self.velocity = velocity;
            self.active = velocity > 0.0;
            self.previous = 0.0;
        }
        if !self.active {
            return 0.0;
        }
        if gate {
            self.envelope += (1.0 - self.envelope) * self.rates.attack;
        } else {
            self.envelope *= self.rates.release;
            if self.envelope < 0.0001 {
                self.envelope = 0.0;
                self.active = false;
                self.previous = 0.0;
                self.stolen = 0.0;
                self.steal_weight = 0.0;
                return 0.0;
            }
        }
        if self.bend_ratio == 0.0 || self.bend != p[4] {
            self.bend = p[4];
            self.bend_ratio = exp_small(core::f32::consts::LN_2 * ((2.0 * p[4] - 1.0) / 6.0));
        }
        let hz = if hz.is_finite() {
            hz.clamp(0.0, sr)
        } else {
            0.0
        };
        let inc = ((hz * self.bend_ratio) / sr).min(0.2);
        let raw = self.oscillator.step(
            mode,
            inc,
            self.controls[0],
            self.controls[1],
            2.0 * p[5] - 1.0,
        );
        // Droid's .1 part-mix headroom and .8*tanh stereo master are host
        // stages; the Rust rack already supplies its own gain and limiter.
        let signal = raw * self.envelope * self.velocity * p[7] * (0.5 + p[6]);
        // Crossfade from the previous output over 3 ms. A convex blend stays
        // within the voice's amplitude bound even under sample-rate triggers
        // and changing phase controls; an additive residual can accumulate.
        let out = signal + (self.stolen - signal) * self.steal_weight;
        self.steal_weight *= self.rates.steal;
        if self.steal_weight < 1e-20 {
            self.steal_weight = 0.0;
            self.stolen = 0.0;
        }
        self.previous = out;
        out
    }
}

/// A bounded-argument sine for these four oscillators. Use wider intermediates
/// so small approximation errors are not amplified by one-sample feedback.
/// The input was already formed with the source's f32 arithmetic. Range
/// reduction and a degree-17 Taylor polynomial on [-pi/2, pi/2] are evaluated
/// in f64, then rounded once. This is not a platform-libm bit-parity claim.
#[inline]
fn sin_radians(value: f32) -> f32 {
    use core::f64::consts::{FRAC_PI_2, PI, TAU};
    let x = f64::from(value);
    let mut x = x - (x / TAU) as i32 as f64 * TAU;
    if x > PI {
        x -= TAU;
    }
    if x < -PI {
        x += TAU;
    }
    if x > FRAC_PI_2 {
        x = PI - x;
    }
    if x < -FRAC_PI_2 {
        x = -PI - x;
    }
    let xx = x * x;
    let p = 1.0
        + xx * (-1.0 / 6.0
            + xx * (1.0 / 120.0
                + xx * (-1.0 / 5040.0
                    + xx * (1.0 / 362880.0
                        + xx * (-1.0 / 39916800.0
                            + xx * (1.0 / 6227020800.0
                                + xx * (-1.0 / 1307674368000.0
                                    + xx * (1.0 / 355687428096000.0))))))));
    (x * p) as f32
}

/// All callers bound |x| <= .125. The terms are far below f32 precision by
/// degree 12. Cache the resulting coefficients when rate/parameters change.
#[inline]
fn exp_small(x: f32) -> f32 {
    let x = f64::from(x);
    let mut term = 1.0;
    let mut sum = 1.0;
    for n in 1..=12 {
        term *= x / f64::from(n);
        sum += term;
    }
    sum as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODES: [Mode; 4] = [
        Mode::FoldedPhase,
        Mode::Fm,
        Mode::Inharmonic,
        Mode::PhaseFeedback,
    ];

    #[test]
    fn oscillators_and_envelopes_match_observed_droid_cpp_reference() {
        let bytes = include_bytes!("../tests/fixtures/droid_classic_455a9a3.bin");
        assert_eq!(&bytes[..8], b"LDREF001");
        let mut cursor = 8;
        let read_u32 = |cursor: &mut usize| {
            let value = u32::from_le_bytes(bytes[*cursor..*cursor + 4].try_into().unwrap());
            *cursor += 4;
            value
        };
        let read_f32 = |cursor: &mut usize| f32::from_bits(read_u32(cursor));
        let cases = read_u32(&mut cursor);
        let frames = read_u32(&mut cursor);
        assert_eq!((cases, frames), (32, 32));
        for case in 0..cases {
            let mode = MODES[read_u32(&mut cursor) as usize];
            let sr = read_u32(&mut cursor) as f32;
            let _note = read_u32(&mut cursor);
            let hz = read_f32(&mut cursor);
            let mut params = DEFAULT_PARAMS;
            params[0] = read_f32(&mut cursor);
            params[1] = read_f32(&mut cursor);
            let mut osc = Oscillator::default();
            let mut reference_state_osc = Oscillator::default();
            let mut voice = Voice::default();
            let mut previous_reference = 0.0;
            for frame in 0..frames {
                let expected: [f32; 6] = core::array::from_fn(|_| read_f32(&mut cursor));
                let raw = osc.step(mode, (hz / sr).min(0.2), params[0], params[1], 0.0);
                // At feedback gain >1 the recurrence can amplify a one-ULP
                // sinf difference into a different trajectory. Check its
                // short continuous prefix AND every update from the actual
                // C++ state, rather than loosening a long-trace tolerance.
                let continuous = mode != Mode::PhaseFeedback || params[0] <= 1.0 / 3.0 || frame < 8;
                if continuous {
                    assert!(
                        (raw - expected[0]).abs() < 1e-5,
                        "case {case} {mode:?}, sample {frame}: Rust {raw}, C++ {}",
                        expected[0]
                    );
                    assert!(
                        (osc.last - expected[5]).abs() < 1e-5,
                        "case {case}, sample {frame}, feedback state"
                    );
                }
                reference_state_osc.last = previous_reference;
                let one_step =
                    reference_state_osc.step(mode, (hz / sr).min(0.2), params[0], params[1], 0.0);
                assert!(
                    (one_step - expected[0]).abs() < 1.2e-6,
                    "case {case}, sample {frame}, update from reference state"
                );
                previous_reference = expected[0];
                assert_eq!(
                    osc.phase, expected[2],
                    "case {case}, sample {frame}, fundamental phase"
                );
                assert_eq!(
                    osc.mod_phase, expected[3],
                    "case {case}, sample {frame}, modulator phase"
                );
                assert_eq!(
                    osc.aux_phase, expected[4],
                    "case {case}, sample {frame}, third partial phase"
                );
                let out = voice.step(mode, hz, sr, true, (frame == 0).then_some(1.0), &params);
                assert!(
                    (voice.envelope - expected[1]).abs() < 1e-6,
                    "case {case}, sample {frame}, amplitude envelope"
                );
                if continuous {
                    assert!(
                        (out - expected[0] * expected[1] * params[7]).abs() < 1e-5,
                        "case {case}, sample {frame}, normalized voice output"
                    );
                }
            }
        }
        assert_eq!(cursor, bytes.len());
    }

    #[test]
    fn math_matches_native_reference_across_actual_argument_range() {
        for i in -16_000..=16_000 {
            let x = i as f32 * 0.001;
            assert!((sin_radians(x) - x.sin()).abs() < 1.2e-7, "sin({x})");
        }
        for i in -1250..=1250 {
            let x = i as f32 * 0.0001;
            assert!((exp_small(x) - x.exp()).abs() < 1.2e-7, "exp({x})");
        }
    }

    #[test]
    fn default_envelope_has_droid_time_constants_at_each_rate() {
        for sr in [8_000.0, 44_100.0, 48_000.0, 96_000.0, 192_000.0] {
            let mut voice = Voice::default();
            voice.step(Mode::Fm, 220.0, sr, true, Some(1.0), &DEFAULT_PARAMS);
            assert!((voice.rates.attack - (1.0 - (-1.0 / (0.004 * sr)).exp())).abs() < 1.2e-7);
            assert!((voice.rates.release - (-1.0 / (0.085 * sr)).exp()).abs() < 1.2e-7);
            assert!((voice.rates.smooth - (1.0 - (-1.0 / (0.012 * sr)).exp())).abs() < 1.2e-7);
            for _ in 1..(0.004 * sr) as usize {
                voice.step(Mode::Fm, 220.0, sr, true, None, &DEFAULT_PARAMS);
            }
            assert!((voice.envelope - (1.0 - (-1.0_f32).exp())).abs() < 0.003);
            let held = voice.envelope;
            for _ in 0..(0.085 * sr) as usize {
                voice.step(Mode::Fm, 220.0, sr, false, None, &DEFAULT_PARAMS);
            }
            assert!((voice.envelope / held - (-1.0_f32).exp()).abs() < 0.002);
        }
    }

    #[test]
    fn voices_are_silent_until_triggered_and_release_to_exact_silence() {
        for mode in MODES {
            let mut voice = Voice::default();
            for _ in 0..64 {
                assert_eq!(
                    voice.step(mode, 220.0, 48_000.0, true, None, &DEFAULT_PARAMS),
                    0.0
                );
            }
            let mut energy = 0.0;
            for i in 0..4096 {
                let s = voice.step(
                    mode,
                    220.0,
                    48_000.0,
                    true,
                    (i == 0).then_some(0.8),
                    &DEFAULT_PARAMS,
                );
                energy += s * s;
            }
            assert!(energy > 1.0, "{mode:?}");
            for _ in 0..48_000 {
                voice.step(mode, 220.0, 48_000.0, false, None, &DEFAULT_PARAMS);
            }
            assert!(!voice.active, "{mode:?}");
            assert_eq!(
                voice.step(mode, 220.0, 48_000.0, false, None, &DEFAULT_PARAMS),
                0.0
            );
            assert_eq!(
                voice.step(mode, 220.0, 48_000.0, true, Some(0.0), &DEFAULT_PARAMS),
                0.0
            );
        }
    }

    #[test]
    fn xy_slew_survives_retrigger_and_stealing_keeps_the_previous_sample() {
        let mut voice = Voice::default();
        let mut params = DEFAULT_PARAMS;
        for i in 0..1000 {
            voice.step(
                Mode::FoldedPhase,
                440.0,
                48_000.0,
                true,
                (i == 0).then_some(1.0),
                &params,
            );
        }
        let previous = voice.previous;
        params[0] = 1.0;
        let actual = voice.step(Mode::FoldedPhase, 440.0, 48_000.0, true, Some(1.0), &params);
        assert!(voice.controls[0] > DEFAULT_PARAMS[0] && voice.controls[0] < 0.26);
        assert!((actual - previous).abs() < 0.004);
        assert!((actual - previous).abs() < 1e-7);
        params[0] = 0.0;
        params[1] = 0.0;
        for _ in 0..48_000 {
            voice.step(Mode::FoldedPhase, 440.0, 48_000.0, true, None, &params);
        }
        assert_eq!(
            voice.stolen, 0.0,
            "held notes must not retain subnormal steal residuals"
        );
        assert_eq!(
            voice.controls, [0.0; 2],
            "zero targets must not retain subnormal control states"
        );
    }

    #[test]
    fn dense_retriggers_do_not_accumulate_the_previous_output() {
        for mode in MODES {
            let mut voice = Voice::default();
            for i in 0..1000 {
                voice.step(
                    mode,
                    440.0,
                    48_000.0,
                    true,
                    (i == 0).then_some(1.0),
                    &DEFAULT_PARAMS,
                );
            }
            let previous = voice.previous;
            for _ in 0..48_000 {
                let s = voice.step(mode, 440.0, 48_000.0, true, Some(1.0), &DEFAULT_PARAMS);
                assert!((s - previous).abs() < 1e-6, "{mode:?}: accumulated {s}");
            }
        }
    }

    #[test]
    fn retrigger_crossfade_is_bounded_even_when_phase_and_level_jump() {
        let mut params = DEFAULT_PARAMS;
        params[0] = 0.0;
        params[1] = 0.0;
        params[2] = 0.0;
        params[6] = 1.0;
        params[7] = 1.0;
        for mode in MODES {
            for period in [2, 3, 31, 480] {
                let mut voice = Voice::default();
                for i in 0..24_000 {
                    params[5] = (i & 1) as f32;
                    let out = voice.step(
                        mode,
                        440.0,
                        48_000.0,
                        true,
                        (i % period == 0).then_some(1.0),
                        &params,
                    );
                    assert!(
                        out.is_finite() && out.abs() <= 1.501,
                        "{mode:?}, period {period}, sample {i}: {out}"
                    );
                }
            }
        }
    }

    #[test]
    fn bounded_extremes_and_invalid_inputs_do_not_poison_state() {
        for mode in MODES {
            for sr in [8_000.0, 44_100.0, 48_000.0, 96_000.0, 192_000.0] {
                for corner in 0..4 {
                    let mut params = DEFAULT_PARAMS;
                    params[0] = (corner & 1) as f32;
                    params[1] = (corner >> 1) as f32;
                    params[7] = 1.0;
                    let mut voice = Voice::default();
                    for i in 0..4096 {
                        let hz = if i < 2048 { 13.75 } else { 20_000.0 };
                        let s = voice.step(mode, hz, sr, true, (i == 0).then_some(1.0), &params);
                        assert!(
                            s.is_finite() && s.abs() <= 1.001,
                            "{mode:?} {sr} {corner}: {s}"
                        );
                    }
                }
            }
            let mut voice = Voice::default();
            let invalid = [
                f32::NAN,
                f32::INFINITY,
                -2.0,
                9.0,
                f32::NEG_INFINITY,
                2.0,
                -4.0,
                f32::NAN,
            ];
            for i in 0..256 {
                assert!(voice
                    .step(
                        mode,
                        f32::NAN,
                        f32::NAN,
                        true,
                        (i == 0).then_some(0.8),
                        &invalid
                    )
                    .is_finite());
            }
        }
    }

    #[test]
    fn feedback_memory_changes_the_wave_and_is_cleared_with_the_voice() {
        let mut a = Oscillator::default();
        let mut b = Oscillator::default();
        let mut difference = 0.0;
        for _ in 0..1024 {
            let x = a.step(Mode::PhaseFeedback, 440.0 / 48_000.0, 0.8, 0.35, 0.0);
            b.last = 0.0;
            let y = b.step(Mode::PhaseFeedback, 440.0 / 48_000.0, 0.8, 0.35, 0.0);
            difference += (x - y).abs();
        }
        assert!(difference > 100.0);
        a = Oscillator::default();
        let mut fresh = Oscillator::default();
        for _ in 0..1024 {
            assert_eq!(
                a.step(Mode::PhaseFeedback, 0.01, 0.9, 0.3, 0.0),
                fresh.step(Mode::PhaseFeedback, 0.01, 0.9, 0.3, 0.0)
            );
        }
    }

    #[test]
    fn non_finite_params_fall_back_to_defaults() {
        let mut nan_params = DEFAULT_PARAMS;
        nan_params[0] = f32::NAN;
        nan_params[5] = f32::INFINITY;
        let mut a = Voice::default();
        let mut b = Voice::default();
        for i in 0..256 {
            let gate = i < 128;
            let trigger = (i == 0).then_some(1.0);
            let out_nan = a.step(Mode::Fm, 220.0, 48_000.0, gate, trigger, &nan_params);
            let out_def = b.step(Mode::Fm, 220.0, 48_000.0, gate, trigger, &DEFAULT_PARAMS);
            assert_eq!(out_nan, out_def);
        }
    }

    #[test]
    fn out_of_range_sample_rate_falls_back_to_default() {
        let mut a = Voice::default();
        let mut b = Voice::default();
        for i in 0..128 {
            let trigger = (i == 0).then_some(1.0);
            let out_bad = a.step(Mode::FoldedPhase, 330.0, 0.0, true, trigger, &DEFAULT_PARAMS);
            let out_def = b.step(Mode::FoldedPhase, 330.0, 48_000.0, true, trigger, &DEFAULT_PARAMS);
            assert_eq!(out_bad, out_def);
        }
    }

    #[test]
    fn step_is_deterministic_for_identical_sequences() {
        let mut a = Voice::default();
        let mut b = Voice::default();
        for i in 0..512 {
            let trigger = (i % 37 == 0).then_some(1.0);
            let gate = i % 5 != 4;
            let out_a = a.step(Mode::Inharmonic, 440.0, 48_000.0, gate, trigger, &DEFAULT_PARAMS);
            let out_b = b.step(Mode::Inharmonic, 440.0, 48_000.0, gate, trigger, &DEFAULT_PARAMS);
            assert_eq!(out_a, out_b);
        }
    }

    #[test]
    fn outputs_stay_finite_across_modes_and_rates() {
        for mode in MODES {
            for sr in [8_000.0, 48_000.0, 96_000.0, 768_000.0] {
                let mut voice = Voice::default();
                for i in 0..256 {
                    let trigger = (i == 0).then_some(1.0);
                    let out = voice.step(mode, 220.0, sr, true, trigger, &DEFAULT_PARAMS);
                    assert!(out.is_finite(), "{mode:?}, sr {sr}, sample {i}: {out}");
                }
            }
        }
    }

    #[test]
    fn zero_velocity_trigger_stays_silent() {
        let mut voice = Voice::default();
        for _ in 0..128 {
            assert_eq!(
                voice.step(Mode::Fm, 220.0, 48_000.0, true, Some(0.0), &DEFAULT_PARAMS),
                0.0
            );
        }
    }

    #[test]
    fn changing_mode_resets_voice_state() {
        let mut voice = Voice::default();
        for _ in 0..256 {
            voice.step(Mode::Fm, 220.0, 48_000.0, true, Some(1.0), &DEFAULT_PARAMS);
        }
        let mut fresh = Voice::default();
        let out_fresh = fresh.step(Mode::PhaseFeedback, 220.0, 48_000.0, true, Some(1.0), &DEFAULT_PARAMS);
        let out_reset = voice.step(Mode::PhaseFeedback, 220.0, 48_000.0, true, Some(1.0), &DEFAULT_PARAMS);
        assert_eq!(out_reset, out_fresh);
    }

    #[test]
    fn fresh_note_preserves_lane_controls() {
        let mut params = DEFAULT_PARAMS;
        params[0] = 0.9;
        params[1] = 0.1;
        let mut voice = Voice::default();
        for _ in 0..32 {
            voice.step(Mode::Fm, 220.0, 48_000.0, true, Some(1.0), &params);
        }
        let fresh = voice.fresh_note();
        assert_eq!(fresh.xy(), voice.xy());
        assert_eq!(fresh.mode, voice.mode);
    }
}
