// SPDX-License-Identifier: BSD-3-Clause
//! Membrane-driven FOF. Each pitch period the displacement of a struck
//! circular membrane excites three parallel, damped sinusoidal grains.
use crate::bessel_membrane::{
    bessel_j, exp_neg_small, sin_cos_turns, valid_sample_rate, BESSEL_MODES,
};
use core::f32::consts::PI;

pub const LOW: [f32; 8] = [100., 350., 900., 0., 0., 0., 25., 0.04];
pub const HIGH: [f32; 8] = [1400., 3500., 6000., 1., 1., 1., 450., 3.];
pub const BASE: [f32; 8] = [690., 1150., 2650., 0.85, 0.55, 0.32, 95., 0.65];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Params {
    /// Three centers in Hz, three linear gains, bandwidth in Hz and T60 in seconds.
    pub values: [f32; 8],
    pub radius: f32,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            values: BASE,
            radius: 0.38,
        }
    }
}

impl Params {
    pub fn sanitized(mut self) -> Self {
        for (i, x) in self.values.iter_mut().enumerate() {
            *x = if x.is_finite() {
                x.clamp(LOW[i], HIGH[i])
            } else {
                BASE[i]
            };
        }
        self.radius = if self.radius.is_finite() {
            self.radius.clamp(0., 0.95)
        } else {
            0.38
        };
        self
    }

    /// Display the same values the voice will use, before the Nyquist guard.
    pub fn mapped(&self, knobs: &[f32; 8], depth: f32) -> [f32; 8] {
        self.effective(
            knobs,
            &crate::MachineKind::ElectroPerc.spec().default_params(),
            depth,
        )
    }

    // Existing PERC patches have asymmetric knob defaults. Center each
    // mapping there so the saved model is heard unchanged at neutral.
    fn effective(&self, knobs: &[f32; 8], neutral: &[f32; 8], depth: f32) -> [f32; 8] {
        core::array::from_fn(|i| {
            let base = self.values[i];
            let x = knobs[i].clamp(0., 1.);
            let n = neutral[i];
            let delta = if x < n {
                (x - n) * (base - LOW[i]) / n
            } else {
                (x - n) * (HIGH[i] - base) / (1. - n)
            };
            base + depth * delta
        })
    }
}

// Embed the exponential envelope in the complex step. Normalize the
// rotation at setup so polynomial error cannot build up in a long tail.
#[derive(Clone, Copy, Debug, Default)]
struct Rotor {
    s: f32,
    c: f32,
    ds: f32,
    dc: f32,
}
impl Rotor {
    fn new(hz: f32, sr: f32, loss: f32, amp: f32) -> Self {
        let (s, c) = sin_cos_turns(hz / sr);
        let k = exp_neg_small(loss / sr) * (1.5 - 0.5 * (s * s + c * c));
        Self {
            s: 0.,
            c: amp,
            ds: s * k,
            dc: c * k,
        }
    }
    fn advance(&mut self) {
        let s = self.s * self.dc + self.c * self.ds;
        self.c = self.c * self.dc - self.s * self.ds;
        self.s = s;
        if self.s.abs() + self.c.abs() < 1e-18 {
            self.s = 0.;
            self.c = 0.;
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Packet {
    bands: [Rotor; 3],
    age: u32,
    end: u32,
    edge: u32,
}

impl Packet {
    fn start(&mut self, p: [f32; 8], sr: f32, period: f32, drive: f32) {
        // Finish before this slot is needed again at steady pitch.
        self.end = ((7.0 * sr / (PI * p[6])).min(3.9 * period) as u32).max(4);
        self.edge = ((sr * 0.00065) as u32).max(1).min(self.end / 3);
        self.age = 0;
        for (i, band) in self.bands.iter_mut().enumerate() {
            *band = Rotor::new(p[i].min(0.45 * sr), sr, PI * p[6], drive * p[3 + i]);
        }
    }
    fn tick(&mut self) -> f32 {
        if self.age >= self.end {
            return 0.;
        }
        let dist = self.age.min(self.end - 1 - self.age);
        let window = if dist < self.edge {
            0.5 - 0.5 * sin_cos_turns(0.5 * dist as f32 / self.edge as f32).1
        } else {
            1.
        };
        self.age += 1;
        let mut sum = 0.;
        for band in &mut self.bands {
            sum += band.s;
            band.advance();
        }
        window * sum
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Voice {
    modes: [Rotor; 4],
    packets: [Packet; 4],
    phase: f32,
    pitch: f32,
    remaining: u32,
    peak: f32,
}

// Keep the existing inline PERC storage budget on every lane.
const _: () = assert!(
    core::mem::size_of::<Voice>()
        <= core::mem::size_of::<crate::bessel_membrane::CompactMembraneVoice>()
);

impl Voice {
    pub(crate) fn step(
        &mut self,
        hz: f32,
        rate: f32,
        trigger: Option<f32>,
        base: Params,
        knobs: &[f32; 8],
        neutral: &[f32; 8],
        depth: f32,
    ) -> f32 {
        let sr = valid_sample_rate(rate);
        if let Some(velocity) = trigger {
            let p = base.effective(knobs, neutral, depth);
            self.pitch = hz.clamp(20., 0.125 * sr);
            self.phase = 1.;
            self.peak = 0.;
            self.remaining = (sr * p[7] * 1.5) as u32;
            for (i, mode) in self.modes.iter_mut().enumerate() {
                let m = BESSEL_MODES[i];
                let weight = bessel_j(m.m, m.root * base.radius) * m.norm;
                *mode = Rotor::new(
                    self.pitch * m.vacuum_ratio,
                    sr,
                    6.907755 * (1. + 0.38 * i as f32) / p[7],
                    velocity.clamp(0., 1.5) * weight,
                );
            }
        }
        if self.remaining > 0 {
            self.remaining -= 1;
            let mut displacement = 0.;
            for mode in &mut self.modes {
                displacement += mode.c;
                mode.advance();
            }
            self.peak = self.peak.max(displacement.abs());
            if self.phase >= 1. {
                self.phase -= 1.;
                // Preserve active tails across retriggers. Under overload
                // drop a new pulse instead of cutting a sounding grain.
                if let Some(slot) = self.packets.iter_mut().find(|g| g.age >= g.end) {
                    slot.start(
                        base.effective(knobs, neutral, depth),
                        sr,
                        sr / self.pitch,
                        self.peak * 0.22,
                    );
                }
                self.peak = 0.;
            }
            self.phase += self.pitch / sr;
        }
        let mut y = 0.;
        for packet in &mut self.packets {
            y += packet.tick();
        }
        y / (1. + y.abs())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MachineKind;

    #[test]
    fn every_lock_moves_only_its_own_parameter() {
        let neutral = MachineKind::ElectroPerc.spec().default_params();
        let p = Params::default();
        assert_eq!(p.effective(&neutral, &neutral, 1.), BASE);
        for slot in 0..8 {
            for (value, limit) in [(0., LOW), (1., HIGH)] {
                let mut locked = neutral;
                locked[slot] = value;
                let mut expected = BASE;
                expected[slot] = limit[slot];
                let result = p.effective(&locked, &neutral, 1.);
                for i in 0..8 {
                    assert!((result[i] - expected[i]).abs() < 0.001);
                }
                assert_eq!(p.effective(&locked, &neutral, 0.), BASE);
            }
        }
    }

    #[test]
    fn carrier_centers_and_taper_survive_rate_changes() {
        for rate in [44100., 48000., 96000.] {
            for slot in 0..3 {
                let mut p = BASE;
                p[3..6].fill(0.);
                p[slot + 3] = 1.;
                let mut packet = Packet::default();
                packet.start(p, rate, rate / 100., 1.);
                let mut last = packet.tick();
                assert_eq!(last, 0.);
                let mut crossings = 0;
                for _ in 1..packet.end {
                    let sample = packet.tick();
                    assert!(sample.is_finite());
                    if sample > 0. && last <= 0. {
                        crossings += 1;
                    }
                    last = sample;
                }
                assert_eq!(last, 0.);
                assert!((crossings as f32 - p[slot] * packet.end as f32 / rate).abs() < 1.1);
                assert_eq!(packet.tick(), 0.);
            }
        }
    }

    #[test]
    fn membrane_drives_grains_and_rings_down() {
        let neutral = MachineKind::ElectroPerc.spec().default_params();
        let energy = |radius, velocity, mut p: Params| {
            p.radius = radius;
            let mut v = Voice::default();
            let mut energy = 0.;
            for i in 0..56000 {
                let y = v.step(
                    160.,
                    48000.,
                    (i == 0).then_some(velocity),
                    p,
                    &neutral,
                    &neutral,
                    1.,
                );
                assert!(y.is_finite() && y.abs() < 1.);
                if i > 53000 {
                    assert_eq!(y, 0.);
                }
                energy += y * y;
            }
            energy
        };
        let p = Params::default();
        assert_eq!(energy(0., 0., p), 0.);
        let mut muted = p;
        muted.values[3..6].fill(0.);
        assert_eq!(energy(0., 1., muted), 0.);
        let center = energy(0., 1., p);
        assert!(center > 0.1 && center > energy(0.9, 1., p));
    }
}
