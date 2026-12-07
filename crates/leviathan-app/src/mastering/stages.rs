// SPDX-License-Identifier: BSD-3-Clause
use super::{amplitude_db, db_gain, spec, Frame};
use crate::probes::GainReduction;
use leviathan_dsp::audio_analysis::TRUE_PEAK_PHASES;
use std::collections::VecDeque;

pub(super) fn follow_coefficient(ms: f32, rate: u32) -> f32 {
    1.0 - (-1_000.0 / (ms * rate as f32)).exp()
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
