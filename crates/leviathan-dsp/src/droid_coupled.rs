// SPDX-License-Identifier: BSD-3-Clause
// Copyright (c) 2026, Josiah Alan Lee
//
// Author-requested Rust ports of Leviathan_Droid coupling.hpp::Lattice at
// 455a9a300db925c5640ad34080f2a59b0a8a6970. See docs/DROID_PORTS.md for the
// source boundary, reference comparisons and host integration differences.

//! Droid's per-voice resonator and coupled-phase oscillator state.
//!
//! The caller owns the fundamental phase, envelope and parameter smoothing.
//! Both sources share the original small state object; switching sources does
//! not implicitly reset it. A new note starts with [`Lattice::default`].

use crate::{droid_math::sin_radians, wrap_turns};
use core::f32::consts::TAU;

/// Three bounded complex resonators and one coupled secondary oscillator.
#[derive(Clone, Debug)]
pub struct Lattice {
    real: [f32; 3],
    imag: [f32; 3],
    previous: f32,
    other: f32,
}

impl Default for Lattice {
    fn default() -> Self {
        Self {
            real: [0.0; 3],
            imag: [0.0; 3],
            previous: 0.0,
            other: 0.25,
        }
    }
}

impl Lattice {
    /// Advance the resonators once and return their mean real component.
    ///
    /// `phase` is the wrapped **raw fundamental phase**, before external phase
    /// modulation. A wrap excites all three resonators. `inc` is the host's
    /// fundamental increment (normally capped at 0.20 cycles/sample), while
    /// `coupling`, `decay` and `excite` are finite normalized controls. Droid
    /// maps X to `excite = 0.35 + 0.65 * X`, Z to coupling and W to decay.
    ///
    /// Damping is deliberately per sample, `0.985 + 0.0148 * decay`, so its
    /// time in seconds changes with host sample rate, as in the source.
    #[inline]
    pub fn step(&mut self, phase: f32, inc: f32, coupling: f32, decay: f32, excite: f32) -> f32 {
        let impulse = if phase < self.previous { excite } else { 0.0 };
        self.previous = phase;
        let old = self.real;
        let ratios = [1.0, 1.414_213_5, 2.71];
        let damp = 0.985 + 0.0148 * decay;
        let mix = 0.12 * coupling;
        for (i, ratio) in ratios.into_iter().enumerate() {
            let turn = (inc * ratio).min(0.45);
            let c = sin_turns(turn + 0.25);
            let s = sin_turns(turn);
            let a = self.real[i];
            let b = self.imag[i];
            let next = damp * (c * a - s * b)
                + impulse * (0.22 - 0.045 * i as f32)
                + mix * (old[(i + 1) % 3] - a);
            self.real[i] = safe_bipolar(next);
            self.imag[i] = safe_bipolar(damp * (s * a + c * b));
        }
        (self.real[0] + self.real[1] + self.real[2]) / 3.0
    }

    /// Advance the secondary oscillator, then read the phase-coupled source.
    ///
    /// Unlike [`Self::step`], `phase` includes external phase modulation. X
    /// sets phase interaction, Z sets the secondary ratio and W sets its
    /// influence on the output. Inputs are finite and controls are normalized.
    /// Negative instantaneous increments are retained and wrapped correctly.
    #[inline]
    pub fn oscillator(&mut self, phase: f32, inc: f32, x: f32, z: f32, w: f32) -> f32 {
        self.other = wrap_turns(
            self.other + inc * (0.5 + 2.0 * z) + inc * 0.8 * x * sin_turns(phase - self.other),
        );
        sin_turns(phase + w * 0.25 * sin_turns(self.other - phase))
    }
}

#[inline]
fn sin_turns(turns: f32) -> f32 {
    // Match Droid's f32 argument multiplication before wide sine evaluation.
    sin_radians(TAU * turns)
}

#[inline]
fn safe_bipolar(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(lattice: &Lattice) -> [f32; 8] {
        [
            lattice.real[0],
            lattice.real[1],
            lattice.real[2],
            lattice.imag[0],
            lattice.imag[1],
            lattice.imag[2],
            lattice.previous,
            lattice.other,
        ]
    }

    fn from_state(values: [f32; 8]) -> Lattice {
        Lattice {
            real: [values[0], values[1], values[2]],
            imag: [values[3], values[4], values[5]],
            previous: values[6],
            other: values[7],
        }
    }

    fn run(lattice: &mut Lattice, mode: u32, phase: f32, inc: f32, p: [f32; 3]) -> f32 {
        match mode {
            0 => lattice.step(phase, inc, p[0], p[1], p[2]),
            1 => lattice.oscillator(phase, inc, p[0], p[1], p[2]),
            _ => panic!("unknown reference mode {mode}"),
        }
    }

    fn assert_near(actual: f32, expected: f32, tolerance: f32, case: usize, frame: u32) {
        assert!(
            actual.is_finite() && (actual - expected).abs() <= tolerance,
            "case {case}, frame {frame}: {actual} != {expected} (tolerance {tolerance})"
        );
    }

    #[test]
    fn source_generated_cpp_traces_and_individual_updates_agree() {
        let bytes = include_bytes!("../tests/fixtures/droid_coupled_455a9a3.bin");
        assert_eq!(&bytes[..8], b"LDCP0001");
        let mut cursor = 8;
        let read_u32 = |cursor: &mut usize| {
            let value = u32::from_le_bytes(bytes[*cursor..*cursor + 4].try_into().unwrap());
            *cursor += 4;
            value
        };
        let read_f32 = |cursor: &mut usize| f32::from_bits(read_u32(cursor));
        let cases = read_u32(&mut cursor) as usize;
        assert!(cases >= 30);
        for case in 0..cases {
            let mode = read_u32(&mut cursor);
            let frames = read_u32(&mut cursor);
            let records = read_u32(&mut cursor);
            let _rate = read_f32(&mut cursor);
            let mut phase = read_f32(&mut cursor);
            let advance = read_f32(&mut cursor);
            let offset = read_f32(&mut cursor);
            let inc = read_f32(&mut cursor);
            let controls = core::array::from_fn(|_| read_f32(&mut cursor));
            let initial = core::array::from_fn(|_| read_f32(&mut cursor));
            let mut continuous = from_state(initial);
            let mut next_record = read_u32(&mut cursor);
            let mut recorded = 0;
            for frame in 0..frames {
                phase = wrap_turns(phase + advance);
                let input_phase = wrap_turns(phase + offset);
                let output = run(&mut continuous, mode, input_phase, inc, controls);
                assert!(output.is_finite() && output.abs() <= 1.0);
                assert!(continuous
                    .real
                    .iter()
                    .all(|v| v.is_finite() && v.abs() <= 1.0));
                assert!(continuous
                    .imag
                    .iter()
                    .all(|v| v.is_finite() && v.abs() <= 1.0));
                assert!((0.0..1.0).contains(&continuous.other));
                if frame != next_record {
                    continue;
                }
                let expected_phase = read_f32(&mut cursor);
                let expected_output = read_f32(&mut cursor);
                let before = core::array::from_fn(|_| read_f32(&mut cursor));
                let after: [f32; 8] = core::array::from_fn(|_| read_f32(&mut cursor));
                assert_eq!(input_phase.to_bits(), expected_phase.to_bits());
                let mut individual = from_state(before);
                let individual_output = run(&mut individual, mode, input_phase, inc, controls);
                assert_near(individual_output, expected_output, 2.0e-6, case, frame);
                for (actual, expected) in state(&individual).into_iter().zip(after) {
                    assert_near(actual, expected, 2.0e-6, case, frame);
                }
                // Continuous trajectories include two-second unexcited tails.
                // Their rounding errors accumulate; one-step comparisons above
                // separately establish agreement of each observed update.
                assert_near(output, expected_output, 2.0e-4, case, frame);
                for (actual, expected) in state(&continuous).into_iter().zip(after) {
                    assert_near(actual, expected, 2.0e-4, case, frame);
                }
                recorded += 1;
                if recorded < records {
                    next_record = read_u32(&mut cursor);
                }
            }
            assert_eq!(recorded, records);
        }
        assert_eq!(cursor, bytes.len());
    }

    #[test]
    fn resonator_waits_for_raw_fundamental_wrap_and_uses_snapshot_coupling() {
        let mut lattice = Lattice::default();
        assert_eq!(lattice.step(0.4, 0.01, 1.0, 1.0, 1.0), 0.0);
        assert_eq!(lattice.step(0.9, 0.01, 1.0, 1.0, 1.0), 0.0);
        let first = lattice.step(0.1, 0.0, 1.0, 0.0, 1.0);
        assert_near(first, 0.175, 1.0e-7, 0, 0);
        assert_eq!(lattice.real, [0.22, 0.175, 0.13]);
        let old = lattice.real;
        lattice.step(0.1, 0.0, 1.0, 0.0, 0.0);
        for i in 0..3 {
            assert_eq!(
                lattice.real[i],
                0.985 * old[i] + 0.12 * (old[(i + 1) % 3] - old[i])
            );
        }
        assert_eq!(lattice.other, 0.25);
    }

    #[test]
    fn coupled_phase_retains_backward_motion_and_signed_wrap() {
        let mut lattice = Lattice::default();
        lattice.oscillator(0.0, 0.2, 1.0, 0.0, 1.0);
        assert!(lattice.other < 0.25);
        assert_near(lattice.other, 0.19, 1.0e-7, 0, 0);
        lattice.other = 0.01;
        lattice.oscillator(0.75, 0.2, 1.0, 0.0, 1.0);
        assert!(lattice.other > 0.9 && lattice.other < 1.0);
        assert_eq!(lattice.real, [0.0; 3]);
        assert_eq!(lattice.imag, [0.0; 3]);
        assert_eq!(lattice.previous, 0.0);
    }

    #[test]
    fn reset_reproduces_first_sample_and_clones_are_independent() {
        let mut used = Lattice::default();
        for frame in 0..1024 {
            let phase = wrap_turns(frame as f32 * 0.09);
            used.step(phase, 0.09, 0.9, 1.0, 0.8);
            used.oscillator(phase, 0.09, 0.8, 0.9, 1.0);
        }
        let original = state(&used);
        let mut cloned = used.clone();
        cloned.step(0.0, 0.2, 1.0, 0.0, 1.0);
        cloned.oscillator(0.1, 0.2, 1.0, 0.0, 1.0);
        assert_eq!(state(&used), original);
        assert_ne!(state(&cloned), original);
        used = Lattice::default();
        let mut fresh = Lattice::default();
        for frame in 0..1024 {
            let phase = wrap_turns(frame as f32 * 0.07);
            assert_eq!(
                used.step(phase, 0.07, 0.4, 0.8, 0.7),
                fresh.step(phase, 0.07, 0.4, 0.8, 0.7)
            );
            assert_eq!(
                used.oscillator(phase, 0.07, 0.4, 0.5, 0.9),
                fresh.oscillator(phase, 0.07, 0.4, 0.5, 0.9)
            );
        }
    }

    #[test]
    fn normalized_extremes_remain_bounded_in_long_runs() {
        for mask in 0..8 {
            let p = core::array::from_fn::<_, 3, _>(|i| ((mask >> i) & 1) as f32);
            let mut lattice = Lattice::default();
            let mut oscillator = Lattice::default();
            let mut phase = 0.0;
            for frame in 0..96_000 {
                let inc = if frame < 48_000 {
                    440.0 / 48_000.0
                } else {
                    0.2
                };
                phase = wrap_turns(phase + inc);
                let resonant = lattice.step(phase, inc, p[1], p[2], 0.35 + 0.65 * p[0]);
                let coupled = oscillator.oscillator(phase, inc, p[0], p[1], p[2]);
                assert!(resonant.is_finite() && resonant.abs() <= 1.0);
                assert!(coupled.is_finite() && coupled.abs() <= 1.0);
                assert!(lattice
                    .real
                    .iter()
                    .chain(&lattice.imag)
                    .all(|v| v.is_finite() && v.abs() <= 1.0));
                assert!((0.0..1.0).contains(&oscillator.other));
            }
        }
    }

    #[test]
    fn unexcited_tail_damping_is_per_sample() {
        let initial = Lattice {
            real: [0.22, 0.175, 0.13],
            ..Lattice::default()
        };
        let mut endpoints = [0.0; 3];
        for (index, rate) in [44_100, 48_000, 96_000].into_iter().enumerate() {
            let mut lattice = initial.clone();
            // Zero rotation isolates the exact source damping recurrence.
            let mut expected = initial.real[0];
            for _ in 0..rate / 10 {
                lattice.step(0.0, 0.0, 0.0, 1.0, 0.0);
                expected *= 0.985 + 0.0148;
            }
            assert_eq!(lattice.real[0], expected);
            endpoints[index] = lattice.real[0];
        }
        assert!(endpoints[0] > endpoints[1]);
        assert!(endpoints[1] > endpoints[2]);
    }

    #[test]
    fn default_state_is_zeroed() {
        let lattice = Lattice::default();
        assert_eq!(lattice.real, [0.0; 3]);
        assert_eq!(lattice.imag, [0.0; 3]);
        assert_eq!(lattice.previous, 0.0);
        assert_eq!(lattice.other, 0.25);
    }

    #[test]
    fn step_with_zero_phase_and_zero_excite_is_silent() {
        let mut lattice = Lattice::default();
        let out = lattice.step(0.0, 0.0, 1.0, 0.0, 0.0);
        assert_eq!(out, 0.0);
        assert_eq!(lattice.real, [0.0; 3]);
        assert_eq!(lattice.imag, [0.0; 3]);
    }

    #[test]
    fn step_wrap_with_zero_excite_is_identical_to_non_wrap_step() {
        let mut wrapped = Lattice {
            real: [0.1, -0.2, 0.3],
            previous: 0.5,
            ..Lattice::default()
        };
        let mut steady = wrapped.clone();
        // Wrap from 0.5 to 0.1, but excite is zero so the impulse term must
        // be a no-op; damping and resonator state updates are unaffected.
        let out_wrapped = wrapped.step(0.1, 0.0, 1.0, 0.0, 0.0);
        let out_steady = steady.step(0.5, 0.0, 1.0, 0.0, 0.0);
        assert_eq!(out_wrapped, out_steady);
        assert_eq!(wrapped.real, steady.real);
        assert_eq!(wrapped.imag, steady.imag);
    }

    #[test]
    fn step_output_is_mean_of_resonator_reals() {
        let mut lattice = Lattice::default();
        let mut phase = 0.0;
        for _ in 0..100 {
            phase = wrap_turns(phase + 0.11);
            let out = lattice.step(phase, 0.11, 0.6, 0.7, 0.8);
            let expected = (lattice.real[0] + lattice.real[1] + lattice.real[2]) / 3.0;
            assert_eq!(out, expected);
        }
    }

    #[test]
    fn step_impulse_scales_linearly_with_excite() {
        // A wrapped phase with excite > 0 injects the impulse term; scaling
        // excite by k scales the impulse and nothing else.
        let mut full = Lattice::default();
        full.step(0.5, 0.0, 0.0, 0.0, 0.0);
        let full_out = full.step(0.1, 0.0, 0.0, 0.0, 1.0);
        let mut half = Lattice::default();
        half.step(0.5, 0.0, 0.0, 0.0, 0.0);
        let half_out = half.step(0.1, 0.0, 0.0, 0.0, 0.5);
        assert!((full_out - half_out * 2.0).abs() <= 1.0e-6);
        assert!((full.real[0] - half.real[0] * 2.0).abs() <= 1.0e-6);
        assert!((full.real[1] - half.real[1] * 2.0).abs() <= 1.0e-6);
        assert!((full.real[2] - half.real[2] * 2.0).abs() <= 1.0e-6);
    }

    #[test]
    fn step_is_deterministic_for_identical_inputs() {
        let mut a = Lattice::default();
        let mut b = Lattice::default();
        let mut phase = 0.0;
        for _ in 0..500 {
            phase = wrap_turns(phase + 0.13);
            let oa = a.step(phase, 0.13, 0.6, 0.7, 0.8);
            let ob = b.step(phase, 0.13, 0.6, 0.7, 0.8);
            assert_eq!(oa.to_bits(), ob.to_bits());
        }
        assert_eq!(a.real[0].to_bits(), b.real[0].to_bits());
        assert_eq!(a.real[1].to_bits(), b.real[1].to_bits());
        assert_eq!(a.real[2].to_bits(), b.real[2].to_bits());
        assert_eq!(a.imag[0].to_bits(), b.imag[0].to_bits());
        assert_eq!(a.imag[1].to_bits(), b.imag[1].to_bits());
        assert_eq!(a.imag[2].to_bits(), b.imag[2].to_bits());
    }

    #[test]
    fn step_outputs_stay_finite_across_swept_phases() {
        let mut lattice = Lattice::default();
        let mut phase = 0.0;
        for _ in 0..200 {
            phase = wrap_turns(phase + 0.11);
            let out = lattice.step(phase, 0.11, 0.7, 0.7, 1.0);
            assert!(out.is_finite());
            for value in lattice.real.iter().chain(lattice.imag.iter()) {
                assert!(value.is_finite());
            }
        }
    }

    #[test]
    fn oscillator_zero_w_is_pure_sine_of_phase() {
        let mut lattice = Lattice::default();
        let out = lattice.oscillator(0.25, 0.1, 1.0, 1.0, 0.0);
        assert!((out - 1.0).abs() <= 1.2e-7);
    }

    #[test]
    fn oscillator_zero_interaction_advances_secondary_by_half_inc() {
        let mut lattice = Lattice::default();
        // x = sin(other - phase) = sin(0.25 - 0.75) = -0.7071..., but
        // interaction = 0 so x does not enter the secondary phase:
        // other = wrap(0.25 + inc * 0.5) = wrap(0.25 + 0.1) = 0.35.
        lattice.oscillator(0.75, 0.2, 0.0, 0.0, 0.75);
        assert!((lattice.other - 0.35).abs() <= 1.0e-6);
    }

    #[test]
    fn oscillator_negative_huge_inc_wraps_and_stays_bounded() {
        let mut lattice = Lattice::default();
        for _ in 0..100 {
            let out = lattice.oscillator(0.3, -1.0e6, 1.0, 1.0, 1.0);
            assert!(out.is_finite() && out.abs() <= 1.0);
            assert!((0.0..1.0).contains(&lattice.other));
        }
    }

    #[test]
    fn oscillator_is_deterministic_for_identical_inputs() {
        let mut a = Lattice::default();
        let mut b = Lattice::default();
        let mut phase = 0.0;
        for _ in 0..10_000 {
            phase = wrap_turns(phase + 0.13);
            let oa = a.oscillator(phase, 0.13, 0.7, 0.3, 0.9);
            let ob = b.oscillator(phase, 0.13, 0.7, 0.3, 0.9);
            assert_eq!(oa.to_bits(), ob.to_bits());
        }
        assert_eq!(a.other.to_bits(), b.other.to_bits());
    }

    #[test]
    fn safe_bipolar_clamps_to_unit_bound() {
        assert_eq!(safe_bipolar(2.0), 1.0);
        assert_eq!(safe_bipolar(-2.0), -1.0);
        assert_eq!(safe_bipolar(0.5), 0.5);
        assert_eq!(safe_bipolar(-0.5), -0.5);
        assert_eq!(safe_bipolar(0.0), 0.0);
        assert_eq!(safe_bipolar(1.0), 1.0);
        assert_eq!(safe_bipolar(-1.0), -1.0);
    }

    #[test]
    fn safe_bipolar_non_finite_input_is_silent() {
        assert_eq!(safe_bipolar(f32::INFINITY), 0.0);
        assert_eq!(safe_bipolar(f32::NEG_INFINITY), 0.0);
        assert_eq!(safe_bipolar(f32::NAN), 0.0);
    }

    #[test]
    fn safe_bipolar_is_deterministic() {
        for value in [-3.0_f32, -1.5, -0.1, 0.0, 0.1, 1.5, 3.0] {
            assert_eq!(safe_bipolar(value), safe_bipolar(value));
        }
    }
}
