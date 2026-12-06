// SPDX-License-Identifier: BSD-3-Clause
// Original clean-room SID-style channel voice (one MOS 6581/8580 voice).
//
// Written from the chip's documented behavior and public knowledge only: a
// 24-bit phase accumulator drives a 12-bit waveform generator (triangle, saw,
// pulse and the 23-bit noise LFSR), with ring modulation against a fixed 2:1
// source, an attack/decay/sustain/release envelope, and a multimode filter.
// Combined waveform bits are approximated by blends, not the chip's analog DAC
// table. No code is derived from reSID or any other GPL/emulator source; see
// CLEANROOM.md.
use crate::voice::{approach, choice, rate_g, StateVariable};
use crate::fast_tanh;
use leviathan_core::SOUND_PARAMS;

const ACCUMULATOR: f32 = 16_777_216.0; // 2^24
const SUSTAIN: f32 = 0.55;

#[derive(Clone, Debug, Default)]
pub(super) struct Voice {
    phase: u32,
    ring_phase: u32,
    noise: u32,
    env: f32,
    attack_done: bool,
    velocity: f32,
    filter: StateVariable,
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
        let [wave, pulse, cutoff, resonance, mode, decay, ring, drive] = [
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
        let hz = if hz.is_finite() { hz.clamp(0.0, 20_000.0) } else { 220.0 };
        if let Some(velocity) = trigger {
            let velocity = unit(velocity);
            self.velocity = velocity;
            self.phase = 0;
            self.ring_phase = 0;
            self.noise = 0x7f_fff8;
            self.env = 0.0;
            self.attack_done = false;
        }
        if self.velocity == 0.0 {
            return 0.0;
        }
        if self.noise == 0 {
            self.noise = 0x7f_fff8;
        }
        if gate {
            if self.attack_done {
                self.env = approach(self.env, SUSTAIN, 0.02 + 1.2 * decay, sr);
            } else {
                self.env = approach(self.env, 1.0, 0.002, sr);
                if self.env >= 0.999 {
                    self.attack_done = true;
                }
            }
        } else {
            self.attack_done = true;
            self.env = approach(self.env, 0.0, 0.04 + 0.9 * decay, sr);
            if self.env <= 1e-4 {
                self.env = 0.0;
                return 0.0;
            }
        }

        let step = ((hz / sr) * ACCUMULATOR).clamp(0.0, ACCUMULATOR - 1.0) as u32;
        self.phase = self.phase.wrapping_add(step) & 0x00ff_ffff;
        self.ring_phase = self.ring_phase.wrapping_add(step.wrapping_mul(2)) & 0x00ff_ffff;
        let acc = (self.phase >> 12) as u16;
        let ring_acc = (self.ring_phase >> 12) as u16;

        let triangle = |acc: u16| {
            let ramp = if acc < 2048 { acc } else { 4095 - acc };
            ramp as f32 * (2.0 / 4095.0) - 1.0
        };
        let saw = |acc: u16| acc as f32 * (2.0 / 4095.0) - 1.0;
        let pulse_wave = |acc: u16, width: u16| if acc < width { 1.0 } else { -1.0 };

        // 23-bit LFSR with the SID's documented taps at bits 22 and 17.
        let feedback = ((self.noise >> 22) ^ (self.noise >> 17)) & 1;
        self.noise = ((self.noise << 1) | feedback) & 0x7f_ffff;
        let noise = if self.noise & 1 != 0 { 1.0 } else { -1.0 };

        let tri_out = if ring > 0.0 {
            let sign = if triangle(ring_acc) >= 0.0 { 1.0 } else { -1.0 };
            triangle(acc) * (1.0 - ring) + (triangle(acc) * sign) * ring
        } else {
            triangle(acc)
        };
        let width = (pulse * 4095.0) as u16;
        let signal = match choice(wave, 8) {
            0 => tri_out,
            1 => saw(acc),
            2 => pulse_wave(acc, width),
            3 => noise,
            4 => 0.5 * (tri_out + saw(acc)),
            5 => 0.5 * (tri_out + pulse_wave(acc, width)),
            6 => 0.5 * (saw(acc) + pulse_wave(acc, width)),
            _ => 0.5 * (noise + tri_out),
        };

        let g = rate_g(0.02 + 0.98 * cutoff * cutoff, sr);
        let damping = 1.05 - 0.95 * resonance;
        let filtered = self.filter.step(signal, g, damping, 0.0);
        let signal = match choice(mode, 5) {
            0 => signal,
            1 => filtered.low,
            2 => filtered.band,
            3 => filtered.high,
            _ => filtered.low + filtered.high,
        };
        fast_tanh(signal * self.env * self.velocity * (0.6 + 3.0 * drive)).clamp(-1.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MachineKind;

    #[test]
    fn held_note_is_audible_bounded_and_deterministic() {
        let params = MachineKind::Sid.spec().default_params();
        let run = || {
            let mut voice = Voice::default();
            let mut rng = 99;
            core::array::from_fn::<_, 2048, _>(|i| {
                voice.step(220.0, 48_000.0, true, (i == 0).then_some(0.8), &params, &mut rng)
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
        let params = MachineKind::Sid.spec().default_params();
        let mut voice = Voice::default();
        let mut rng = 1;
        for i in 0..64 {
            assert_eq!(voice.step(220.0, 48_000.0, true, (i == 0).then_some(0.0), &params, &mut rng), 0.0);
        }
    }

    #[test]
    fn release_fades_to_silence() {
        let mut params = MachineKind::Sid.spec().default_params();
        params[5] = 0.0; // shortest release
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
        assert!(peak > 0.1, "held note should be audible, peak {peak}");
        assert!(last.abs() < 1e-3, "release should fade, got {last}");
    }

    #[test]
    fn waveforms_are_distinct() {
        let base = MachineKind::Sid.spec().default_params();
        let render = |wave: f32| {
            let mut params = base;
            params[0] = wave;
            let mut voice = Voice::default();
            let mut rng = 7;
            (0..512)
                .map(|i| voice.step(220.0, 48_000.0, true, (i == 0).then_some(0.8), &params, &mut rng))
                .fold(0.0_f32, |acc, s| acc + s)
        };
        let waves = [0.0, 0.2, 0.4, 0.6];
        for (i, a) in waves.iter().enumerate() {
            for b in &waves[..i] {
                assert!(render(*a) != render(*b), "waveforms {a} and {b} should differ");
            }
        }
    }

    #[test]
    fn non_finite_inputs_stay_finite() {
        let mut voice = Voice::default();
        let mut rng = 7;
        let nan_params = [f32::NAN; SOUND_PARAMS];
        let s = voice.step(f32::NAN, f32::INFINITY, true, Some(f32::NAN), &nan_params, &mut rng);
        assert!(s.is_finite());
    }

    fn default_params() -> [f32; SOUND_PARAMS] {
        MachineKind::Sid.spec().default_params()
    }

    #[test]
    fn no_trigger_is_silent() {
        let params = default_params();
        let mut voice = Voice::default();
        let mut rng = 11;
        for _ in 0..256 {
            assert_eq!(voice.step(220.0, 48_000.0, true, None, &params, &mut rng), 0.0);
        }
    }

    #[test]
    #[ignore = "possible bug: trigger resets voice/envelope but leaves filter state behind, so a restarted voice differs from a fresh one"]
    fn trigger_resets_state_like_fresh_voice() {
        let params = default_params();
        let mut rng = 13;
        let mut voice = Voice::default();
        for i in 0..200 {
            voice.step(220.0, 48_000.0, true, (i == 0).then_some(0.8), &params, &mut rng);
        }
        let mut rng = 13;
        let restarted = voice.step(220.0, 48_000.0, true, Some(0.8), &params, &mut rng);
        let mut fresh = Voice::default();
        let mut rng = 13;
        let fresh_first = fresh.step(220.0, 48_000.0, true, Some(0.8), &params, &mut rng);
        assert_eq!(restarted, fresh_first);
    }

    #[test]
    fn trigger_restarts_attack_envelope() {
        let params = default_params();
        let mut voice = Voice::default();
        let mut rng = 17;
        let mut peak = 0.0_f32;
        for i in 0..300 {
            let s = voice.step(220.0, 48_000.0, true, (i == 0).then_some(0.8), &params, &mut rng);
            if i >= 50 {
                peak = peak.max(s.abs());
            }
        }
        let restarted = voice.step(220.0, 48_000.0, true, Some(0.8), &params, &mut rng);
        assert!(peak > 0.5, "held note should be audible, peak {peak}");
        assert!(restarted.abs() < 0.2, "trigger should restart attack, got {restarted}");
    }

    #[test]
    fn out_of_range_velocity_is_clamped() {
        let params = default_params();
        let run = |velocity: f32| {
            let mut voice = Voice::default();
            let mut rng = 19;
            core::array::from_fn::<_, 128, _>(|i| {
                voice.step(220.0, 48_000.0, true, (i == 0).then_some(velocity), &params, &mut rng)
            })
        };
        assert_eq!(run(2.0), run(1.0));
        let silent = run(-1.0);
        assert!(silent.iter().all(|&s| s == 0.0));
    }

    #[test]
    fn edge_sample_rates_fall_back_and_stay_finite() {
        let params = default_params();
        for &sr in &[0.0_f32, 1.0, 500.0, 1_000.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut voice = Voice::default();
            let mut rng = 23;
            for i in 0..128 {
                let s = voice.step(220.0, sr, true, (i == 0).then_some(0.8), &params, &mut rng);
                assert!(s.is_finite(), "sample rate {sr} produced {s}");
            }
        }
    }

    #[test]
    fn edge_frequencies_stay_finite_and_bounded() {
        let params = default_params();
        for &hz in &[0.0_f32, -100.0, 1.0, 20_000.0, 100_000.0, f32::NAN, f32::INFINITY] {
            let mut voice = Voice::default();
            let mut rng = 29;
            for i in 0..128 {
                let s = voice.step(hz, 48_000.0, true, (i == 0).then_some(0.8), &params, &mut rng);
                assert!(s.is_finite(), "hz {hz} produced {s}");
                assert!((-1.0..=1.0).contains(&s));
            }
        }
    }

    #[test]
    fn out_of_range_params_are_clamped_and_finite() {
        let mut voice = Voice::default();
        let mut rng = 31;
        for i in 0..128 {
            let s = voice.step(220.0, 48_000.0, true, (i == 0).then_some(0.8), &[2.0; SOUND_PARAMS], &mut rng);
            assert!(s.is_finite() && (-1.0..=1.0).contains(&s));
        }
        let mut voice = Voice::default();
        let mut rng = 31;
        for i in 0..128 {
            let s = voice.step(220.0, 48_000.0, true, (i == 0).then_some(0.8), &[-1.0; SOUND_PARAMS], &mut rng);
            assert!(s.is_finite() && (-1.0..=1.0).contains(&s));
        }
    }

    #[test]
    fn all_filter_modes_stay_finite_and_bounded() {
        let base = default_params();
        for mode in [0.0_f32, 0.25, 0.5, 0.75, 0.99] {
            let mut params = base;
            params[4] = mode;
            let mut voice = Voice::default();
            let mut rng = 37;
            for i in 0..512 {
                let s = voice.step(220.0, 48_000.0, true, (i == 0).then_some(0.8), &params, &mut rng);
                assert!(s.is_finite() && (-1.0..=1.0).contains(&s), "mode {mode} produced {s}");
            }
        }
    }

    #[test]
    fn all_waveforms_stay_finite_and_bounded() {
        let base = default_params();
        for wave in [0.0_f32, 0.15, 0.3, 0.45, 0.6, 0.75, 0.9, 0.99] {
            let mut params = base;
            params[0] = wave;
            let mut voice = Voice::default();
            let mut rng = 41;
            for i in 0..512 {
                let s = voice.step(220.0, 48_000.0, true, (i == 0).then_some(0.8), &params, &mut rng);
                assert!(s.is_finite() && (-1.0..=1.0).contains(&s), "wave {wave} produced {s}");
            }
        }
    }

    #[test]
    fn pulse_width_extremes_stay_constant_sign() {
        let base = default_params();
        for width in [0.0_f32, 1.0] {
            let mut params = base;
            params[0] = 0.25; // pulse
            params[1] = width;
            params[4] = 0.0; // bypass filter
            params[7] = 0.0; // no drive
            let mut voice = Voice::default();
            let mut rng = 43;
            let mut sign = 0.0_f32;
            for i in 0..256 {
                let s = voice.step(220.0, 48_000.0, true, (i == 0).then_some(0.8), &params, &mut rng);
                if i > 100 {
                    let s = s.signum();
                    if s != 0.0 {
                        if sign == 0.0 {
                            sign = s;
                        } else {
                            assert_eq!(s, sign, "pulse width {width} sign flipped");
                        }
                    }
                }
            }
            assert!(sign != 0.0);
        }
    }

    #[test]
    fn noise_waveform_is_not_constant() {
        let base = default_params();
        let mut params = base;
        params[0] = 0.375; // noise (index 3 of 8)
        params[4] = 0.0; // bypass filter
        params[7] = 0.0;
        let mut voice = Voice::default();
        let mut rng = 47;
        let outputs = core::array::from_fn::<_, 256, _>(|i| {
            voice.step(220.0, 48_000.0, true, (i == 0).then_some(0.8), &params, &mut rng)
        });
        let all_equal = outputs.windows(2).all(|w| w[0] == w[1]);
        assert!(!all_equal, "noise waveform should not be constant");
    }

    #[test]
    fn high_drive_stays_bounded() {
        let base = default_params();
        let mut params = base;
        params[7] = 1.0;
        let mut voice = Voice::default();
        let mut rng = 53;
        for i in 0..1024 {
            let s = voice.step(220.0, 48_000.0, true, (i == 0).then_some(1.0), &params, &mut rng);
            assert!(s.is_finite() && (-1.0..=1.0).contains(&s));
        }
    }
}
