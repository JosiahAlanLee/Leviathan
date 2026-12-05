// SPDX-License-Identifier: BSD-3-Clause
// Original clean-room optical slit & contour X/Y audio reader.
//
// Assembled strictly from first principles: double-buffered stereo wavetable /
// vector-beam scanning with smooth frame crossfading, DC blocking, warm
// two-pole lowpass smoothing, and soft output saturation. Zero heap allocations
// and `#![no_std]` compatible on the real-time audio path.

use crate::fast_tanh;

/// Number of stereo samples stored per visual scan frame (`128`).
pub const OPTICAL_TABLE_LEN: usize = 128;

/// Visual-to-audio optical scanning mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OpticalMode {
    /// Variable-density vertical optical slit scanner (stereo left/right slits).
    #[default]
    Slit,
    /// Iso-luminance contour X/Y beam scanner (stereo oscilloscope trace).
    ContourXY,
    /// Balanced blend of vertical optical slit and contour X/Y beam.
    Hybrid,
}

impl OpticalMode {
    pub const ALL: [Self; 3] = [Self::Slit, Self::ContourXY, Self::Hybrid];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Slit => "Optical Slit",
            Self::ContourXY => "Contour X/Y",
            Self::Hybrid => "Hybrid",
        }
    }
}

/// Real-time parameters for the optical visual-to-audio reader.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OpticalParams {
    pub enabled: bool,
    pub mode: OpticalMode,
    /// Output mix gain in `[0.0, 1.0]`.
    pub gain: f32,
    /// Fundamental table scan frequency in Hz (`[20.0, 440.0]`; `60.0` = 1:1 with 60 Hz video).
    pub scan_hz: f32,
    /// Warm optical-cell lowpass cutoff in Hz (`[250.0, 8000.0]`).
    pub tone_hz: f32,
    /// Horizontal slit center position in `[0.0, 1.0]`.
    pub slit_x: f32,
    /// Half-width stereo slit separation in `[0.0, 0.45]`.
    pub slit_spread: f32,
    /// Iso-luminance threshold for contour X/Y tracing in `[0.05, 0.95]`.
    pub threshold: f32,
}

impl Default for OpticalParams {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: OpticalMode::Slit,
            gain: 0.35,
            scan_hz: 60.0,
            tone_hz: 2_800.0,
            slit_x: 0.5,
            slit_spread: 0.08,
            threshold: 0.42,
        }
    }
}

impl OpticalParams {
    /// Returns a finite, range-clamped copy safe for DSP and GPU scanning.
    #[inline]
    pub fn sanitized(self) -> Self {
        let clamp_or = |v: f32, lo: f32, hi: f32, fallback: f32| {
            if v.is_finite() {
                v.clamp(lo, hi)
            } else {
                fallback
            }
        };
        Self {
            enabled: self.enabled,
            mode: self.mode,
            gain: clamp_or(self.gain, 0.0, 1.0, 0.35),
            scan_hz: clamp_or(self.scan_hz, 20.0, 440.0, 60.0),
            tone_hz: clamp_or(self.tone_hz, 250.0, 8_000.0, 2_800.0),
            slit_x: clamp_or(self.slit_x, 0.0, 1.0, 0.5),
            slit_spread: clamp_or(self.slit_spread, 0.0, 0.45, 0.08),
            threshold: clamp_or(self.threshold, 0.05, 0.95, 0.42),
        }
    }
}

/// Fixed-size `Copy` stereo frame transferred lock-free from the visual scanner to RT audio.
#[derive(Clone, Copy, Debug)]
pub struct OpticalWaveFrame {
    pub left: [f32; OPTICAL_TABLE_LEN],
    pub right: [f32; OPTICAL_TABLE_LEN],
    pub energy: f32,
    pub contour_points: u16,
}

impl Default for OpticalWaveFrame {
    fn default() -> Self {
        Self {
            left: [0.0; OPTICAL_TABLE_LEN],
            right: [0.0; OPTICAL_TABLE_LEN],
            energy: 0.0,
            contour_points: 0,
        }
    }
}

/// Zero-allocation `#![no_std]` stereo optical wavetable & X/Y beam synthesizer.
#[derive(Clone, Debug)]
pub struct OpticalReaderSynth {
    params: OpticalParams,
    prev_l: [f32; OPTICAL_TABLE_LEN],
    prev_r: [f32; OPTICAL_TABLE_LEN],
    curr_l: [f32; OPTICAL_TABLE_LEN],
    curr_r: [f32; OPTICAL_TABLE_LEN],
    fade: f32,
    phase: f32,
    smooth_gain: f32,
    freshness: f32,
    has_frame: bool,
    dc_x: [f32; 2],
    dc_y: [f32; 2],
    lp1: [f32; 2],
    lp2: [f32; 2],
}

impl Default for OpticalReaderSynth {
    fn default() -> Self {
        Self::new()
    }
}

impl OpticalReaderSynth {
    pub fn new() -> Self {
        Self {
            params: OpticalParams::default(),
            prev_l: [0.0; OPTICAL_TABLE_LEN],
            prev_r: [0.0; OPTICAL_TABLE_LEN],
            curr_l: [0.0; OPTICAL_TABLE_LEN],
            curr_r: [0.0; OPTICAL_TABLE_LEN],
            fade: 1.0,
            phase: 0.0,
            smooth_gain: 0.0,
            freshness: 0.0,
            has_frame: false,
            dc_x: [0.0; 2],
            dc_y: [0.0; 2],
            lp1: [0.0; 2],
            lp2: [0.0; 2],
        }
    }

    #[inline]
    pub fn set_params(&mut self, params: OpticalParams) {
        self.params = params.sanitized();
    }

    #[inline]
    pub fn params(&self) -> OpticalParams {
        self.params
    }

    /// Resets filter states and fades to silence without deallocating.
    pub fn reset(&mut self) {
        self.prev_l = [0.0; OPTICAL_TABLE_LEN];
        self.prev_r = [0.0; OPTICAL_TABLE_LEN];
        self.curr_l = [0.0; OPTICAL_TABLE_LEN];
        self.curr_r = [0.0; OPTICAL_TABLE_LEN];
        self.fade = 1.0;
        self.phase = 0.0;
        self.smooth_gain = 0.0;
        self.freshness = 0.0;
        self.has_frame = false;
        self.dc_x = [0.0; 2];
        self.dc_y = [0.0; 2];
        self.lp1 = [0.0; 2];
        self.lp2 = [0.0; 2];
    }

    /// Installs a freshly scanned visual frame and begins a click-free crossfade.
    pub fn push_frame(&mut self, frame: OpticalWaveFrame) {
        self.prev_l = self.curr_l;
        self.prev_r = self.curr_r;
        for i in 0..OPTICAL_TABLE_LEN {
            let l = frame.left[i];
            let r = frame.right[i];
            self.curr_l[i] = if l.is_finite() { l.clamp(-1.5, 1.5) } else { 0.0 };
            self.curr_r[i] = if r.is_finite() { r.clamp(-1.5, 1.5) } else { 0.0 };
        }
        self.fade = if self.has_frame { 0.0 } else { 1.0 };
        self.has_frame = true;
        self.freshness = 1.0;
    }

    #[inline]
    fn sample_table(table: &[f32; OPTICAL_TABLE_LEN], phase_unit: f32) -> f32 {
        let len_f = OPTICAL_TABLE_LEN as f32;
        let pos = phase_unit * len_f;
        let idx0 = (pos as usize) & (OPTICAL_TABLE_LEN - 1);
        let idx1 = (idx0 + 1) & (OPTICAL_TABLE_LEN - 1);
        let frac = pos - (idx0 as f32);
        table[idx0] + (table[idx1] - table[idx0]) * frac
    }

    /// Generates one stereo audio sample at `sample_rate` Hz. Zero allocations.
    #[inline]
    pub fn next_sample(&mut self, sample_rate: f32) -> (f32, f32) {
        let sr = if sample_rate.is_finite() && sample_rate >= 8_000.0 {
            sample_rate
        } else {
            48_000.0
        };

        // Smooth gain ramp (~12 ms) and freshness hold-decay (~0.6 s if video pauses).
        let gain_alpha = (1.0 / (sr * 0.012)).clamp(1e-5, 0.1);
        let target_gain = if self.params.enabled && self.has_frame {
            self.params.gain * self.freshness
        } else {
            0.0
        };
        self.smooth_gain += gain_alpha * (target_gain - self.smooth_gain);
        if self.smooth_gain < 1e-6 && target_gain == 0.0 {
            self.smooth_gain = 0.0;
            return (0.0, 0.0);
        }

        if self.freshness > 0.0 {
            let decay = 1.0 / (sr * 0.65);
            self.freshness = (self.freshness - decay).max(0.0);
        }

        // Advance frame crossfade over ~10 ms to avoid stepping discontinuities at 60 Hz.
        if self.fade < 1.0 {
            let fade_step = (1.0 / (sr * 0.010)).clamp(1e-4, 0.25);
            self.fade = (self.fade + fade_step).min(1.0);
        }

        let phase_inc = (self.params.scan_hz / sr).clamp(1e-5, 0.25);
        let p = self.phase;
        self.phase += phase_inc;
        if self.phase >= 1.0 {
            self.phase -= 1.0;
        }

        // Equal-power-like smoothstep crossfade between previous and current visual frame.
        let t = self.fade * self.fade * (3.0 - 2.0 * self.fade);
        let raw_l = Self::sample_table(&self.prev_l, p) * (1.0 - t)
            + Self::sample_table(&self.curr_l, p) * t;
        let raw_r = Self::sample_table(&self.prev_r, p) * (1.0 - t)
            + Self::sample_table(&self.curr_r, p) * t;

        // Per-channel DC blocker (~20 Hz HPF) + cascaded warm 2-pole lowpass (optical cell response).
        let dc_r = (1.0 - (core::f32::consts::TAU * 20.0 / sr)).clamp(0.95, 0.9995);
        let lp_a = (core::f32::consts::TAU * self.params.tone_hz / sr).clamp(0.002, 0.65);
        let lp_alpha = lp_a / (1.0 + lp_a);

        let inputs = [raw_l, raw_r];
        let mut out = [0.0_f32; 2];
        for ch in 0..2 {
            let x = inputs[ch];
            let dc = x - self.dc_x[ch] + dc_r * self.dc_y[ch];
            self.dc_x[ch] = x;
            self.dc_y[ch] = if dc.abs() < 1e-15 { 0.0 } else { dc };

            self.lp1[ch] += lp_alpha * (self.dc_y[ch] - self.lp1[ch]);
            self.lp2[ch] += lp_alpha * (self.lp1[ch] - self.lp2[ch]);
            if self.lp1[ch].abs() < 1e-15 {
                self.lp1[ch] = 0.0;
            }
            if self.lp2[ch].abs() < 1e-15 {
                self.lp2[ch] = 0.0;
            }

            // Soft optical saturation keeps peaks comfortable and bounded.
            out[ch] = fast_tanh(self.lp2[ch] * 1.15) * self.smooth_gain;
        }

        (out[0], out[1])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_or_unfed_reader_outputs_exact_silence() {
        let mut synth = OpticalReaderSynth::new();
        for _ in 0..256 {
            assert_eq!(synth.next_sample(48_000.0), (0.0, 0.0));
        }
        synth.set_params(OpticalParams {
            enabled: true,
            ..OpticalParams::default()
        });
        for _ in 0..256 {
            assert_eq!(synth.next_sample(48_000.0), (0.0, 0.0));
        }
    }

    #[test]
    fn optical_synth_tracks_stereo_wave_smoothly_and_sanitizes_non_finite_inputs() {
        let mut synth = OpticalReaderSynth::new();
        synth.set_params(OpticalParams {
            enabled: true,
            gain: f32::NAN,
            scan_hz: f32::INFINITY,
            tone_hz: -10.0,
            ..OpticalParams::default()
        });
        assert!(synth.params().gain.is_finite());
        assert!(synth.params().scan_hz.is_finite());
        assert!(synth.params().tone_hz >= 250.0);

        synth.set_params(OpticalParams {
            enabled: true,
            gain: 0.6,
            scan_hz: 120.0,
            tone_hz: 3_200.0,
            ..OpticalParams::default()
        });

        let mut frame = OpticalWaveFrame::default();
        for i in 0..OPTICAL_TABLE_LEN {
            let angle = (i as f32 / OPTICAL_TABLE_LEN as f32) * core::f32::consts::TAU;
            frame.left[i] = angle.sin();
            frame.right[i] = angle.cos();
        }
        frame.left[3] = f32::NAN;
        frame.right[7] = f32::INFINITY;
        frame.energy = 0.8;
        synth.push_frame(frame);

        let mut peak_l = 0.0_f32;
        let mut peak_r = 0.0_f32;
        let mut max_step = 0.0_f32;
        let mut prev = (0.0_f32, 0.0_f32);
        for _ in 0..2400 {
            let s = synth.next_sample(48_000.0);
            assert!(s.0.is_finite() && s.1.is_finite());
            peak_l = peak_l.max(s.0.abs());
            peak_r = peak_r.max(s.1.abs());
            max_step = max_step.max((s.0 - prev.0).abs()).max((s.1 - prev.1).abs());
            prev = s;
        }
        assert!(peak_l > 0.25 && peak_l <= 0.75, "peak_l={peak_l}");
        assert!(peak_r > 0.25 && peak_r <= 0.75, "peak_r={peak_r}");
        assert!(max_step < 0.08, "unexpected click step={max_step}");
    }

    #[test]
    fn freshness_decays_to_silence_when_video_frames_stop() {
        let mut synth = OpticalReaderSynth::new();
        synth.set_params(OpticalParams {
            enabled: true,
            gain: 0.5,
            scan_hz: 110.0,
            tone_hz: 3_000.0,
            ..OpticalParams::default()
        });
        let mut frame = OpticalWaveFrame::default();
        for i in 0..OPTICAL_TABLE_LEN {
            let phase = (i as f32 / OPTICAL_TABLE_LEN as f32) * core::f32::consts::TAU;
            frame.left[i] = phase.sin();
            frame.right[i] = phase.sin();
        }
        synth.push_frame(frame);
        for _ in 0..48_000 {
            let _ = synth.next_sample(48_000.0);
        }
        let tail = synth.next_sample(48_000.0);
        assert!(tail.0.abs() < 1e-4 && tail.1.abs() < 1e-4, "tail={tail:?}");
    }
}
