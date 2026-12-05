// SPDX-License-Identifier: BSD-3-Clause
//! Compact, allocation-free audio analysis for the shader pipeline.
//!
//! Computes a smoothed master level, three band energies (split at 250 Hz and
//! 4 kHz) and a transient onset, once per audio block. This is the single
//! source of truth the audio worker publishes so live playback and offline
//! export drive the same picture. See `docs/AUDIO_SHADER_ANALYSIS.md`.
use crate::seance::sqrt_f32;
use crate::voice::StateVariable;
use core::f32::consts::{PI, SQRT_2};

const LOW_SPLIT_HZ: f32 = 250.0;
const HIGH_SPLIT_HZ: f32 = 4000.0;

/// `#![no_std]` rational approximation of `tan(pi * ratio)` for normalized
/// cutoff `ratio = fc / sample_rate`, clamped strictly below Nyquist.
#[inline]
fn tan_pi_ratio(ratio: f32) -> f32 {
    let x = ratio.clamp(0.0005, 0.45) * PI;
    let x2 = x * x;
    // Padé [5/4] approximation of tan(x) over [0, 0.45 * pi], max error < 0.03%.
    let num = x * (945.0 - x2 * (105.0 - x2));
    let den = 945.0 - x2 * (420.0 - 15.0 * x2);
    if den.abs() > 1e-6 {
        (num / den).max(1e-4)
    } else {
        10.0
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AudioAnalysis {
    pub level: f32,
    pub low: f32,
    pub mid: f32,
    pub high: f32,
    pub onset: f32,
}

#[derive(Clone, Debug)]
pub struct AudioAnalyzer {
    svf_low: StateVariable,
    svf_high: StateVariable,
    level: f32,
    low: f32,
    mid: f32,
    high: f32,
    reference: f32,
}

const _: () = assert!(core::mem::size_of::<AudioAnalyzer>() <= 128);

impl Default for AudioAnalyzer {
    fn default() -> Self {
        Self {
            svf_low: StateVariable::default(),
            svf_high: StateVariable::default(),
            level: 0.0,
            low: 0.0,
            mid: 0.0,
            high: 0.0,
            reference: 0.0,
        }
    }
}

impl AudioAnalyzer {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn snapshot(&self) -> AudioAnalysis {
        let clamp01 = |v: f32| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
        let level = clamp01(self.level);
        let reference = clamp01(self.reference);
        AudioAnalysis {
            level,
            low: clamp01(self.low),
            mid: clamp01(self.mid),
            high: clamp01(self.high),
            onset: ((level - reference) * 4.0).clamp(0.0, 1.0),
        }
    }

    /// Analyze one block of stereo frames. `sample_rate` selects the filter
    /// tuning; the result is smoothed across calls, so callers should feed
    /// contiguous blocks in time order.
    pub fn process(&mut self, frames: &[[f32; 2]], sample_rate: f32) -> AudioAnalysis {
        if frames.is_empty() || !sample_rate.is_finite() || sample_rate < 1_000.0 {
            return self.snapshot();
        }
        let g_low = tan_pi_ratio(LOW_SPLIT_HZ / sample_rate);
        let g_high = tan_pi_ratio(HIGH_SPLIT_HZ / sample_rate);
        let mut level = 0.0_f32;
        let mut low = 0.0_f32;
        let mut mid = 0.0_f32;
        let mut high = 0.0_f32;
        let mut finite_count = 0usize;
        for frame in frames {
            let mono = 0.5 * (frame[0] + frame[1]);
            if !mono.is_finite() {
                continue;
            }
            let mono = mono.clamp(-4.0, 4.0);
            // Butterworth damping (1/Q = sqrt(2)) avoids resonant crossover humps.
            let split_low = self.svf_low.step(mono, g_low, SQRT_2, 0.0);
            let split_high = self.svf_high.step(split_low.high, g_high, SQRT_2, 0.0);
            level += mono * mono;
            low += split_low.low * split_low.low;
            mid += split_high.low * split_high.low;
            high += split_high.high * split_high.high;
            finite_count += 1;
        }
        if finite_count == 0 {
            return self.snapshot();
        }
        let count = finite_count as f32;
        let level = sqrt_f32(level / count).clamp(0.0, 1.0);
        let low = sqrt_f32(low / count).clamp(0.0, 1.0);
        let mid = sqrt_f32(mid / count).clamp(0.0, 1.0);
        let high = sqrt_f32(high / count).clamp(0.0, 1.0);

        // One-pole smoothing at block rate: a fast follower for level/bands and
        // a much slower reference for onset detection.
        let fast = (count / (0.012 * sample_rate)).clamp(0.0, 1.0);
        let slow = (count / (0.18 * sample_rate)).clamp(0.0, 1.0);
        self.level = (self.level + fast * (level - self.level)).clamp(0.0, 1.0);
        self.low = (self.low + fast * (low - self.low)).clamp(0.0, 1.0);
        self.mid = (self.mid + fast * (mid - self.mid)).clamp(0.0, 1.0);
        self.high = (self.high + fast * (high - self.high)).clamp(0.0, 1.0);
        self.reference = (self.reference + slow * (self.level - self.reference)).clamp(0.0, 1.0);
        self.snapshot()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f32, rate: f32, frames: usize) -> Vec<[f32; 2]> {
        (0..frames)
            .map(|i| {
                let t = i as f32 / rate;
                let v = 0.7 * (t * hz * core::f32::consts::TAU).sin();
                [v, v]
            })
            .collect()
    }

    #[test]
    fn silence_is_zero_and_stays_zero() {
        let mut analyzer = AudioAnalyzer::default();
        let silent = vec![[0.0; 2]; 256];
        for _ in 0..8 {
            let a = analyzer.process(&silent, 48_000.0);
            assert_eq!(a.level, 0.0);
            assert_eq!(a.low, 0.0);
            assert_eq!(a.mid, 0.0);
            assert_eq!(a.high, 0.0);
        }
    }

    #[test]
    fn low_tone_lands_in_low_band_and_high_tone_in_high_band() {
        let mut analyzer = AudioAnalyzer::default();
        let low = tone(100.0, 48_000.0, 2048);
        let mut a = AudioAnalysis::default();
        for _ in 0..32 {
            a = analyzer.process(&low, 48_000.0);
        }
        assert!(a.low > 0.2, "low band {a:?}");
        assert!(a.low > a.high, "low tone should dominate low band {a:?}");

        analyzer.reset();
        let high = tone(8_000.0, 48_000.0, 2048);
        for _ in 0..32 {
            a = analyzer.process(&high, 48_000.0);
        }
        assert!(a.high > 0.2, "high band {a:?}");
        assert!(a.high > a.low, "high tone should dominate high band {a:?}");
    }

    #[test]
    fn onset_spikes_on_a_loud_transient() {
        let mut analyzer = AudioAnalyzer::default();
        let quiet = vec![[0.02; 2]; 256];
        for _ in 0..8 {
            analyzer.process(&quiet, 48_000.0);
        }
        let loud = tone(220.0, 48_000.0, 256);
        let a = analyzer.process(&loud, 48_000.0);
        assert!(a.onset > 0.1, "onset should rise on a transient {a:?}");
    }

    #[test]
    fn output_is_bounded_and_deterministic() {
        let frames = (0..512)
            .map(|i| {
                let t = i as f32 / 48_000.0;
                [(t * 110.0).sin(), (t * 130.0).sin()]
            })
            .collect::<Vec<_>>();
        let run = || {
            let mut analyzer = AudioAnalyzer::default();
            core::array::from_fn::<_, 16, _>(|_| analyzer.process(&frames, 48_000.0))
        };
        let first = run();
        let second = run();
        assert_eq!(first, second);
        for frame in first {
            for value in [frame.level, frame.low, frame.mid, frame.high, frame.onset] {
                assert!((0.0..=1.0).contains(&value), "{value}");
            }
        }
    }

    #[test]
    fn low_sample_rate_hot_input_and_nonfinite_frames_stay_finite_and_bounded() {
        let mut analyzer = AudioAnalyzer::default();
        let hot = vec![[2.5, -2.5], [f32::NAN, 0.5], [f32::INFINITY, 1.0], [1.8, 1.8]];
        for rate in [8_000.0_f32, 22_050.0, 48_000.0] {
            let a = analyzer.process(&hot, rate);
            for v in [a.level, a.low, a.mid, a.high, a.onset] {
                assert!(v.is_finite() && (0.0..=1.0).contains(&v), "rate={rate} val={v}");
            }
        }
        // Invalid sample rate returns unchanged snapshot without corrupting state.
        let before = analyzer.snapshot();
        assert_eq!(analyzer.process(&hot, 0.0), before);
        assert_eq!(analyzer.process(&hot, f32::NAN), before);
    }

    #[test]
    fn empty_frames_return_current_snapshot_without_advancing_state() {
        let mut analyzer = AudioAnalyzer::default();
        let loud = vec![[0.5_f32, 0.5]; 128];
        analyzer.process(&loud, 48_000.0);
        let before = analyzer.snapshot();
        let a = analyzer.process(&[], 48_000.0);
        assert_eq!(a, before);
        assert_eq!(analyzer.snapshot(), before);
    }

    #[test]
    fn invalid_sample_rates_leave_state_untouched() {
        let mut analyzer = AudioAnalyzer::default();
        let frames = vec![[0.5_f32, 0.5]; 64];
        analyzer.process(&frames, 48_000.0);
        let before = analyzer.snapshot();
        for rate in [0.0_f32, -1.0, 999.9, f32::NAN, f32::INFINITY] {
            assert_eq!(analyzer.process(&frames, rate), before, "rate={rate}");
        }
        assert_eq!(analyzer.snapshot(), before);
    }

    #[test]
    fn all_nonfinite_frames_return_snapshot_without_advancing_state() {
        let mut analyzer = AudioAnalyzer::default();
        let frames = vec![[f32::NAN, f32::NAN]; 64];
        let a = analyzer.process(&frames, 48_000.0);
        assert_eq!(a, AudioAnalysis::default());
        assert_eq!(analyzer.snapshot(), AudioAnalysis::default());
    }

    #[test]
    fn nonfinite_frames_are_skipped_while_finite_frames_are_processed() {
        let mut analyzer = AudioAnalyzer::default();
        let frames = vec![
            [f32::NAN, 0.5],
            [f32::INFINITY, f32::NEG_INFINITY],
            [0.5, 0.5],
            [f32::NAN, f32::NAN],
        ];
        let a = analyzer.process(&frames, 48_000.0);
        assert!(a.level > 0.0, "finite frame should be processed: {a:?}");
    }

    #[test]
    fn stereo_frames_are_averaged_before_analysis() {
        let mut analyzer = AudioAnalyzer::default();
        let frames = vec![[0.5_f32, -0.5]; 128];
        let a = analyzer.process(&frames, 48_000.0);
        assert_eq!(a, AudioAnalysis::default());
    }

    #[test]
    fn large_amplitude_frames_are_clamped_and_stay_bounded() {
        let mut analyzer = AudioAnalyzer::default();
        let mut frames = vec![[100.0_f32, -100.0]; 64];
        frames[1] = [50.0, 50.0];
        let a = analyzer.process(&frames, 48_000.0);
        for v in [a.level, a.low, a.mid, a.high, a.onset] {
            assert!(v.is_finite() && (0.0..=1.0).contains(&v), "{v}");
        }
    }

    #[test]
    fn minimum_valid_sample_rate_processes_finite_output() {
        let mut analyzer = AudioAnalyzer::default();
        let frames = tone(200.0, 1_000.0, 64);
        let a = analyzer.process(&frames, 1_000.0);
        for v in [a.level, a.low, a.mid, a.high, a.onset] {
            assert!(v.is_finite() && (0.0..=1.0).contains(&v), "{v}");
        }
    }

    #[test]
    fn high_sample_rate_processes_finite_output() {
        let mut analyzer = AudioAnalyzer::default();
        let frames = tone(200.0, 192_000.0, 256);
        let a = analyzer.process(&frames, 192_000.0);
        for v in [a.level, a.low, a.mid, a.high, a.onset] {
            assert!(v.is_finite() && (0.0..=1.0).contains(&v), "{v}");
        }
    }

    #[test]
    fn level_converges_toward_loudness_of_steady_signal() {
        let mut analyzer = AudioAnalyzer::default();
        let frames = tone(200.0, 48_000.0, 256);
        let mut a = AudioAnalysis::default();
        for _ in 0..16 {
            a = analyzer.process(&frames, 48_000.0);
        }
        assert!(a.level > 0.3, "steady tone should register: {a:?}");
        assert!(a.level <= 1.0);
    }

    #[test]
    fn sustained_loud_input_reference_converges_and_onset_decays() {
        let mut analyzer = AudioAnalyzer::default();
        let loud = tone(220.0, 48_000.0, 512);
        let mut last = AudioAnalysis::default();
        for _ in 0..128 {
            last = analyzer.process(&loud, 48_000.0);
        }
        assert!(last.level > 0.0);
        assert!(
            last.onset < 0.1,
            "reference should catch up on sustained input {last:?}"
        );
    }

    #[test]
    fn onset_is_zero_on_silence() {
        let mut analyzer = AudioAnalyzer::default();
        let silent = vec![[0.0; 2]; 256];
        for _ in 0..4 {
            let a = analyzer.process(&silent, 48_000.0);
            assert_eq!(a.onset, 0.0);
        }
    }

    #[test]
    fn reset_returns_analyzer_to_default_state_and_is_idempotent() {
        let mut analyzer = AudioAnalyzer::default();
        let frames = tone(220.0, 48_000.0, 256);
        for _ in 0..4 {
            analyzer.process(&frames, 48_000.0);
        }
        assert_ne!(analyzer.snapshot(), AudioAnalysis::default());
        analyzer.reset();
        assert_eq!(analyzer.snapshot(), AudioAnalysis::default());
        analyzer.reset();
        assert_eq!(analyzer.snapshot(), AudioAnalysis::default());
    }

    #[test]
    fn snapshot_clamps_nonfinite_internal_state_to_zero() {
        let mut analyzer = AudioAnalyzer::default();
        analyzer.level = f32::NAN;
        analyzer.low = f32::INFINITY;
        analyzer.mid = -1.0;
        analyzer.high = f32::NEG_INFINITY;
        analyzer.reference = 0.5;
        let a = analyzer.snapshot();
        assert_eq!(a.level, 0.0);
        assert_eq!(a.low, 0.0);
        assert_eq!(a.mid, 0.0);
        assert_eq!(a.high, 0.0);
        assert_eq!(a.onset, 0.0);
    }

    #[test]
    fn snapshot_onset_uses_documented_formula_and_clamps_to_unit_range() {
        let mut analyzer = AudioAnalyzer::default();
        analyzer.level = 0.9;
        analyzer.reference = 0.5;
        assert_eq!(analyzer.snapshot().onset, 1.0); // (0.9 - 0.5) * 4 = 1.6 -> 1.0
        analyzer.reference = 0.85;
        assert!((analyzer.snapshot().onset - 0.2).abs() < 1e-6); // (0.9 - 0.85) * 4 = 0.2
        analyzer.level = 0.1;
        analyzer.reference = 0.4;
        assert_eq!(analyzer.snapshot().onset, 0.0); // negative -> 0.0
    }
}
