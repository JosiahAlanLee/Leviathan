// SPDX-License-Identifier: BSD-3-Clause
use super::{amplitude_db, db_gain, flush_tail, spec, Frame};
use leviathan_dsp::audio_analysis::TRUE_PEAK_PHASES;
use serde::Serialize;
use std::collections::VecDeque;

pub(super) fn follow_coefficient(ms: f32, rate: u32) -> f32 {
    1.0 - (-1_000.0 / (ms * rate as f32)).exp()
}

#[derive(Clone, Copy, Default)]
pub(super) struct GainReduction {
    sum_db: f64,
    max_db: f32,
}

#[derive(Serialize)]
pub(super) struct GainStats {
    mean_reduction_db: f32,
    max_reduction_db: f32,
}

impl GainReduction {
    pub fn record(&mut self, db: f32) {
        self.sum_db += f64::from(db);
        self.max_db = self.max_db.max(db);
    }

    pub fn stats(self, frames: u32) -> GainStats {
        GainStats {
            mean_reduction_db: (self.sum_db / f64::from(frames)) as f32,
            max_reduction_db: self.max_db,
        }
    }
}

pub(super) struct Compressor {
    settings: spec::Compressor,
    attack: f32,
    release: f32,
    hpf_coefficient: f32,
    sidechain_lp: Frame,
    makeup: f32,
    reduction_db: f32,
    pub reduction: GainReduction,
}

impl Compressor {
    pub fn new(settings: spec::Compressor, rate: u32) -> Self {
        Self {
            settings,
            attack: follow_coefficient(settings.attack_ms, rate),
            release: follow_coefficient(settings.release_ms, rate),
            hpf_coefficient: 1.0
                - (-std::f32::consts::TAU * settings.sidechain_hpf_hz / rate as f32).exp(),
            sidechain_lp: [0.0; 2],
            makeup: db_gain(settings.makeup_db),
            reduction_db: 0.0,
            reduction: GainReduction::default(),
        }
    }

    pub fn process(&mut self, frame: Frame) -> Frame {
        let settings = self.settings;
        if !settings.enabled || settings.mix == 0.0 {
            return frame;
        }
        let mut detector = frame;
        if settings.sidechain_hpf_hz > 0.0 {
            for (sample, lp) in detector.iter_mut().zip(&mut self.sidechain_lp) {
                *lp = flush_tail(*lp + self.hpf_coefficient * (*sample - *lp));
                *sample -= *lp;
            }
        }
        let above = amplitude_db(peak(detector)) - settings.threshold_dbfs;
        let half_knee = settings.knee_db * 0.5;
        let knee = if above <= -half_knee {
            0.0
        } else if above < half_knee {
            (above + half_knee).powi(2) / (2.0 * settings.knee_db)
        } else {
            above
        };
        let desired = knee * (1.0 - settings.ratio.recip());
        let speed = if desired > self.reduction_db {
            self.attack
        } else {
            self.release
        };
        self.reduction_db = flush_tail(self.reduction_db + speed * (desired - self.reduction_db));
        self.reduction.record(self.reduction_db);
        let wet_gain = db_gain(-self.reduction_db) * self.makeup;
        let gain = (1.0 - settings.mix) + settings.mix * wet_gain;
        frame.map(|s| s * gain)
    }
}

#[derive(Clone, Copy)]
struct CrossoverSection {
    b: [f64; 3],
    a: [f64; 2],
    z: [f64; 2],
}

impl CrossoverSection {
    fn new(warp: f64, q: f64, high_pass: bool) -> Self {
        let square = warp * warp;
        let reciprocal = (1.0 + warp / q + square).recip();
        let b = if high_pass {
            [1.0, -2.0, 1.0]
        } else {
            [square, 2.0 * square, square]
        };
        Self {
            b: b.map(|b| b * reciprocal),
            a: [
                2.0 * (square - 1.0) * reciprocal,
                (1.0 - warp / q + square) * reciprocal,
            ],
            z: [0.0; 2],
        }
    }

    fn process(&mut self, input: f64) -> f64 {
        let output = self.b[0] * input + self.z[0];
        self.z = [
            self.b[1] * input - self.a[0] * output + self.z[1],
            self.b[2] * input - self.a[1] * output,
        ]
        .map(|z| if z.abs() < 1e-30 { 0.0 } else { z });
        output
    }
}

pub(super) struct Stereo {
    settings: spec::Stereo,
    mid_low: [CrossoverSection; 4],
    mid_high: [CrossoverSection; 4],
    side_high: [CrossoverSection; 4],
}

impl Stereo {
    pub fn new(settings: spec::Stereo, rate: u32) -> Self {
        // Square a fourth-order Butterworth in each complementary branch.
        let warp =
            (std::f64::consts::PI * f64::from(settings.crossover_hz) / f64::from(rate)).tan();
        let q = [0.541_196_100_146_197, 1.306_562_964_876_377];
        let low = std::array::from_fn(|i| CrossoverSection::new(warp, q[i % 2], false));
        let high = std::array::from_fn(|i| CrossoverSection::new(warp, q[i % 2], true));
        Self {
            settings,
            mid_low: low,
            mid_high: high,
            side_high: high,
        }
    }

    pub fn process(&mut self, frame: Frame) -> Frame {
        let settings = self.settings;
        if !settings.enabled || (!settings.bass_mono && settings.width_pct == 100.0) {
            return frame;
        }
        let [l, r] = frame.map(f64::from);
        let mut mid = (l + r) * 0.5;
        let mut side = (l - r) * 0.5 * f64::from(settings.width_pct) * 0.01;
        if settings.bass_mono {
            let cascade = |value, sections: &mut [CrossoverSection; 4]| {
                sections
                    .iter_mut()
                    .fold(value, |x, filter| filter.process(x))
            };
            // Recombine the mid through the same crossover so the kept bands
            // on mid and side have the same phase response.
            mid = cascade(mid, &mut self.mid_low) + cascade(mid, &mut self.mid_high);
            side = cascade(side, &mut self.side_high);
        }
        [(mid + side) as f32, (mid - side) as f32]
    }
}

fn peak(frame: Frame) -> f32 {
    frame[0].abs().max(frame[1].abs())
}

struct InterSamplePeak {
    history: [Frame; 24],
    index: usize,
}

impl InterSamplePeak {
    fn push(&mut self, frame: Frame) -> f32 {
        let i = self.index;
        self.history[i] = frame;
        self.history[i + 12] = frame;
        self.index = (i + 1) % 12;
        let window = &self.history[i + 1..i + 13];
        let mut value = peak(frame);
        for phase in TRUE_PEAK_PHASES {
            let mut forward = [0.0; 2];
            let mut reverse = [0.0; 2];
            for tap in 0..12 {
                for ch in 0..2 {
                    forward[ch] += window[tap][ch] * phase[tap];
                    reverse[ch] += window[11 - tap][ch] * phase[tap];
                }
            }
            value = value
                .max(peak(forward) / 8192.0)
                .max(peak(reverse) / 8192.0);
        }
        value
    }
}

// Leave room for the reconstruction between detector phases and file quantization.
pub(super) const PEAK_MARGIN_DB: f32 = 0.30;

pub(super) struct Limiter {
    lookahead: usize,
    ceiling: f32,
    release: f32,
    signal: VecDeque<Frame>,
    maxima: VecDeque<(usize, f32)>,
    peak_filter: InterSamplePeak,
    gain: f32,
    attack_window: Vec<f32>,
    gain_sum: f64,
    index: usize,
    pub reduction: GainReduction,
}

impl Limiter {
    pub fn new(settings: spec::Limiter, rate: u32) -> Self {
        let lookahead = rate as usize / 200; // 5 ms
        let attack_frames = lookahead / 2;
        Self {
            lookahead,
            ceiling: db_gain(settings.ceiling_dbtp - PEAK_MARGIN_DB),
            release: follow_coefficient(settings.release_ms, rate),
            signal: VecDeque::with_capacity(lookahead),
            maxima: VecDeque::with_capacity(lookahead + 1),
            peak_filter: InterSamplePeak {
                history: [[0.0; 2]; 24],
                index: 0,
            },
            gain: 1.0,
            attack_window: vec![1.0; attack_frames],
            gain_sum: attack_frames as f64,
            index: 0,
            reduction: GainReduction::default(),
        }
    }

    pub fn delay(&self) -> usize {
        self.lookahead
    }

    pub fn process(&mut self, frame: Frame) -> Option<Frame> {
        let index = self.index;
        self.index += 1;
        let value = self.peak_filter.push(frame);
        while self.maxima.back().is_some_and(|&(_, p)| p <= value) {
            self.maxima.pop_back();
        }
        if self
            .maxima
            .front()
            .is_some_and(|&(i, _)| index - i > self.lookahead)
        {
            self.maxima.pop_front();
        }
        self.maxima.push_back((index, value));
        let maximum = self.maxima[0].1;
        let required = if maximum > self.ceiling {
            self.ceiling / maximum
        } else {
            1.0
        };
        self.gain = required.min(self.gain + self.release * (1.0 - self.gain));
        let window = &mut self.attack_window;
        let slot = index % window.len();
        self.gain_sum += f64::from(self.gain) - f64::from(window[slot]);
        window[slot] = self.gain;

        let output = if index >= self.lookahead {
            let delayed = self.signal.pop_front().unwrap();
            let gain = (self.gain_sum / window.len() as f64) as f32;
            self.reduction.record(-amplitude_db(gain));
            Some(delayed.map(|sample| sample * gain))
        } else {
            None
        };
        self.signal.push_back(frame);
        output
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compressor_flushes_sidechain_and_gain_tails() {
        let mut compressor = Compressor::new(
            spec::Compressor {
                enabled: true,
                ..Default::default()
            },
            48_000,
        );
        let tiny = f32::from_bits(17);
        compressor.sidechain_lp = [tiny, -tiny];
        compressor.reduction_db = tiny;
        assert_eq!(compressor.process([0.0; 2]), [0.0; 2]);
        assert_eq!(compressor.sidechain_lp, [0.0; 2]);
        assert_eq!(compressor.reduction_db, 0.0);
    }
}
