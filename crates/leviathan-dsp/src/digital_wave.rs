// SPDX-License-Identifier: BSD-3-Clause
// Original clean-room digital wave voice.
//
// Assembled from first principles only: two phase-distorted oscillators whose
// waveform, bit depth and sample-hold are stepped down to give a crunchy
// digital timbre, then a lowpass and a saturating output stage. No code or data
// is derived from any Machinemodule, Monomodule, VCV Rack, HydraPy or Elektron
// source; see CLEANROOM.md.
use crate::voice::{approach, choice, phase_step, pulse, saw, sine, triangle, rate_g, StateVariable};
use crate::{fast_tanh, wrap_turns};
use leviathan_core::SOUND_PARAMS;

#[derive(Clone, Debug, Default)]
pub(super) struct Voice {
    phase: f32,
    side_phase: f32,
    gate_env: f32,
    velocity: f32,
    held: f32,
    hold_remaining: u32,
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
        let [wave, fold, bits, down, decay, tone, detune, drive] = [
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
        let hz = if hz.is_finite() { hz.clamp(1.0, 20_000.0) } else { 0.0 };
        if let Some(velocity) = trigger {
            let velocity = unit(velocity);
            self.phase = 0.0;
            self.side_phase = 0.0;
            self.held = 0.0;
            self.hold_remaining = 0;
            self.velocity = velocity;
            self.gate_env = velocity;
        }
        if self.velocity == 0.0 {
            return 0.0;
        }
        let envelope_seconds = if gate { 0.0015 } else { 0.04 + 0.9 * decay };
        self.gate_env = approach(
            self.gate_env,
            if gate { self.velocity } else { 0.0 },
            envelope_seconds,
            sr,
        );
        if self.gate_env <= 1e-6 && !gate {
            self.gate_env = 0.0;
            self.velocity = 0.0;
            return 0.0;
        }

        let main_step = phase_step(hz, sr);
        let side_step = phase_step(hz * (1.0 + 0.25 * detune), sr);
        self.phase = wrap_turns(self.phase + main_step);
        self.side_phase = wrap_turns(self.side_phase + side_step);

        let distort = |phase: f32| wrap_turns(phase + 0.6 * fold * sine(phase));
        let oscillator = |phase: f32, step: f32| match choice(wave, 4) {
            0 => sine(phase),
            1 => triangle(phase, step),
            2 => saw(phase, step),
            _ => pulse(phase, step, 0.5),
        };
        let mixed = (oscillator(distort(self.phase), main_step)
            + 0.6 * oscillator(distort(self.side_phase), side_step))
            .clamp(-1.0, 1.0);

        let bits_u = ((3.0 + 9.0 * bits) as u32).clamp(3, 12);
        let steps = (1u32 << bits_u) - 1;
        let scaled = ((mixed + 1.0) * 0.5 * steps as f32).clamp(0.0, steps as f32);
        let quantized = ((scaled + 0.5) as u32) as f32;
        let crushed = (quantized / steps as f32) * 2.0 - 1.0;

        let hold_len = 1 + (down * 63.0) as u32;
        if self.hold_remaining == 0 {
            self.hold_remaining = hold_len;
            self.held = crushed;
        }
        self.hold_remaining = self.hold_remaining.saturating_sub(1);

        let filtered = self.lowpass.step(
            self.held,
            rate_g(0.03 + 0.85 * tone * tone, sr),
            0.9,
            0.0,
        ).low;
        fast_tanh(filtered * (1.0 + 6.0 * drive) * self.gate_env).clamp(-1.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MachineKind;

    #[test]
    fn held_note_is_audible_bounded_and_deterministic() {
        let params = MachineKind::DigitalWave.spec().default_params();
        let run = || {
            let mut voice = Voice::default();
            let mut rng = 42;
            core::array::from_fn::<_, 2048, _>(|i| {
                voice.step(220.0, 48_000.0, true, (i == 0).then_some(0.8), &params, &mut rng)
            })
        };
        let first = run();
        let second = run();
        assert_eq!(first, second);
        assert!(first.iter().all(|sample| (-1.0..=1.0).contains(sample)));
        assert!(first.iter().any(|sample| sample.abs() > 0.15));
    }

    #[test]
    fn zero_velocity_trigger_is_silent() {
        let params = MachineKind::DigitalWave.spec().default_params();
        let mut voice = Voice::default();
        let mut rng = 1;
        for i in 0..64 {
            assert_eq!(voice.step(220.0, 48_000.0, true, (i == 0).then_some(0.0), &params, &mut rng), 0.0);
        }
    }

    #[test]
    fn release_fades_to_silence() {
        let mut params = MachineKind::DigitalWave.spec().default_params();
        params[4] = 0.0; // shortest release
        let mut voice = Voice::default();
        let mut rng = 3;
        let mut peak = 0.0_f32;
        let mut last = 0.0_f32;
        for i in 0..20_000 {
            let gate = i < 100;
            last = voice.step(220.0, 48_000.0, gate, (i == 0).then_some(0.8), &params, &mut rng);
            if i < 100 {
                peak = peak.max(last.abs());
            }
        }
        assert!(peak > 0.15, "held note should be audible, peak {peak}");
        assert!(last.abs() < 1e-3, "release should fade, got {last}");
    }

    #[test]
    fn bit_depth_reduction_changes_the_wave() {
        let params = MachineKind::DigitalWave.spec().default_params();
        let mut high = params;
        let mut low = params;
        high[2] = 1.0;
        low[2] = 0.0;
        let render = |params: &[f32; SOUND_PARAMS]| {
            let mut voice = Voice::default();
            let mut rng = 8;
            (0..256)
                .map(|i| voice.step(220.0, 48_000.0, true, (i == 0).then_some(0.8), params, &mut rng))
                .fold(0.0_f32, |acc, s| acc + s)
        };
        assert!(render(&high) != render(&low));
    }

    #[test]
    fn nan_and_extreme_inputs_stay_finite_and_bounded() {
        let params = [f32::NAN, f32::INFINITY, 42.0, -3.0, f32::NAN, 2.0, f32::NEG_INFINITY, 9.0];
        let mut voice = Voice::default();
        let mut rng = 7;
        for i in 0..256 {
            let s = voice.step(
                f32::NAN,
                f32::NAN,
                true,
                (i == 0).then_some(f32::INFINITY),
                &params,
                &mut rng,
            );
            assert!(s.is_finite() && (-1.0..=1.0).contains(&s), "bad sample {s}");
        }
    }
}
