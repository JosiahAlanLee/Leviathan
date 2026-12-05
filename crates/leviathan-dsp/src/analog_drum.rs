// SPDX-License-Identifier: BSD-3-Clause
// Original clean-room analog drum voice.
//
// Assembled from first principles only: a pitch-swept two-shape oscillator, a
// noise membrane, a transient click, and a saturating output stage. No code or
// data is derived from any Machinemodule, Monomodule, VCV Rack, HydraPy or
// Elektron source; see CLEANROOM.md.
use crate::voice::{approach, noise, phase_step, sine, triangle, rate_g, StateVariable};
use crate::{fast_tanh, wrap_turns};
use leviathan_core::SOUND_PARAMS;

#[derive(Clone, Debug, Default)]
pub(super) struct Voice {
    phase: f32,
    velocity: f32,
    body: f32,
    membrane: f32,
    click: f32,
    sweep: f32,
    lowpass: StateVariable,
    bandpass: StateVariable,
}

const _: () = assert!(core::mem::size_of::<Voice>() <= 128);

impl Voice {
    #[inline]
    pub(super) fn step(
        &mut self,
        hz: f32,
        sample_rate: f32,
        trigger: Option<f32>,
        params: &[f32; SOUND_PARAMS],
        rng: &mut u32,
    ) -> f32 {
        let unit = |v: f32| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
        let [tune, sweep_depth, decay, noise_mix, drive, tone, punch, body_mix] = [
            unit(params[0]),
            unit(params[1]),
            unit(params[2]),
            unit(params[3]),
            unit(params[4]),
            unit(params[5]),
            unit(params[6]),
            unit(params[7]),
        ];
        let sr = if sample_rate.is_finite() && sample_rate > 1_000.0 {
            sample_rate
        } else {
            48_000.0
        };
        let hz = if hz.is_finite() { hz.clamp(1.0, 20_000.0) } else { 120.0 };
        if let Some(velocity) = trigger {
            let velocity = unit(velocity);
            self.velocity = velocity;
            self.body = velocity;
            self.membrane = velocity;
            self.click = velocity;
            self.sweep = if velocity > 0.0 { 1.0 } else { 0.0 };
            self.phase = 0.0;
        }
        if self.body == 0.0 && self.membrane == 0.0 && self.click == 0.0 {
            return 0.0;
        }
        let base_hz = (hz * (0.25 + 2.0 * tune)).clamp(24.0, 6000.0);
        let swept_hz = base_hz * (1.0 + 5.0 * sweep_depth * self.sweep);
        let step = phase_step(swept_hz, sr);
        self.phase = wrap_turns(self.phase + step);
        self.sweep = approach(self.sweep, 0.0, 0.006 + 0.03 * decay, sr);
        if self.sweep <= 1e-6 {
            self.sweep = 0.0;
        }
        let oscillator = (1.0 - body_mix) * sine(self.phase) + body_mix * triangle(self.phase, step);
        let body = self.lowpass.step(
            oscillator,
            rate_g(0.03 + 0.85 * tone * tone, sr),
            0.55,
            0.0,
        ).low;
        let membrane = self.bandpass.step(
            noise(rng),
            rate_g(0.06 + 0.7 * noise_mix, sr),
            0.8,
            0.0,
        ).band;
        let click = noise(rng) * self.click * (0.3 + 0.7 * punch);
        self.body = approach(self.body, 0.0, 0.02 + 0.45 * decay, sr);
        self.membrane = approach(self.membrane, 0.0, 0.012 + 0.3 * decay, sr);
        self.click = approach(self.click, 0.0, 0.0012, sr);
        if self.body <= 1e-6 {
            self.body = 0.0;
        }
        if self.membrane <= 1e-6 {
            self.membrane = 0.0;
        }
        if self.click <= 1e-6 {
            self.click = 0.0;
        }
        let raw = body * self.body + 1.25 * noise_mix * membrane * self.membrane + click;
        fast_tanh(raw * (1.0 + 5.0 * drive)).clamp(-1.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MachineKind;

    #[test]
    fn hit_is_audible_bounded_and_deterministic() {
        let params = MachineKind::AnalogDrum.spec().default_params();
        let run = || {
            let mut voice = Voice::default();
            let mut rng = 12_345;
            core::array::from_fn::<_, 2048, _>(|i| {
                voice.step(120.0, 48_000.0, (i == 0).then_some(0.8), &params, &mut rng)
            })
        };
        let first = run();
        let second = run();
        assert_eq!(first, second);
        assert!(first.iter().all(|sample| (-1.0..=1.0).contains(sample)));
        assert!(first.iter().any(|sample| sample.abs() > 0.2));
    }

    #[test]
    fn zero_velocity_trigger_is_silent() {
        let params = MachineKind::AnalogDrum.spec().default_params();
        let mut voice = Voice::default();
        let mut rng = 1;
        for i in 0..64 {
            assert_eq!(voice.step(120.0, 48_000.0, (i == 0).then_some(0.0), &params, &mut rng), 0.0);
        }
    }

    #[test]
    fn drive_raises_the_peak_level() {
        let mut params = MachineKind::AnalogDrum.spec().default_params();
        let peak = |params: &[f32; SOUND_PARAMS]| {
            let mut voice = Voice::default();
            let mut rng = 9;
            (0..512)
                .map(|i| voice.step(120.0, 48_000.0, (i == 0).then_some(0.8), params, &mut rng).abs())
                .fold(0.0_f32, f32::max)
        };
        params[4] = 0.0;
        let clean = peak(&params);
        params[4] = 1.0;
        let driven = peak(&params);
        assert!(driven > clean, "drive {driven} should exceed clean {clean}");
    }

    #[test]
    fn decay_reaches_exact_zero_and_nan_inputs_stay_bounded() {
        let mut params = MachineKind::AnalogDrum.spec().default_params();
        params[2] = 0.0;
        let mut voice = Voice::default();
        let mut rng = 5;
        let mut last = 1.0_f32;
        for i in 0..24_000 {
            last = voice.step(110.0, 48_000.0, (i == 0).then_some(0.9), &params, &mut rng);
        }
        assert_eq!(last, 0.0, "finished drum should settle to exact zero");

        let bad_params = [f32::NAN; SOUND_PARAMS];
        for i in 0..128 {
            let s = voice.step(f32::NAN, f32::NAN, (i == 0).then_some(f32::NAN), &bad_params, &mut rng);
            assert!(s.is_finite() && (-1.0..=1.0).contains(&s), "bad sample {s}");
        }
    }

    fn run_voice(hz: f32, sample_rate: f32, velocity: f32, params: &[f32; SOUND_PARAMS], rng_seed: u32, steps: usize) -> Vec<f32> {
        let mut voice = Voice::default();
        let mut rng = rng_seed;
        (0..steps)
            .map(|i| voice.step(hz, sample_rate, (i == 0).then_some(velocity), params, &mut rng))
            .collect()
    }

    #[test]
    fn untriggered_voice_is_silent() {
        let params = MachineKind::AnalogDrum.spec().default_params();
        let mut voice = Voice::default();
        let mut rng = 7;
        for _ in 0..128 {
            assert_eq!(voice.step(120.0, 48_000.0, None, &params, &mut rng), 0.0);
        }
    }

    #[test]
    fn retrigger_restarts_finished_drum() {
        let params = MachineKind::AnalogDrum.spec().default_params();
        let mut voice = Voice::default();
        let mut rng = 11;
        for _ in 0..24_000 {
            voice.step(110.0, 48_000.0, None, &params, &mut rng);
        }
        let settled = voice.step(110.0, 48_000.0, None, &params, &mut rng);
        assert_eq!(settled, 0.0, "drum should settle before re-trigger");
        let retriggered = voice.step(110.0, 48_000.0, Some(0.9), &params, &mut rng);
        assert!(retriggered.abs() > 0.0, "re-trigger should re-fire the voice");
    }

    #[test]
    fn non_finite_hz_falls_back_to_default() {
        let params = MachineKind::AnalogDrum.spec().default_params();
        for hz in [f32::INFINITY, f32::NEG_INFINITY, f32::NAN] {
            let default_run = run_voice(120.0, 48_000.0, 0.8, &params, 3, 128);
            let fallback_run = run_voice(hz, 48_000.0, 0.8, &params, 3, 128);
            assert_eq!(fallback_run, default_run, "hz {hz} should match 120.0");
        }
    }

    #[test]
    fn out_of_range_hz_is_clamped_not_panic() {
        let params = MachineKind::AnalogDrum.spec().default_params();
        let high = run_voice(1.0e9, 48_000.0, 0.8, &params, 3, 128);
        let high_clamped = run_voice(20_000.0, 48_000.0, 0.8, &params, 3, 128);
        let low = run_voice(-1.0e9, 48_000.0, 0.8, &params, 3, 128);
        let low_clamped = run_voice(1.0, 48_000.0, 0.8, &params, 3, 128);
        assert_eq!(high, high_clamped);
        assert_eq!(low, low_clamped);
    }

    #[test]
    fn invalid_sample_rate_falls_back_to_48k() {
        let params = MachineKind::AnalogDrum.spec().default_params();
        let reference = run_voice(120.0, 48_000.0, 0.8, &params, 4, 128);
        for rate in [0.0, -1.0, 999.0, 1_000.0, f32::NAN, f32::INFINITY] {
            let run = run_voice(120.0, rate, 0.8, &params, 4, 128);
            assert_eq!(run, reference, "sample_rate {rate} should match 48_000.0");
        }
    }

    #[test]
    fn out_of_range_velocity_is_clamped() {
        let params = MachineKind::AnalogDrum.spec().default_params();
        let max = run_voice(120.0, 48_000.0, 1.0, &params, 5, 128);
        let over = run_voice(120.0, 48_000.0, 5.0, &params, 5, 128);
        let neg = run_voice(120.0, 48_000.0, -2.0, &params, 5, 128);
        let zero = run_voice(120.0, 48_000.0, 0.0, &params, 5, 128);
        assert_eq!(over, max);
        assert_eq!(neg, zero);
    }

    #[test]
    fn out_of_range_params_are_clamped() {
        let mut params = MachineKind::AnalogDrum.spec().default_params();
        let clamped_max = [1.0_f32; SOUND_PARAMS];
        let clamped_min = [0.0_f32; SOUND_PARAMS];
        for p in params.iter_mut() { *p = 5.0; }
        let run_high = run_voice(120.0, 48_000.0, 0.8, &params, 6, 128);
        assert_eq!(run_high, run_voice(120.0, 48_000.0, 0.8, &clamped_max, 6, 128));
        for p in params.iter_mut() { *p = -3.0; }
        let run_low = run_voice(120.0, 48_000.0, 0.8, &params, 6, 128);
        assert_eq!(run_low, run_voice(120.0, 48_000.0, 0.8, &clamped_min, 6, 128));
    }

    #[test]
    fn non_finite_params_are_treated_as_zero() {
        let params = [0.0_f32; SOUND_PARAMS];
        let mut bad = params;
        for p in bad.iter_mut() { *p = f32::NAN; }
        let clean = run_voice(120.0, 48_000.0, 0.8, &params, 7, 128);
        let dirty = run_voice(120.0, 48_000.0, 0.8, &bad, 7, 128);
        assert_eq!(dirty, clean);
    }

    #[test]
    fn extreme_params_stay_bounded_and_finite() {
        for v in [0.0_f32, 1.0] {
            let params = [v; SOUND_PARAMS];
            let run = run_voice(120.0, 48_000.0, 0.8, &params, 8, 2048);
            assert!(run.iter().all(|s| s.is_finite() && (-1.0..=1.0).contains(s)));
        }
        let ones = [1.0_f32; SOUND_PARAMS];
        let run = run_voice(120.0, 48_000.0, 0.8, &ones, 8, 2048);
        assert!(run.iter().any(|s| s.abs() > 0.2));
    }

    #[test]
    fn deterministic_across_fresh_voices() {
        let params = MachineKind::AnalogDrum.spec().default_params();
        let a = run_voice(96.0, 44_100.0, 0.7, &params, 99, 512);
        let b = run_voice(96.0, 44_100.0, 0.7, &params, 99, 512);
        assert_eq!(a, b);
    }
}
