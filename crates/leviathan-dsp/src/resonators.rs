// SPDX-License-Identifier: BSD-3-Clause
//! Parallel stereo resonators for group and return strips. Configure only
//! when the authored mixer changes. Score and morph control the wet amount.
use crate::droid_math::{sin_radians, tanh};

pub const MODES: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bank {
    pub hz: [f32; MODES],
    pub decay_ms: [f32; MODES],
    pub level: [f32; MODES],
    pub drive: f32,
    pub ceiling: f32,
    pub amount: f32,
}

impl Bank {
    /// Convert the Exchange Mix Q values to nominal 60 dB decay times.
    pub const EXCHANGE: Self = {
        let hz = [349., 522., 697., 986., 1045., 1399., 2091., 2787.];
        let mut decay_ms = [0.; MODES];
        let mut i = 0;
        while i < MODES {
            decay_ms[i] = T60 * (110. + 24. * i as f32) / hz[i];
            i += 1;
        }
        Self {
            hz, decay_ms, level: [1.1, 1.1, 1.25, 1.4, 1.3, 1.3, 1.5, 1.6],
            drive: 5., ceiling: 0.09, amount: 1.,
        }
    };

    pub fn valid(&self) -> bool {
        (0.0..=2.).contains(&self.amount)
            && (0.0..=16.).contains(&self.drive)
            && (0.01..=1.).contains(&self.ceiling)
            && self.hz.iter().all(|v| (20.0..=20000.).contains(v))
            && self.level.iter().all(|v| (0.0..=2.).contains(v))
            && self.decay_ms.iter().all(|v| (20.0..=8000.).contains(v))
    }
}

impl Default for Bank {
    fn default() -> Self { Self { amount: 0., ..Self::EXCHANGE } }
}

const T60: f32 = 3000. * core::f32::consts::LN_10 / core::f32::consts::PI;

#[derive(Clone, Copy, Default)]
struct Mode {
    b: f64,
    feedback: [f64; 2],
    state: [[f64; 2]; 2],
}

impl Mode {
    fn design(hz: f32, decay_ms: f32, rate: f32) -> Self {
        if hz >= 0.5 * rate { return Self::default(); }
        // Unity at the centre frequency, zeros at DC and Nyquist. Half-angle
        // design and wide feedback retain tuning at low Hz and high rates.
        let w = core::f32::consts::PI / rate;
        let half = f64::from(sin_radians(w * hz.min(rate * 0.5 - hz)));
        let cos = (1. - 2. * half * half) * if hz > rate * 0.25 { -1. } else { 1. };
        let angle = w * (T60 / decay_ms).min(rate * 0.2);
        let sin = f64::from(sin_radians(angle));
        let b = sin / (sin + f64::from(sin_radians(core::f32::consts::FRAC_PI_2 - angle)));
        Self { b, feedback: [2. * (1. - b) * cos, 2. * b - 1.], ..Default::default() }
    }

    #[inline]
    fn step(&mut self, x: f64, ch: usize) -> f64 {
        let s = &mut self.state[ch];
        let input = self.b * x;
        let y = input + s[0];
        s[0] = self.feedback[0] * y + s[1];
        s[1] = self.feedback[1] * y - input;
        if s[0].abs() < 1e-28 && s[1].abs() < 1e-28 { *s = [0.; 2]; }
        y
    }
}

#[derive(Default)]
pub(crate) struct Processor {
    modes: [Mode; MODES],
    amount: f32,
    active: bool,
}

impl Processor {
    pub fn configure(&mut self, bank: &Bank, rate: f32) {
        for (i, mode) in self.modes.iter_mut().enumerate() {
            let next = Mode::design(bank.hz[i], bank.decay_ms[i], rate);
            if mode.feedback != next.feedback || bank.level[i] == 0. {
                *mode = next;
            }
        }
    }

    pub fn reset(&mut self) {
        for mode in &mut self.modes { mode.state = [[0.; 2]; 2]; }
        self.amount = 0.;
        self.active = false;
    }

    pub fn process(&mut self, frame: [f32; 2], bank: &Bank, amount: f32, rate: f32) -> [f32; 2] {
        if amount == 0. && !self.active { return frame; }
        let step = 200. / rate;
        self.amount += (amount - self.amount).clamp(-step, step);
        if self.amount == 0. {
            self.reset();
            return frame;
        }
        self.active = true;
        let mut sum = [0.; 2];
        for (mode, &level) in self.modes.iter_mut().zip(&bank.level) {
            if level == 0. || mode.b == 0. { continue; }
            for c in 0..2 {
                let x = if frame[c].is_finite() { frame[c] } else { 0. };
                sum[c] += level * mode.step(f64::from(x), c) as f32;
            }
        }
        core::array::from_fn(|c| {
            let ring = bank.ceiling * tanh(sum[c] * bank.drive / bank.ceiling);
            frame[c] + ring * self.amount
        })
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;

    #[test]
    fn exchange_matches_independent_peak_filters_and_wet_saturation() {
        use core::f64::consts::PI;
        let bank = Bank::EXCHANGE;
        for rate in [44100., 48000., 96000., 192000.] {
            let mut p = Processor::default();
            p.configure(&bank, rate);
            for _ in 0..1100 { p.process([0.; 2], &bank, 1., rate); }
            let coefficients: [_; MODES] = core::array::from_fn(|i| {
                let w = 2. * PI * f64::from(bank.hz[i]) / f64::from(rate);
                let g = 1. / (1. + (w / (2. * (110. + 24. * i as f64))).tan());
                (1. - g, 2. * g * w.cos(), 1. - 2. * g)
            });
            let mut prev = [[0.; 2]; MODES];
            for n in 0..24000 {
                let x = if n == 0 { 1. } else { 0. };
                let actual = p.process([x, 0.], &bank, 1., rate);
                let mut total = 0.;
                for (i, &(b, a1, a2)) in coefficients.iter().enumerate() {
                    let [u, v] = prev[i];
                    let y = b * (f64::from(x) - if n == 2 { 1. } else { 0. }) + a1*u + a2*v;
                    prev[i] = [y, u];
                    total += y * f64::from(bank.level[i]);
                }
                let expected = x + (0.09 * (total * 5. / 0.09).tanh()) as f32;
                assert!((actual[0] - expected).abs() < 2e-5, "{rate} {n}");
                assert_eq!(actual[1], 0.);
            }
        }
    }

    #[test]
    fn bypass_flushes_tail_and_muting_one_mode_does_not_clear_another() {
        let mut b = Bank::EXCHANGE;
        let mut p = Processor::default();
        p.configure(&b, 48000.);
        assert_eq!(p.process([0.25, -0.5], &b, 0., 48000.), [0.25, -0.5]);
        p.process([1., -1.], &b, 1., 48000.);
        let held = p.modes[1].state;
        b.level[0] = 0.;
        p.configure(&b, 48000.);
        assert_eq!(p.modes[0].state, [[0.; 2]; 2]);
        assert_eq!(p.modes[1].state, held);
        let y = p.process([0.; 2], &b, 1., 48000.);
        assert!(y[0] != 0. && y[0] == -y[1]);
        for _ in 0..500 { p.process([0.; 2], &b, 0., 48000.); }
        assert_eq!(p.process([0.; 2], &b, 1., 48000.), [0.; 2]);
    }

    #[test]
    fn extreme_tuning_stays_finite_and_above_nyquist_is_silent() {
        let mut b = Bank { hz: [20000.; MODES], decay_ms: [8000.; MODES], ..Bank::EXCHANGE };
        let mut p = Processor::default();
        p.configure(&b, 32000.);
        assert_eq!(p.process([1.; 2], &b, 1., 32000.), [1.; 2]);
        b.hz.fill(20.);
        p.configure(&b, 192000.);
        for _ in 0..50000 {
            let y = p.process([0.5; 2], &b, 2., 192000.);
            assert!((y[0] - 0.5).abs() <= 0.181);
        }
        b.hz[4] = f32::NAN;
        assert!(!b.valid());
    }
}
