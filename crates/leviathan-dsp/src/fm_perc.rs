// SPDX-License-Identifier: BSD-3-Clause
// Original clean-room FM percussion voice.
//
// Assembled from first principles only: a two-operator phase-modulation drum
// whose carrier pitch and modulation index fall with separate envelopes, plus a
// noise click and a saturating output stage. No code or data is derived from any
// Machinemodule, Monomodule, VCV Rack, HydraPy or Elektron source; see
// CLEANROOM.md.
use crate::voice::{approach, noise, phase_step, sine, rate_g, StateVariable};
use crate::{fast_tanh, wrap_turns};
use leviathan_core::SOUND_PARAMS;

#[derive(Clone, Debug, Default)]
pub(super) struct Voice {
    carrier_phase: f32,
    modulator_phase: f32,
    body: f32,
    noise_env: f32,
    click: f32,
    index_env: f32,
    pitch_env: f32,
    lowpass: StateVariable,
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
        let [tune, ratio, index, decay, noise_mix, tone, punch, drive] = [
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
        let hz = if hz.is_finite() { hz.clamp(1.0, 20_000.0) } else { 160.0 };
        if let Some(velocity) = trigger {
            let velocity = unit(velocity);
            self.carrier_phase = 0.0;
            self.modulator_phase = 0.0;
            self.body = velocity;
            self.noise_env = velocity;
            self.click = velocity;
            self.index_env = velocity;
            self.pitch_env = if velocity > 0.0 { 1.0 } else { 0.0 };
        }
        if self.body == 0.0 && self.noise_env == 0.0 && self.click == 0.0 {
            return 0.0;
        }
        let base_hz = (hz * (0.5 + 2.0 * tune)).clamp(20.0, 9000.0);
        let ratio_hz = base_hz * (0.25 + 8.0 * ratio);
        let swept = base_hz * (1.0 + 6.0 * punch * self.pitch_env);
        let carrier_step = phase_step(swept, sr);
        let modulator_step = phase_step(ratio_hz, sr);
        self.carrier_phase = wrap_turns(self.carrier_phase + carrier_step);
        self.modulator_phase = wrap_turns(self.modulator_phase + modulator_step);
        let modulation = sine(self.modulator_phase) * self.index_env * (0.5 + 5.0 * index);
        let carrier = sine(self.carrier_phase + modulation);
        let body = self.lowpass.step(
            carrier,
            rate_g(0.03 + 0.9 * tone * tone, sr),
            0.6,
            0.0,
        ).low;
        let click = noise(rng) * self.click * punch;
        let membrane = noise(rng) * self.noise_env * noise_mix;
        self.body = approach(self.body, 0.0, 0.015 + 0.4 * decay, sr);
        self.index_env = approach(self.index_env, 0.0, 0.004 + 0.12 * decay, sr);
        self.noise_env = approach(self.noise_env, 0.0, 0.01 + 0.25 * decay, sr);
        self.click = approach(self.click, 0.0, 0.0012, sr);
        self.pitch_env = approach(self.pitch_env, 0.0, 0.006 + 0.05 * decay, sr);
        for env in [
            &mut self.body,
            &mut self.index_env,
            &mut self.noise_env,
            &mut self.click,
            &mut self.pitch_env,
        ] {
            if *env <= 1e-6 {
                *env = 0.0;
            }
        }
        let raw = body * self.body + click + 0.8 * membrane;
        fast_tanh(raw * (1.0 + 5.0 * drive)).clamp(-1.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MachineKind;

    #[test]
    fn hit_is_audible_bounded_and_deterministic() {
        let params = MachineKind::FmPercussion.spec().default_params();
        let run = || {
            let mut voice = Voice::default();
            let mut rng = 21;
            core::array::from_fn::<_, 2048, _>(|i| {
                voice.step(160.0, 48_000.0, (i == 0).then_some(0.8), &params, &mut rng)
            })
        };
        let first = run();
        let second = run();
        assert_eq!(first, second);
        assert!(first.iter().all(|sample| (-1.0..=1.0).contains(sample)));
        assert!(first.iter().any(|sample| sample.abs() > 0.15));
    }

    #[test]
    fn punch_controls_click_and_pitch_glide() {
        let hit = |punch, mut rng| {
            let mut params = MachineKind::FmPercussion.spec().default_params();
            params[4] = 0.0; // Isolate the transient click from the noise body.
            params[6] = punch;
            let mut voice = Voice::default();
            let first = voice.step(160.0, 48_000.0, Some(0.8), &params, &mut rng);
            (first, voice.carrier_phase)
        };
        let (quiet, base_phase) = hit(0.0, 1);
        assert_eq!(quiet, hit(0.0, 987_123).0);
        assert_ne!(hit(0.5, 1).0, hit(0.5, 987_123).0);
        assert!((hit(0.5, 1).1 / base_phase - 4.0).abs() < 1e-6);
        assert!((hit(1.0, 1).1 / base_phase - 7.0).abs() < 1e-6);
    }

    #[test]
    fn zero_velocity_trigger_is_silent() {
        let params = MachineKind::FmPercussion.spec().default_params();
        let mut voice = Voice::default();
        let mut rng = 1;
        for i in 0..64 {
            assert_eq!(voice.step(160.0, 48_000.0, (i == 0).then_some(0.0), &params, &mut rng), 0.0);
        }
    }

    #[test]
    fn ratio_changes_the_wave() {
        let base = MachineKind::FmPercussion.spec().default_params();
        let render = |ratio: f32| {
            let mut params = base;
            params[1] = ratio;
            let mut voice = Voice::default();
            let mut rng = 4;
            (0..512)
                .map(|i| voice.step(160.0, 48_000.0, (i == 0).then_some(0.8), &params, &mut rng))
                .fold(0.0_f32, |acc, s| acc + s)
        };
        assert!(render(0.1) != render(0.9));
    }

    #[test]
    fn non_finite_inputs_stay_finite() {
        let mut voice = Voice::default();
        let mut rng = 7;
        let nan_params = [f32::NAN; SOUND_PARAMS];
        let s = voice.step(f32::NAN, f32::INFINITY, Some(f32::NAN), &nan_params, &mut rng);
        assert!(s.is_finite());
    }

    #[test]
    fn silent_when_never_triggered() {
        let params = MachineKind::FmPercussion.spec().default_params();
        let mut voice = Voice::default();
        let mut rng = 11;
        for _ in 0..256 {
            assert_eq!(voice.step(160.0, 48_000.0, None, &params, &mut rng), 0.0);
        }
    }

    #[test]
    fn negative_velocity_trigger_is_silent() {
        let params = MachineKind::FmPercussion.spec().default_params();
        let mut voice = Voice::default();
        let mut rng = 13;
        for i in 0..64 {
            assert_eq!(
                voice.step(160.0, 48_000.0, (i == 0).then_some(-1.0), &params, &mut rng),
                0.0
            );
        }
    }

    #[test]
    fn out_of_range_params_stay_finite_and_bounded() {
        let params = [2.0_f32, -1.0, 5.0, -3.0, 1.5, 0.0, 2.0, -0.5];
        let mut voice = Voice::default();
        let mut rng = 17;
        for i in 0..256 {
            let s = voice.step(160.0, 48_000.0, (i == 0).then_some(1.0), &params, &mut rng);
            assert!(s.is_finite());
            assert!(s.abs() <= 1.0);
        }
    }

    #[test]
    fn maximum_params_keep_output_bounded() {
        let params = [1.0_f32; SOUND_PARAMS];
        let mut voice = Voice::default();
        let mut rng = 19;
        for i in 0..1024 {
            let s = voice.step(160.0, 48_000.0, (i == 0).then_some(1.0), &params, &mut rng);
            assert!(s.is_finite());
            assert!(s.abs() <= 1.0);
        }
    }

    #[test]
    fn zero_sample_rate_falls_back_to_48000() {
        let params = MachineKind::FmPercussion.spec().default_params();
        let run = |sr: f32| {
            let mut voice = Voice::default();
            let mut rng = 23;
            (0..128)
                .map(|i| voice.step(160.0, sr, (i == 0).then_some(0.8), &params, &mut rng))
                .collect::<Vec<f32>>()
        };
        assert_eq!(run(0.0), run(48_000.0));
    }

    #[test]
    fn extreme_hz_values_stay_finite_and_bounded() {
        let params = MachineKind::FmPercussion.spec().default_params();
        for hz in [-1.0_f32, 0.0, 0.001, 0.5, 1.0, 10000.0, 1e9] {
            let mut voice = Voice::default();
            let mut rng = 29;
            for i in 0..64 {
                let s = voice.step(hz, 48_000.0, (i == 0).then_some(0.9), &params, &mut rng);
                assert!(s.is_finite(), "hz={hz}");
                assert!(s.abs() <= 1.0, "hz={hz}");
            }
        }
    }

    #[test]
    fn envelope_decays_to_silence() {
        let params = MachineKind::FmPercussion.spec().default_params();
        let mut voice = Voice::default();
        let mut rng = 31;
        let mut peak = 0.0_f32;
        let mut last = 0.0_f32;
        for i in 0..200_000 {
            last = voice.step(160.0, 48_000.0, (i == 0).then_some(1.0), &params, &mut rng);
            peak = peak.max(last.abs());
        }
        assert!(peak > 0.1);
        assert!(last.abs() < 1e-3);
    }

    #[test]
    fn retrigger_is_audible_after_full_decay() {
        let params = MachineKind::FmPercussion.spec().default_params();
        let mut voice = Voice::default();
        let mut rng = 37;
        // Trigger and let the envelopes decay to silence.
        let _ = voice.step(160.0, 48_000.0, Some(1.0), &params, &mut rng);
        for _ in 0..200_000 {
            voice.step(160.0, 48_000.0, None, &params, &mut rng);
        }
        assert_eq!(voice.step(160.0, 48_000.0, None, &params, &mut rng), 0.0);
        // A fresh trigger re-arms the voice and produces audible output.
        let s = voice.step(160.0, 48_000.0, Some(1.0), &params, &mut rng);
        assert!(s.abs() > 0.1);
    }
}
