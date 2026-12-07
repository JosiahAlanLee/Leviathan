// SPDX-License-Identifier: BSD-3-Clause
//! Shared zero-lookahead compressor and stereo filters.
use core::f32::consts::TAU;

type Frame = [f32; 2];

fn exp(x: f32) -> f32 {
    #[cfg(any(feature = "std", test))]
    return x.exp();
    #[cfg(not(any(feature = "std", test)))]
    {
        crate::seance::exp_f32(x)
    }
}

fn amplitude_db(gain: f32) -> f32 {
    let gain = gain.max(1e-9);
    #[cfg(any(feature = "std", test))]
    return 20.0 * gain.log10();
    #[cfg(not(any(feature = "std", test)))]
    {
        (20.0 * core::f32::consts::LOG10_2) * crate::seance::log2_f32(gain)
    }
}

fn db_gain(db: f32) -> f32 {
    #[cfg(any(feature = "std", test))]
    return 10.0_f32.powf(db / 20.0);
    #[cfg(not(any(feature = "std", test)))]
    {
        crate::seance::exp2_f32(db * (core::f32::consts::LOG2_10 / 20.0))
    }
}

fn flush_tail(sample: f32) -> f32 {
    if sample.abs() < 1e-20 {
        0.0
    } else {
        sample
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CompressorParams {
    pub enabled: bool,
    pub threshold_dbfs: f32,
    pub ratio: f32,
    pub knee_db: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    pub sidechain_hpf_hz: f32,
    pub makeup_db: f32,
    pub mix: f32,
}

impl Default for CompressorParams {
    fn default() -> Self {
        Self {
            enabled: false,
            threshold_dbfs: -12.0,
            ratio: 2.0,
            knee_db: 6.0,
            attack_ms: 15.0,
            release_ms: 120.0,
            sidechain_hpf_hz: 80.0,
            makeup_db: 0.0,
            mix: 1.0,
        }
    }
}

impl CompressorParams {
    pub fn is_valid(self) -> bool {
        (-60.0..=0.0).contains(&self.threshold_dbfs)
            && (1.0..=20.0).contains(&self.ratio)
            && (0.0..=24.0).contains(&self.knee_db)
            && (0.1..=300.0).contains(&self.attack_ms)
            && (5.0..=2_000.0).contains(&self.release_ms)
            && (0.0..=500.0).contains(&self.sidechain_hpf_hz)
            && (-24.0..=24.0).contains(&self.makeup_db)
            && (0.0..=1.0).contains(&self.mix)
    }

    fn active(self) -> bool {
        self.enabled && self.mix != 0.0
    }
}

#[derive(Default)]
pub struct Compressor {
    settings: CompressorParams,
    attack: f32,
    release: f32,
    hpf_coefficient: f32,
    sidechain_lp: Frame,
    makeup: f32,
    reduction_db: f32,
}

impl Compressor {
    pub fn new(settings: CompressorParams, rate: f32) -> Self {
        let follow_coefficient = |ms| 1.0 - exp(-1_000.0 / (ms * rate));
        Self {
            settings,
            attack: follow_coefficient(settings.attack_ms),
            release: follow_coefficient(settings.release_ms),
            hpf_coefficient: 1.0 - exp(-TAU * settings.sidechain_hpf_hz / rate),
            makeup: db_gain(settings.makeup_db),
            ..Default::default()
        }
    }

    pub(crate) fn configure(&mut self, settings: CompressorParams, rate: f32) {
        if settings == self.settings {
            return;
        }
        let mut next = Self::new(settings, rate);
        if self.settings.active() && settings.active() {
            next.reduction_db = self.reduction_db;
            if self.settings.sidechain_hpf_hz == settings.sidechain_hpf_hz {
                next.sidechain_lp = self.sidechain_lp;
            }
        }
        *self = next;
    }

    pub(crate) fn reset(&mut self) {
        self.sidechain_lp = [0.0; 2];
        self.reduction_db = 0.0;
    }

    /// Linked detector attenuation in dB, before makeup and dry/wet mix.
    pub fn reduction_db(&self) -> f32 {
        self.reduction_db
    }

    pub fn process(&mut self, frame: Frame) -> Frame {
        self.process_with_detector(frame, frame)
    }

    pub fn process_with_detector(&mut self, frame: Frame, mut detector: Frame) -> Frame {
        let settings = self.settings;
        if !settings.active() {
            return frame;
        }
        if settings.sidechain_hpf_hz > 0.0 {
            for (sample, lp) in detector.iter_mut().zip(&mut self.sidechain_lp) {
                *lp = flush_tail(*lp + self.hpf_coefficient * (*sample - *lp));
                *sample -= *lp;
            }
        }
        let peak = detector[0].abs().max(detector[1].abs());
        let above = amplitude_db(peak) - settings.threshold_dbfs;
        let half_knee = settings.knee_db * 0.5;
        let knee = if above <= -half_knee {
            0.0
        } else if above < half_knee {
            let offset = above + half_knee;
            offset * offset / (2.0 * settings.knee_db)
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
        let wet_gain = db_gain(-self.reduction_db) * self.makeup;
        let gain = (1.0 - settings.mix) + settings.mix * wet_gain;
        frame.map(|s| s * gain)
    }
}

fn warp(hz: f32, rate: f32) -> f64 {
    let hz = hz.min(rate * 0.49);
    #[cfg(any(feature = "std", test))]
    return (core::f64::consts::PI * f64::from(hz) / f64::from(rate)).tan();
    #[cfg(not(any(feature = "std", test)))]
    {
        let (sine, cosine) = crate::seance::sin_cos_turns(hz / (2.0 * rate));
        f64::from(sine) / f64::from(cosine)
    }
}

#[derive(Clone, Copy, Default)]
struct Section {
    b: [f64; 3],
    a: [f64; 2],
}

impl Section {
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
        }
    }

    fn process(&self, input: f64, z: &mut [f64; 2]) -> f64 {
        let output = self.b[0] * input + z[0];
        *z = [
            self.b[1] * input - self.a[0] * output + z[1],
            self.b[2] * input - self.a[1] * output,
        ]
        .map(|z| if z.abs() < 1e-30 { 0.0 } else { z });
        output
    }
}

// Q values of the two fourth-order Butterworth sections.
const BUTTERWORTH_4_Q: [f64; 2] = [0.541_196_100_146_197, 1.306_562_964_876_377];
type CrossoverState = [[f64; 2]; 4];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StereoParams {
    pub enabled: bool,
    pub width_pct: f32,
    pub bass_mono: bool,
    pub crossover_hz: f32,
}

impl Default for StereoParams {
    fn default() -> Self {
        Self {
            enabled: false,
            width_pct: 100.0,
            bass_mono: false,
            crossover_hz: 120.0,
        }
    }
}

impl StereoParams {
    pub fn is_valid(self) -> bool {
        (0.0..=200.0).contains(&self.width_pct) && (20.0..=500.0).contains(&self.crossover_hz)
    }
}

#[derive(Default)]
pub struct Stereo {
    settings: StereoParams,
    low: [Section; 2],
    high: [Section; 2],
    mid_low: CrossoverState,
    mid_high: CrossoverState,
    side_high: CrossoverState,
}

impl Stereo {
    pub fn new(settings: StereoParams, rate: f32) -> Self {
        let mut stereo = Self::default();
        stereo.configure(settings, rate);
        stereo
    }

    pub(crate) fn configure(&mut self, settings: StereoParams, rate: f32) {
        let old = self.settings;
        let crossover_changed = old.crossover_hz != settings.crossover_hz;
        if settings.enabled
            && settings.bass_mono
            && (!old.enabled || !old.bass_mono || crossover_changed)
        {
            // Square a fourth-order Butterworth in each complementary branch.
            let warp = warp(settings.crossover_hz, rate);
            self.low = BUTTERWORTH_4_Q.map(|q| Section::new(warp, q, false));
            self.high = BUTTERWORTH_4_Q.map(|q| Section::new(warp, q, true));
            self.reset();
        }
        self.settings = settings;
    }

    pub(crate) fn reset(&mut self) {
        self.mid_low = Default::default();
        self.mid_high = Default::default();
        self.side_high = Default::default();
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
            let cascade = |value, sections: &[Section; 2], state: &mut CrossoverState| {
                sections
                    .iter()
                    .cycle()
                    .zip(state)
                    .fold(value, |x, (filter, z)| filter.process(x, z))
            };
            // Match the crossover phase in the mid and remaining side bands.
            mid = cascade(mid, &self.low, &mut self.mid_low)
                + cascade(mid, &self.high, &mut self.mid_high);
            side = cascade(side, &self.high, &mut self.side_high);
        }
        [(mid + side) as f32, (mid - side) as f32]
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HighPassParams {
    pub enabled: bool,
    pub frequency_hz: f32,
    pub slope_db_per_octave: u8,
}

impl Default for HighPassParams {
    fn default() -> Self {
        Self {
            enabled: false,
            frequency_hz: 30.0,
            slope_db_per_octave: 12,
        }
    }
}

impl HighPassParams {
    pub fn is_valid(self) -> bool {
        (10.0..=22_000.0).contains(&self.frequency_hz)
            && matches!(self.slope_db_per_octave, 12 | 24)
    }
}

#[derive(Default)]
pub(crate) struct HighPass {
    settings: HighPassParams,
    filters: [Section; 2],
    state: [[[f64; 2]; 2]; 2],
}

impl HighPass {
    pub(crate) fn configure(&mut self, settings: HighPassParams, rate: f32) {
        if settings == self.settings {
            return;
        }
        self.settings = settings;
        self.reset();
        if settings.enabled {
            let warp = warp(settings.frequency_hz, rate);
            self.filters = if settings.slope_db_per_octave == 24 {
                BUTTERWORTH_4_Q.map(|q| Section::new(warp, q, true))
            } else {
                [
                    Section::new(warp, core::f64::consts::FRAC_1_SQRT_2, true),
                    Section::default(),
                ]
            };
        }
    }

    pub(crate) fn reset(&mut self) {
        self.state = Default::default();
    }

    pub(crate) fn process(&mut self, frame: Frame) -> Frame {
        if !self.settings.enabled {
            return frame;
        }
        core::array::from_fn(|channel| {
            let [first, second] = &mut self.state[channel];
            let filtered = self.filters[0].process(f64::from(frame[channel]), first);
            if self.settings.slope_db_per_octave == 24 {
                self.filters[1].process(filtered, second) as f32
            } else {
                filtered as f32
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compressor_flushes_sidechain_and_gain_tails() {
        let mut compressor = Compressor::new(
            CompressorParams {
                enabled: true,
                ..Default::default()
            },
            48_000.0,
        );
        let tiny = f32::from_bits(17);
        compressor.sidechain_lp = [tiny, -tiny];
        compressor.reduction_db = tiny;
        assert_eq!(compressor.process([0.0; 2]), [0.0; 2]);
        assert_eq!(compressor.sidechain_lp, [0.0; 2]);
        assert_eq!(compressor.reduction_db, 0.0);
    }
}
