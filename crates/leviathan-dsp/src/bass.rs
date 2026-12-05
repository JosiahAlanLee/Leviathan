// SPDX-License-Identifier: BSD-3-Clause
// Original clean-room bass voice.
//
// Assembled from first principles only: a selectable-waveform oscillator with a
// detuned twin and a sub octave, through a resonant lowpass whose cutoff is
// swept by a punch envelope, then a saturating output stage. No code or data is
// derived from any Machinemodule, Monomodule, VCV Rack, HydraPy or Elektron
// source; see CLEANROOM.md.
use crate::voice::{approach, choice, phase_step, pulse, saw, sine, triangle, rate_g, StateVariable};
use crate::{fast_tanh, wrap_turns};
use leviathan_core::SOUND_PARAMS;

#[derive(Clone, Debug, Default)]
pub(super) struct Voice {
    phase: f32,
    detune_phase: f32,
    sub_phase: f32,
    gate_env: f32,
    filter_env: f32,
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
        let [wave, decay, cutoff, resonance, punch, drive, sub_mix, detune] = [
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
        let hz = if hz.is_finite() { hz.clamp(1.0, 20_000.0) } else { 55.0 };
        if let Some(velocity) = trigger {
            let velocity = unit(velocity);
            self.velocity = velocity;
            self.gate_env = velocity;
            self.filter_env = if velocity > 0.0 { 1.0 } else { 0.0 };
            self.phase = 0.0;
            self.detune_phase = 0.0;
            self.sub_phase = 0.0;
        }
        if self.velocity == 0.0 {
            return 0.0;
        }
        let envelope_seconds = if gate { 0.003 } else { 0.05 + 0.4 * decay };
        self.gate_env = approach(
            self.gate_env,
            if gate { self.velocity } else { 0.0 },
            envelope_seconds,
            sr,
        );
        self.filter_env = approach(self.filter_env, 0.0, 0.01 + 0.4 * decay, sr);
        if self.filter_env <= 1e-6 {
            self.filter_env = 0.0;
        }
        if self.gate_env <= 1e-6 && !gate {
            self.gate_env = 0.0;
            return 0.0;
        }

        let main_step = phase_step(hz, sr);
        let detune_step = phase_step(hz * (1.0 + 0.02 * detune), sr);
        self.phase = wrap_turns(self.phase + main_step);
        self.detune_phase = wrap_turns(self.detune_phase + detune_step);
        self.sub_phase = wrap_turns(self.sub_phase + main_step * 0.5);
        let oscillator = |phase: f32, step: f32| match choice(wave, 4) {
            0 => sine(phase),
            1 => triangle(phase, step),
            2 => saw(phase, step),
            _ => pulse(phase, step, 0.5),
        };
        let main = oscillator(self.phase, main_step);
        let detuned = oscillator(self.detune_phase, detune_step);
        let sub = sine(self.sub_phase);
        let mixed = (0.72 * main + 0.28 * detuned) * (1.0 - sub_mix) + sub * sub_mix;

        let cutoff = 0.03 + 0.9 * (cutoff + punch * self.filter_env).clamp(0.0, 1.0);
        let g = rate_g(cutoff, sr);
        let damping = 1.3 - 1.1 * resonance;
        let filtered = self.lowpass.step(mixed, g, damping, 0.0).low;
        fast_tanh(filtered * self.gate_env * (0.7 + 2.6 * drive)).clamp(-1.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MachineKind;

    #[test]
    fn held_note_is_audible_bounded_and_deterministic() {
        let params = MachineKind::Bass.spec().default_params();
        let run = || {
            let mut voice = Voice::default();
            let mut rng = 55;
            core::array::from_fn::<_, 2048, _>(|i| {
                voice.step(55.0, 48_000.0, true, (i == 0).then_some(0.8), &params, &mut rng)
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
        let params = MachineKind::Bass.spec().default_params();
        let mut voice = Voice::default();
        let mut rng = 1;
        for i in 0..64 {
            assert_eq!(voice.step(55.0, 48_000.0, true, (i == 0).then_some(0.0), &params, &mut rng), 0.0);
        }
    }

    #[test]
    fn release_fades_to_silence() {
        let mut params = MachineKind::Bass.spec().default_params();
        params[1] = 0.0; // shortest release
        let mut voice = Voice::default();
        let mut rng = 3;
        let mut peak = 0.0_f32;
        let mut last = 0.0_f32;
        for i in 0..20_000 {
            let gate = i < 100;
            last = voice.step(55.0, 48_000.0, gate, (i == 0).then_some(0.8), &params, &mut rng);
            if i < 100 {
                peak = peak.max(last.abs());
            }
        }
        assert!(peak > 0.1, "held note should be audible, peak {peak}");
        assert!(last.abs() < 1e-3, "release should fade, got {last}");
    }

    #[test]
    fn sub_oscillator_is_dc_balanced_and_nan_inputs_stay_finite() {
        let mut params = MachineKind::Bass.spec().default_params();
        params[6] = 1.0; // pure sub
        params[2] = 1.0; // open filter
        params[3] = 0.0;
        params[5] = 0.0;
        let mut voice = Voice::default();
        let mut rng = 1;
        // 100 Hz fundamental => 50 Hz sub => 960 samples per full sub cycle at 48 kHz.
        let mut sum = 0.0_f32;
        for i in 0..1920 {
            let s = voice.step(100.0, 48_000.0, true, (i == 0).then_some(0.8), &params, &mut rng);
            if i >= 960 {
                sum += s;
            }
        }
        assert!((sum / 960.0).abs() < 0.05, "sub should be bipolar without DC rectifying");

        let nan_params = [f32::NAN; SOUND_PARAMS];
        let s = voice.step(f32::NAN, f32::INFINITY, true, Some(f32::NAN), &nan_params, &mut rng);
        assert!(s.is_finite());
    }
}
