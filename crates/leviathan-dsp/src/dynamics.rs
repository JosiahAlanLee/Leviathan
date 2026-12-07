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

#[derive(Default)]
struct Ramp {
    value: f64,
    target: f64,
    step: f64,
    remaining: u32,
}

impl Ramp {
    fn set(&mut self, target: f64, rate: f32, snap: bool) {
        if target != self.target {
            self.target = target;
            self.remaining = (rate * 0.005) as u32;
            self.remaining = self.remaining.max(1);
            self.step = (target - self.value) / f64::from(self.remaining);
        }
        if snap {
            self.reset();
        }
    }

    fn reset(&mut self) {
        self.value = self.target;
        self.remaining = 0;
    }

    fn next(&mut self) -> f64 {
        if self.remaining != 0 {
            self.remaining -= 1;
            self.value = if self.remaining == 0 {
                self.target
            } else {
                self.value + self.step
            };
        }
        self.value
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
        self.invalid_field().is_none()
    }

    pub(crate) fn invalid_field(self) -> Option<&'static str> {
        [
            ("compressor.threshold_dbfs", self.threshold_dbfs, -60.0, 0.0),
            ("compressor.ratio", self.ratio, 1.0, 20.0),
            ("compressor.knee_db", self.knee_db, 0.0, 24.0),
            ("compressor.attack_ms", self.attack_ms, 0.1, 300.0),
            ("compressor.release_ms", self.release_ms, 5.0, 2_000.0),
            (
                "compressor.sidechain_hpf_hz",
                self.sidechain_hpf_hz,
                0.0,
                500.0,
            ),
            ("compressor.makeup_db", self.makeup_db, -24.0, 24.0),
            ("compressor.mix", self.mix, 0.0, 1.0),
        ]
        .into_iter()
        .find_map(|(field, value, min, max)| (!(min..=max).contains(&value)).then_some(field))
    }
}

#[derive(Default)]
pub struct Compressor {
    settings: CompressorParams,
    attack: f32,
    release: f32,
    hpf_coefficient: Ramp,
    hpf_mix: Ramp,
    sidechain_lp: Frame,
    makeup: Ramp,
    mix: Ramp,
    reduction_db: f32,
    detector_peak: f32,
}

impl Compressor {
    pub fn new(settings: CompressorParams, rate: f32) -> Self {
        let mut compressor = Self::default();
        compressor.configure(settings, rate);
        compressor
    }

    pub(crate) fn configure(&mut self, settings: CompressorParams, rate: f32) {
        if settings == self.settings {
            return;
        }
        let snap = !self.settings.enabled || !settings.enabled;
        let follow_coefficient = |ms| 1.0 - exp(-1_000.0 / (ms * rate));
        self.attack = follow_coefficient(settings.attack_ms);
        self.release = follow_coefficient(settings.release_ms);
        let hpf = 1.0 - exp(-TAU * settings.sidechain_hpf_hz / rate);
        if settings.sidechain_hpf_hz > 0.0 {
            self.hpf_coefficient.set(f64::from(hpf), rate, snap);
        }
        self.hpf_mix.set(
            f64::from(u8::from(settings.sidechain_hpf_hz > 0.0)),
            rate,
            snap,
        );
        self.makeup
            .set(f64::from(db_gain(settings.makeup_db)), rate, snap);
        self.mix.set(f64::from(settings.mix), rate, snap);
        if snap {
            self.reset();
        }
        self.settings = settings;
    }

    pub(crate) fn reset(&mut self) {
        self.sidechain_lp = [0.0; 2];
        self.reduction_db = 0.0;
        self.detector_peak = 0.0;
        self.hpf_coefficient.reset();
        self.hpf_mix.reset();
        self.makeup.reset();
        self.mix.reset();
    }

    pub(crate) fn detector_peak(&self) -> f32 {
        self.detector_peak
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
        if !settings.enabled {
            return frame;
        }
        let hpf = self.hpf_coefficient.next() as f32;
        let hpf_mix = self.hpf_mix.next() as f32;
        if hpf_mix > 0.0 {
            for (sample, lp) in detector.iter_mut().zip(&mut self.sidechain_lp) {
                *lp = flush_tail(*lp + hpf * (*sample - *lp));
                *sample -= *lp * hpf_mix;
            }
        }
        self.detector_peak = detector[0].abs().max(detector[1].abs());
        let mix = self.mix.next() as f32;
        let makeup = self.makeup.next() as f32;
        if mix == 0.0 {
            self.reduction_db = 0.0;
            return frame;
        }
        let above = amplitude_db(self.detector_peak) - settings.threshold_dbfs;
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
        let wet_gain = db_gain(-self.reduction_db) * makeup;
        let gain = (1.0 - mix) + mix * wet_gain;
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
    g: f64,
    damping: f64,
    inverse: f64,
}

impl Section {
    fn new(g: f64, damping: f64) -> Self {
        Self {
            g,
            damping,
            inverse: (1.0 + g * (g + damping)).recip(),
        }
    }

    fn process(&self, input: f64, state: &mut [f64; 2]) -> f64 {
        // Trapezoidal state-variable high-pass. The integrator state stays
        // meaningful as cutoff or damping changes.
        let [band_state, low_state] = *state;
        let high = (input - (self.damping + self.g) * band_state - low_state) * self.inverse;
        let band = band_state + self.g * high;
        let low = low_state + self.g * band;
        *state = [2.0 * band - band_state, 2.0 * low - low_state].map(|value| {
            if value.abs() < 1e-30 {
                0.0
            } else {
                value
            }
        });
        high
    }
}

// Reciprocals of the two fourth-order Butterworth section Qs.
const BUTTERWORTH_4_DAMPING: [f64; 2] = [1.847_759_065_022_574, 0.765_366_864_730_180];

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
        self.invalid_field().is_none()
    }

    pub(crate) fn invalid_field(self) -> Option<&'static str> {
        if !(0.0..=200.0).contains(&self.width_pct) {
            Some("width.width_pct")
        } else if !(20.0..=500.0).contains(&self.crossover_hz) {
            Some("width.crossover_hz")
        } else {
            None
        }
    }
}

#[derive(Default)]
pub struct Stereo {
    settings: StereoParams,
    width: Ramp,
    cutoff: Ramp,
    filter_cutoff: f64,
    high: [Section; 2],
    side_high: [[f64; 2]; 4],
}

impl Stereo {
    pub fn new(settings: StereoParams, rate: f32) -> Self {
        let mut stereo = Self::default();
        stereo.configure(settings, rate);
        stereo
    }

    pub(crate) fn configure(&mut self, settings: StereoParams, rate: f32) {
        let old = self.settings;
        if settings == old {
            return;
        }
        self.width.set(
            f64::from(settings.width_pct),
            rate,
            !old.enabled || !settings.enabled,
        );
        if settings.enabled && settings.bass_mono {
            self.cutoff.set(
                warp(settings.crossover_hz, rate),
                rate,
                !old.enabled || !old.bass_mono,
            );
        }
        self.settings = settings;
    }

    pub(crate) fn reset(&mut self) {
        self.width.reset();
        self.cutoff.reset();
        self.side_high = Default::default();
    }

    pub fn process(&mut self, frame: Frame) -> Frame {
        let settings = self.settings;
        if !settings.enabled {
            return frame;
        }
        let width = self.width.next();
        if !settings.bass_mono && width == 100.0 {
            return frame;
        }
        let [l, r] = frame.map(f64::from);
        let mid = (l + r) * 0.5;
        let mut side = (l - r) * 0.5;
        if settings.bass_mono {
            let cutoff = self.cutoff.next();
            if cutoff != self.filter_cutoff {
                self.high = BUTTERWORTH_4_DAMPING.map(|damping| Section::new(cutoff, damping));
                self.filter_cutoff = cutoff;
            }
            // Two cascaded fourth-order Butterworth high-passes preserve the
            // existing side response. The mid never enters the filter.
            for (filter, state) in self.high.iter().cycle().zip(&mut self.side_high) {
                side = filter.process(side, state);
            }
        }
        side = side * width * 0.01;
        if side == 0.0 && frame[0].to_bits() == frame[1].to_bits() {
            return frame;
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
        self.invalid_field().is_none()
    }

    pub(crate) fn invalid_field(self) -> Option<&'static str> {
        if !(10.0..=22_000.0).contains(&self.frequency_hz) {
            Some("high_pass.frequency_hz")
        } else if !matches!(self.slope_db_per_octave, 12 | 24) {
            Some("high_pass.slope_db_per_octave")
        } else {
            None
        }
    }
}

#[derive(Default)]
pub(crate) struct HighPass {
    settings: HighPassParams,
    cutoff: Ramp,
    steep: Ramp,
    filter_cutoff: f64,
    filter_steep: f64,
    filters: [Section; 2],
    state: [[[f64; 2]; 2]; 2],
}

impl HighPass {
    pub(crate) fn configure(&mut self, settings: HighPassParams, rate: f32) {
        if settings == self.settings {
            return;
        }
        let snap = !self.settings.enabled || !settings.enabled;
        if settings.enabled {
            self.cutoff
                .set(warp(settings.frequency_hz, rate), rate, snap);
            self.steep.set(
                f64::from(u8::from(settings.slope_db_per_octave == 24)),
                rate,
                snap,
            );
        }
        self.settings = settings;
    }

    pub(crate) fn reset(&mut self) {
        self.cutoff.reset();
        self.steep.reset();
        self.state = Default::default();
    }

    pub(crate) fn process(&mut self, frame: Frame) -> Frame {
        if !self.settings.enabled {
            return frame;
        }
        let cutoff = self.cutoff.next();
        let steep = self.steep.next();
        if cutoff != self.filter_cutoff || steep != self.filter_steep {
            let [first, second] = BUTTERWORTH_4_DAMPING;
            let shallow = core::f64::consts::SQRT_2;
            self.filters = [
                Section::new(cutoff, shallow + steep * (first - shallow)),
                Section::new(cutoff, second),
            ];
            self.filter_cutoff = cutoff;
            self.filter_steep = steep;
        }
        core::array::from_fn(|channel| {
            let [first, second] = &mut self.state[channel];
            let shallow = self.filters[0].process(f64::from(frame[channel]), first);
            // Keep the second section warm when changing the slope.
            let steep_output = self.filters[1].process(shallow, second);
            (shallow * (1.0 - steep) + steep_output * steep) as f32
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 48_000.0;

    #[test]
    fn bass_mono_at_unity_width_preserves_mono_bits_and_timing() {
        let mut stereo = Stereo::new(
            StereoParams {
                enabled: true,
                bass_mono: true,
                ..Default::default()
            },
            RATE,
        );
        let input = [-0.0, f32::from_bits(17), -1.0, 0.0]
            .into_iter()
            .chain((0..4_800).map(|i| (TAU * 53.0 * i as f32 / RATE).sin()));
        for sample in input {
            assert_eq!(
                stereo.process([sample; 2]).map(f32::to_bits),
                [sample.to_bits(); 2]
            );
        }
    }

    #[test]
    fn cutoff_edits_preserve_filter_history() {
        let high_pass = HighPassParams {
            enabled: true,
            ..Default::default()
        };
        let stereo = StereoParams {
            enabled: true,
            bass_mono: true,
            ..Default::default()
        };
        let compressor = CompressorParams {
            enabled: true,
            mix: 0.0,
            ..Default::default()
        };
        let mut filter = HighPass::default();
        filter.configure(high_pass, RATE);
        let mut width = Stereo::new(stereo, RATE);
        let mut detector = Compressor::new(compressor, RATE);

        for _ in 0..9_600 {
            filter.process([0.5; 2]);
            width.process([0.5, -0.5]);
            detector.process([0.5; 2]);
        }
        filter.configure(
            HighPassParams {
                frequency_hz: 4_000.0,
                slope_db_per_octave: 24,
                ..high_pass
            },
            RATE,
        );
        width.configure(
            StereoParams {
                crossover_hz: 40.0,
                ..stereo
            },
            RATE,
        );
        detector.configure(
            CompressorParams {
                sidechain_hpf_hz: 400.0,
                ..compressor
            },
            RATE,
        );
        for _ in 0..240 {
            assert!(filter.process([0.5; 2])[0].abs() < 1e-5);
            assert!(width.process([0.5, -0.5])[0].abs() < 1e-5);
            assert_eq!(detector.process([0.5; 2]), [0.5; 2]);
            assert!(detector.detector_peak() < 1e-5);
        }
    }

    #[test]
    fn width_makeup_and_mix_ramp_to_their_live_targets() {
        let stereo = StereoParams {
            enabled: true,
            width_pct: 50.0,
            ..Default::default()
        };
        let mut width = Stereo::new(stereo, RATE);
        assert_eq!(width.process([1.0, -1.0]), [0.5, -0.5]);
        width.configure(
            StereoParams {
                width_pct: 100.0,
                ..stereo
            },
            RATE,
        );
        assert!((0.5..0.51).contains(&width.process([1.0, -1.0])[0]));
        for _ in 1..240 {
            width.process([1.0, -1.0]);
        }
        assert_eq!(width.process([1.0, -1.0]), [1.0, -1.0]);

        let compressor = CompressorParams {
            enabled: true,
            ratio: 1.0,
            ..Default::default()
        };
        let input = [0.25; 2];
        let mut gain = Compressor::new(compressor, RATE);
        assert_eq!(gain.process(input), input);
        let louder = CompressorParams {
            makeup_db: 6.0,
            ..compressor
        };
        gain.configure(louder, RATE);
        assert!((0.25..0.255).contains(&gain.process(input)[0]));
        for _ in 1..240 {
            gain.process(input);
        }
        let wet = gain.process(input)[0];
        assert!((wet - 0.25 * db_gain(6.0)).abs() < 1e-7);
        gain.configure(CompressorParams { mix: 0.0, ..louder }, RATE);
        assert!((wet - 0.005..wet).contains(&gain.process(input)[0]));
        for _ in 1..240 {
            gain.process(input);
        }
        assert_eq!(gain.process(input), input);
    }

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
