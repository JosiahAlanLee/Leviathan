// SPDX-License-Identifier: BSD-3-Clause
// Original clean-room ensemble voice.
//
// Assembled from first principles only: three detuned oscillators whose spread
// is swept by a slow chorus LFO, a selectable waveform, a lowpass and a
// saturating output stage. No code or data is derived from any Machinemodule,
// Monomodule, VCV Rack, HydraPy or Elektron source; see CLEANROOM.md.
use crate::voice::{approach, choice, phase_step, pulse, saw, sine, triangle, rate_g, StateVariable};
use crate::{fast_tanh, wrap_turns};
use leviathan_core::SOUND_PARAMS;

const VOICES: usize = 3;
const OFFSETS: [f32; VOICES] = [-1.0, 0.0, 1.0];

#[derive(Clone, Debug, Default)]
pub(super) struct Voice {
    phases: [f32; VOICES],
    lfo_phase: f32,
    gate_env: f32,
    velocity: f32,
    lowpass: StateVariable,
}

const _: () = assert!(core::mem::size_of::<Voice>() <= 128);

impl Voice {
    #[inline]
    pub(super) fn step(
        &mut self,
        hz: f32,
        sample_rate: f32,
        gate: bool,
        trigger: Option<f32>,
        params: &[f32; SOUND_PARAMS],
        _rng: &mut u32,
    ) -> f32 {
        let unit = |v: f32| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
        let [wave, spread, rate, depth, decay, tone, bright, drive] = [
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
        let hz = if hz.is_finite() { hz.clamp(1.0, 20_000.0) } else { 220.0 };
        if let Some(velocity) = trigger {
            let velocity = unit(velocity);
            self.velocity = velocity;
            self.gate_env = velocity;
            self.lfo_phase = 0.0;
            self.phases.fill(0.0);
        }
        if self.velocity == 0.0 {
            return 0.0;
        }
        let envelope_seconds = if gate { 0.004 } else { 0.06 + 0.9 * decay };
        self.gate_env = approach(
            self.gate_env,
            if gate { self.velocity } else { 0.0 },
            envelope_seconds,
            sr,
        );
        if self.gate_env <= 1e-6 && !gate {
            self.gate_env = 0.0;
            return 0.0;
        }

        let lfo_step = phase_step(0.1 + 6.0 * rate, sr);
        self.lfo_phase = wrap_turns(self.lfo_phase + lfo_step);
        let lfo = sine(self.lfo_phase);
        let detune = (0.5 + 15.0 * spread) * (1.0 + 0.6 * depth * lfo);
        let wave_choice = choice(wave, 4);
        let mut sum = 0.0_f32;
        for (phase, offset) in self.phases.iter_mut().zip(OFFSETS) {
            let step = phase_step(hz * (1.0 + offset * 0.002 * detune), sr);
            *phase = wrap_turns(*phase + step);
            let sample = match wave_choice {
                0 => sine(*phase),
                1 => triangle(*phase, step),
                2 => saw(*phase, step),
                _ => pulse(*phase, step, 0.5),
            };
            sum += sample;
        }
        let mixed = sum / VOICES as f32;
        let filtered = self.lowpass.step(
            mixed,
            rate_g(0.05 + 0.85 * tone * tone, sr),
            0.7,
            0.0,
        ).low;
        let output = (1.0 - 0.5 * bright) * filtered + 0.5 * bright * mixed;
        fast_tanh(output * (1.0 + 5.0 * drive) * self.gate_env).clamp(-1.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MachineKind;

    #[test]
    fn held_note_is_audible_bounded_and_deterministic() {
        let params = MachineKind::Ensemble.spec().default_params();
        let run = || {
            let mut voice = Voice::default();
            let mut rng = 77;
            core::array::from_fn::<_, 2048, _>(|i| {
                voice.step(220.0, 48_000.0, true, (i == 0).then_some(0.7), &params, &mut rng)
            })
        };
        let first = run();
        let second = run();
        assert_eq!(first, second);
        assert!(first.iter().all(|sample| (-1.0..=1.0).contains(sample)));
        assert!(first.iter().any(|sample| sample.abs() > 0.1));
    }

    #[test]
    fn zero_velocity_trigger_is_silent() {
        let params = MachineKind::Ensemble.spec().default_params();
        let mut voice = Voice::default();
        let mut rng = 1;
        for i in 0..64 {
            assert_eq!(voice.step(220.0, 48_000.0, true, (i == 0).then_some(0.0), &params, &mut rng), 0.0);
        }
    }

    #[test]
    fn release_fades_to_silence() {
        let mut params = MachineKind::Ensemble.spec().default_params();
        params[4] = 0.0; // shortest release
        let mut voice = Voice::default();
        let mut rng = 3;
        let mut peak = 0.0_f32;
        let mut last = 0.0_f32;
        for i in 0..20_000 {
            let gate = i < 100;
            last = voice.step(220.0, 48_000.0, gate, (i == 0).then_some(0.7), &params, &mut rng);
            if i < 100 {
                peak = peak.max(last.abs());
            }
        }
        assert!(peak > 0.1, "held note should be audible, peak {peak}");
        assert!(last.abs() < 1e-3, "release should fade, got {last}");
    }

    #[test]
    fn spread_changes_the_wave() {
        let base = MachineKind::Ensemble.spec().default_params();
        let render = |spread: f32| {
            let mut params = base;
            params[1] = spread;
            let mut voice = Voice::default();
            let mut rng = 8;
            (0..512)
                .map(|i| voice.step(220.0, 48_000.0, true, (i == 0).then_some(0.7), &params, &mut rng))
                .fold(0.0_f32, |acc, s| acc + s)
        };
        assert!(render(0.0) != render(1.0));
    }

    #[test]
    fn non_finite_inputs_stay_finite() {
        let mut voice = Voice::default();
        let mut rng = 7;
        let nan_params = [f32::NAN; SOUND_PARAMS];
        let s = voice.step(f32::NAN, f32::INFINITY, true, Some(f32::NAN), &nan_params, &mut rng);
        assert!(s.is_finite());
    }
}
