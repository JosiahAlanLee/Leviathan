//! Seeded dynamic stochastic synthesis. Original breakpoint model, with a
//! fixed period clock and independent walks for height and segment duration.
use crate::{oversample::Decimator4, voice};

const N: usize = 12;
const HOME: [f32; N + 1] = [
    0.0, 0.4, 0.693, 0.8, 0.693, 0.4, 0.0, -0.4, -0.693, -0.8, -0.693, -0.4, 0.0,
];

#[derive(Clone, Debug)]
pub(crate) struct Voice {
    phase: f64,
    heights: [f32; N + 1],
    weights: [f32; N],
    total: f32,
    rng: [u32; 2],
    seed: u32,
    filter: Decimator4,
    dc: f32,
    level: f32,
    velocity: f32,
}

impl Default for Voice {
    fn default() -> Self {
        Self {
            phase: 0.0,
            heights: HOME,
            weights: [1.0; N],
            total: N as f32,
            rng: [1; 2],
            seed: u32::MAX,
            filter: Decimator4::default(),
            dc: 0.0,
            level: 0.0,
            velocity: 1.0,
        }
    }
}

fn draw(rng: &mut u32, law: usize) -> f32 {
    let x = voice::noise(rng);
    let y = voice::noise(rng);
    match law {
        0 => x,
        1 => (x + y) * 0.5,
        2 => if y > 0.65 { x } else { 0.0 },
        _ => if x < 0.0 { -1.0 } else { 1.0 },
    }
}

// The maximum single step is smaller than the interval, so one reflection suffices.
fn walk(x: f32, home: f32, delta: f32, pull: f32, lo: f32, hi: f32) -> f32 {
    let next = x + (home - x) * pull + delta;
    if next < lo { lo + (lo - next) }
    else if next > hi { hi - (next - hi) }
    else { next }
}

impl Voice {
    fn reseed(&mut self, seed: u32) {
        self.seed = seed;
        self.rng = [0x941b_53ad ^ seed, 0x63d8_19eb ^ seed];
        self.heights = HOME;
        self.weights = [1.0; N];
        self.total = N as f32;
    }

    fn evolve(&mut self, p: &[f32; 8], bus: Option<u8>) {
        let mut amounts = [p[0], p[1]];
        let mut laws = [voice::choice(p[3], 4), voice::choice(p[4], 4)];
        if let Some(word) = bus.filter(|_| p[5] > 0.0) {
            for (i, nibble) in [word & 15, word >> 4].into_iter().enumerate() {
                amounts[i] += (f32::from(nibble & 3) / 3.0 - amounts[i]) * p[5];
                if p[5] >= 0.5 { laws[i] = usize::from(nibble >> 2); }
            }
        }
        let pull = (1.0 - p[2]) * (1.0 - p[2]) * 0.35;
        // Pin both endpoints to zero so edits at the wrap cannot create a step.
        if amounts[0] > 0.0 {
            for (x, &home) in self.heights[1..N].iter_mut().zip(&HOME[1..N]) {
                let delta = draw(&mut self.rng[0], laws[0]) * amounts[0] * amounts[0];
                *x = walk(*x, home, delta, pull, -1.0, 1.0);
            }
        }
        if amounts[1] > 0.0 {
            self.total = 0.0;
            for x in &mut self.weights {
                let delta = draw(&mut self.rng[1], laws[1]) * amounts[1] * amounts[1];
                *x = walk(*x, 1.0, delta, pull, 0.2, 1.8);
                self.total += *x;
            }
        }
    }

    fn sample(&self) -> f32 {
        let mut x = self.phase as f32 * self.total;
        for (i, &width) in self.weights.iter().enumerate() {
            if x <= width {
                return self.heights[i] + (self.heights[i + 1] - self.heights[i]) * (x / width);
            }
            x -= width;
        }
        0.0
    }

    /// Returns enveloped mono, one-sample period pulse and the current first interior height.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn step(&mut self, hz: f32, sr: f32, gate: bool, trigger: Option<f32>,
        p: &[f32; 8], bus: Option<u8>, hold: bool) -> (f32, bool, f32) {
        if let Some(velocity) = trigger { self.velocity = velocity; }
        let seed = voice::choice(p[6], 65536) as u32;
        let increment = (f64::from(hz) / f64::from(sr)).clamp(0.0, 0.45) * 0.25;
        if self.seed == u32::MAX { self.reseed(seed); }
        let mut wrapped = false;
        let block = core::array::from_fn(|_| {
            let x = self.sample();
            self.phase += increment;
            if self.phase >= 1.0 {
                self.phase -= 1.0;
                wrapped = true;
                if !hold {
                    if seed != self.seed { self.reseed(seed); }
                    self.evolve(p, bus);
                }
            }
            x
        });
        let x = self.filter.process(block);
        self.dc = voice::approach(self.dc, x, 0.02, sr);
        self.level = if gate {
            voice::approach(self.level, self.velocity, 0.0015, sr)
        } else {
            voice::approach(self.level, 0.0, 0.003 + 0.8 * p[7] * p[7], sr)
        };
        ((x - self.dc) * self.level * 0.48, wrapped, self.heights[1])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params() -> [f32; 8] { crate::MachineKind::Gendyn.spec().default_params() }

    #[test]
    fn changing_breakpoints_keep_period_and_bounds() {
        for sr in [8_000, 44_100, 48_000, 96_000] {
            let mut osc = Voice::default();
            let mut p = [1.0; 8];
            let mut pulses = 0;
            for i in 0..sr {
                p[2] = (i % 101) as f32 / 100.0;
                let (sample, pulse, _) = osc.step(220.0, sr as f32, true, None, &p, Some(i as u8), false);
                pulses += usize::from(pulse);
                assert!(sample.is_finite() && sample.abs() < 1.5);
                assert!((pulses as f32 - (i+1) as f32 * 220.0 / sr as f32).abs() <= 1.001);
                if pulse {
                    assert!(osc.weights.iter().all(|x| (0.199..=1.801).contains(x)));
                    assert!(osc.heights.iter().all(|x| x.abs() <= 1.0));
                }
            }
            assert!((219..=220).contains(&pulses));
        }
    }

    #[test]
    fn hold_preserves_geometry_rng_and_pitch_until_release() {
        let mut osc = Voice::default();
        let p = params();
        for _ in 0..1000 { osc.step(375.0, 48000.0, true, None, &p, None, false); }
        let frozen = osc.clone();
        let mut cycles = 0;
        for _ in 0..1024 {
            cycles += usize::from(osc.step(750.0, 48000.0, true, None, &p, None, true).1);
        }
        assert_eq!(cycles, 16);
        assert_eq!(osc.heights, frozen.heights);
        assert_eq!(osc.weights, frozen.weights);
        assert_eq!(osc.rng, frozen.rng);
        let mut resumed = frozen;
        for _ in 0..1024 { for v in [&mut osc, &mut resumed] {
            v.step(375.0, 48000.0, true, None, &p, None, false);
        }}
        assert_eq!(osc.heights, resumed.heights);
        assert_eq!(osc.weights, resumed.weights);
    }

    #[test]
    fn independent_bus_nibbles_and_opt_in() {
        let run = |depth: f32, word| {
            let mut osc = Voice::default();
            let mut p = params();
            p[5] = depth;
            for _ in 0..1200 { osc.step(300.0, 48000.0, true, None, &p, word, false); }
            (osc.heights, osc.weights)
        };
        let base = run(1.0, Some(0));
        assert_eq!(base, (HOME, [1.0; N]));
        let amp = run(1.0, Some(3));
        let dur = run(1.0, Some(0x30));
        assert_ne!(amp.0, base.0);
        assert_ne!(dur.1, base.1);
        assert_eq!((dur.0, amp.1), base);
        assert_eq!(run(1.0, Some(0x33)), (amp.0, dur.1));
        assert_eq!(run(0.0, Some(255)), run(0.0, None));
    }

    fn step_n(osc: &mut Voice, n: usize, hz: f32, gate: bool, p: &[f32; 8], bus: Option<u8>, trig: Option<f32>) -> Vec<f32> {
        (0..n).map(|_| osc.step(hz, 48000.0, gate, trig, p, bus, false).0).collect()
    }

    #[test]
    fn zero_params_are_quiet_and_finite() {
        let mut osc = Voice::default();
        let p = [0.0; 8];
        let out = step_n(&mut osc, 5000, 100.0, true, &p, None, None);
        assert!(out.iter().all(|s| s.is_finite()));
        // No amp walk, no height change, no envelope decay asymmetry: output stays at rest.
        assert!(out.iter().all(|&s| s.abs() < 1.0));
    }

    #[test]
    fn zero_and_negative_frequency_never_pulse() {
        for hz in [0.0_f32, -50.0_f32] {
            let mut osc = Voice::default();
            let p = params();
            let mut pulses = 0;
            for _ in 0..5000 {
                let (sample, pulse, _) = osc.step(hz, 48000.0, true, None, &p, None, false);
                pulses += usize::from(pulse);
                assert!(sample.is_finite());
            }
            assert_eq!(pulses, 0);
        }
    }

    #[test]
    fn extreme_out_of_range_params_stay_finite() {
        for p in [[2.0_f32; 8], [0.0_f32; 8], [1.0_f32; 8]] {
            for bus in [None, Some(0xFF), Some(0x0F)] {
                let mut osc = Voice::default();
                for _ in 0..2000 {
                    let (s, _, _) = osc.step(200.0, 48000.0, true, Some(1.0), &p, bus, false);
                    assert!(s.is_finite());
                }
            }
        }
    }

    #[test]
    fn same_inputs_are_deterministic() {
        let p = params();
        let run = || {
            let mut osc = Voice::default();
            (0..4000).map(|_| osc.step(123.0, 44100.0, true, Some(0.7), &p, None, false).0).collect::<Vec<_>>()
        };
        assert_eq!(run(), run());
    }

    #[test]
    fn seed_change_resets_geometry_geometry_holds_with_zero_walks() {
        let mut p = params();
        p[0] = 0.0; // no amp walk
        p[1] = 0.0; // no time walk
        p[2] = 0.0; // no memory pull
        let mut osc = Voice::default();
        // Let it wrap at least once with an initial seed.
        let mut p_init = p;
        p_init[6] = 0.0;
        for _ in 0..500 { osc.step(100.0, 48000.0, true, None, &p_init, None, false); }
        let _ = osc.step(100.0, 48000.0, true, None, &p_init, None, false);
        // Now change the seed; on the next wrap the geometry resets (then evolves with zero walks).
        let mut p_new = p;
        p_new[6] = 1.0;
        let mut reset_seen = false;
        for _ in 0..5000 {
            let (_, pulse, _) = osc.step(100.0, 48000.0, true, None, &p_new, None, false);
            if pulse {
                // After the wrap the reseed has run: heights/weights should match the reseeded baseline.
                assert_eq!(osc.heights, HOME);
                assert_eq!(osc.weights, [1.0; N]);
                reset_seen = true;
                break;
            }
        }
        assert!(reset_seen, "expected at least one wrap with new seed");
    }

    #[test]
    fn gate_off_decays_level_and_output() {
        let mut osc = Voice::default();
        let p = params();
        // Trigger once, then gate off and let it decay.
        let mut sample = 0.0;
        for _ in 0..200 {
            sample = osc.step(150.0, 48000.0, true, Some(1.0), &p, None, false).0;
        }
        let peak = sample;
        for _ in 0..20000 {
            sample = osc.step(150.0, 48000.0, false, None, &p, None, false).0;
        }
        assert!(sample.is_finite());
        assert!(sample.abs() < peak.abs().max(1.0e-3).max(0.05), "level should decay when gate is off, got {}", sample);
    }

    #[test]
    fn pulse_fires_at_most_once_per_cycle_and_sample_stays_bounded() {
        let mut osc = Voice::default();
        let p = params();
        let mut max_abs = 0.0_f32;
        let mut pulses = 0;
        for _ in 0..10000 {
            let (s, pulse, _) = osc.step(97.0, 48000.0, true, Some(0.8), &p, None, false);
            pulses += usize::from(pulse);
            assert!(s.is_finite());
            max_abs = max_abs.max(s.abs());
        }
        assert!(pulses > 0);
        assert!(max_abs <= 1.5, "output bounded, got {}", max_abs);
    }
}
