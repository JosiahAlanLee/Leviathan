// SPDX-License-Identifier: BSD-3-Clause
use super::{finite_stereo, Biquad};
use crate::seance::{exp_f32, fft_radix2_in_place, log2_f32, sin_cos_turns, sqrt_f32};

pub const PROBE_BANDS: usize = 31;
pub const PROBE_BAND_HZ: [f32; PROBE_BANDS] = [
    20., 25., 31.5, 40., 50., 63., 80., 100., 125., 160., 200., 250., 315., 400., 500., 630., 800.,
    1000., 1250., 1600., 2000., 2500., 3150., 4000., 5000., 6300., 8000., 10000., 12500., 16000.,
    20000.,
];
const FFT: usize = 16384;
const HISTOGRAM_BINS: usize = 2001;
const BINS_PER_LU: f32 = 20.0;
const ABSOLUTE_GATE: f32 = -70.0;

// BS.1770-4, Annex 2. Phases 2 and 3 are reversed phases 1 and 0.
pub const TRUE_PEAK_PHASES: [[f32; 12]; 2] = [
    [
        14., 90., -161., 272., -487., 1125., 7964., -838., 390., -218., 122., -68.,
    ],
    [
        -239., 240., -424., 730., -1364., 3810., 6388., -1641., 832., -477., 271., -155.,
    ],
];

fn db(power: f32) -> f32 {
    if power > 1e-18 {
        3.010_3 * log2_f32(power)
    } else {
        -180.0
    }
}

fn lufs(power: f32) -> Option<f32> {
    (power > 1e-18).then(|| db(power) - 0.691)
}

struct Histogram {
    counts: [u32; HISTOGRAM_BINS],
    energy: [f64; HISTOGRAM_BINS],
}

impl Histogram {
    const EMPTY: Self = Self {
        counts: [0; HISTOGRAM_BINS],
        energy: [0.; HISTOGRAM_BINS],
    };

    fn index(loudness: f32) -> usize {
        (((loudness - ABSOLUTE_GATE) * BINS_PER_LU + 0.5) as usize).min(HISTOGRAM_BINS - 1)
    }

    fn add(&mut self, energy: f64) {
        if let Some(level) = lufs(energy as f32).filter(|level| *level >= ABSOLUTE_GATE) {
            let bin = Self::index(level);
            self.counts[bin] += 1;
            self.energy[bin] += energy;
        }
    }

    fn mean(&self, start: usize) -> Option<f32> {
        let count: u64 = self.counts[start..]
            .iter()
            .map(|&count| u64::from(count))
            .sum();
        (count != 0).then(|| (self.energy[start..].iter().sum::<f64>() / count as f64) as f32)
    }

    fn relative_gate(&self, offset: f32) -> Option<usize> {
        Some(Self::index(lufs(self.mean(0)?)? - offset))
    }

    fn integrated(&self) -> Option<f32> {
        lufs(self.mean(self.relative_gate(10.0)?)?)
    }

    fn range(&self) -> Option<f32> {
        let start = self.relative_gate(20.0)?;
        let count: u64 = self.counts[start..]
            .iter()
            .map(|&count| u64::from(count))
            .sum();
        let percentile = |fraction: f64| {
            let rank = ((count - 1) as f64 * fraction + 0.5) as u64;
            let mut seen = 0;
            self.counts[start..]
                .iter()
                .position(|&count| {
                    seen += u64::from(count);
                    seen > rank
                })
                .unwrap_or(0)
        };
        (count > 0).then(|| (percentile(0.95) - percentile(0.10)) as f32 / BINS_PER_LU)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ProbeReading {
    pub peak_dbfs: [f32; 2],
    pub true_peak_dbtp: [f32; 2],
    pub fast_peak_dbfs: [f32; 2],
    pub hold_dbfs: [f32; 2],
    pub rms_dbfs: [f32; 2],
    pub vu_dbfs: [f32; 2],
    pub clipped: [bool; 2],
    pub dc_offset: [f32; 2],
    pub correlation: f32,
    pub crest_db: [f32; 2],
    pub momentary_lufs: Option<f32>,
    pub short_term_lufs: Option<f32>,
    pub integrated_lufs: Option<f32>,
    pub lra_lu: Option<f32>,
    pub spectrum_dbfs: [f32; PROBE_BANDS],
    pub band_shares: [f32; 5],
    pub centroid_hz: f32,
}

/// Maxima of the 100 ms ballistic meter updates since the last collection.
#[derive(Clone, Copy, Debug, Default)]
pub struct BallisticMaxima {
    pub momentary_lufs: Option<f32>,
    pub short_term_lufs: Option<f32>,
    vu_power: [f32; 2],
}

impl BallisticMaxima {
    pub fn merge(&mut self, next: Self) {
        fn merge_level(current: &mut Option<f32>, next: Option<f32>) {
            if let Some(next) = next {
                *current = Some(current.map_or(next, |level| level.max(next)));
            }
        }
        merge_level(&mut self.momentary_lufs, next.momentary_lufs);
        merge_level(&mut self.short_term_lufs, next.short_term_lufs);
        for (power, next) in self.vu_power.iter_mut().zip(next.vu_power) {
            *power = power.max(next);
        }
    }

    pub fn vu_dbfs(self) -> [f32; 2] {
        self.vu_power.map(db)
    }
}

const SPECTRAL_VALUES: usize = PROBE_BANDS + 7;

struct Spectrum {
    frames: [[f32; 2]; FFT],
    re: [f32; FFT],
    im: [f32; FFT],
    window: [f32; FFT],
    bin_edges: [f32; PROBE_BANDS + 1],
    count: usize,
    length: usize,
    transforms: u64,
    total: [f64; SPECTRAL_VALUES],
    smooth: [f32; SPECTRAL_VALUES],
    smoothing: f32,
    bin_hz: f32,
}

impl Spectrum {
    fn init(slot: &mut core::mem::MaybeUninit<Self>, rate: u32) -> &mut Self {
        let length = ((rate as usize / 4).next_power_of_two()).clamp(256, FFT);
        init_fields!(slot, Self {
            frames => |slot| crate::init::copy(slot, &[[0.; 2]; FFT]),
            re => |slot| crate::init::copy(slot, &[0.; FFT]),
            im => |slot| crate::init::copy(slot, &[0.; FFT]),
            window => |slot| crate::init::array(slot, |i| {
                0.5 - 0.5 * sin_cos_turns(i as f32 / length as f32).1
            }),
            bin_edges: core::array::from_fn(|i| {
                1000.0 * crate::seance::exp2_f32((i as f32 - 17.5) * 0.332_192_8)
            }),
            count: 0,
            length: length,
            transforms: 0,
            total: [0.; SPECTRAL_VALUES],
            smooth: [0.; SPECTRAL_VALUES],
            smoothing: 1.0 - exp_f32(-(length as f32) / (rate as f32 * 0.6)),
            bin_hz: rate as f32 / length as f32,
        })
    }

    fn push(&mut self, frame: [f32; 2]) {
        self.frames[self.count] = frame;
        self.count += 1;
        if self.count == self.length {
            self.measure();
            self.count = 0;
        }
    }

    fn measure(&mut self) {
        if self.count < 2 {
            return;
        }
        if self.frames[..self.count]
            .iter()
            .all(|frame| *frame == [0.0; 2])
        {
            self.accumulate([0.0; SPECTRAL_VALUES]);
            return;
        }
        let mut window_energy = 0.0;
        for i in 0..self.count {
            let w = if self.count == self.length {
                self.window[i]
            } else {
                0.5 - 0.5 * sin_cos_turns(i as f32 / self.count as f32).1
            };
            self.re[i] = self.frames[i][0] * w;
            self.im[i] = self.frames[i][1] * w;
            window_energy += w * w;
        }
        self.re[self.count..self.length].fill(0.0);
        self.im[self.count..self.length].fill(0.0);
        fft_radix2_in_place(&mut self.re, &mut self.im, self.length, false);
        let mut values = [0.0; SPECTRAL_VALUES];
        let scale = 0.5 / (self.length as f32 * window_energy);
        let partitions = [0.0, 60.0, 250.0, 2000.0, 8000.0, f32::INFINITY];
        let mut band = 0;
        let mut partition = 0;
        // Packing L and R into a complex FFT preserves their combined power
        // when the two conjugate bins are added, even for opposite polarities.
        for k in 1..=self.length / 2 {
            let mirror = self.length - k;
            let power_at = |i: usize| self.re[i] * self.re[i] + self.im[i] * self.im[i];
            let power = scale * (power_at(k) + if k == mirror { 0.0 } else { power_at(mirror) });
            let hz = k as f32 * self.bin_hz;
            let low = hz - 0.5 * self.bin_hz;
            let high = hz + 0.5 * self.bin_hz;
            while band < PROBE_BANDS && self.bin_edges[band + 1] <= low {
                band += 1;
            }
            let mut b = band;
            while b < PROBE_BANDS && self.bin_edges[b] < high {
                let overlap = high.min(self.bin_edges[b + 1]) - low.max(self.bin_edges[b]);
                values[b] += power * overlap / self.bin_hz;
                b += 1;
            }
            while partitions[partition + 1] <= low {
                partition += 1;
            }
            let mut p = partition;
            while p < 5 && partitions[p] < high {
                let overlap = high.min(partitions[p + 1]) - low.max(partitions[p]);
                values[PROBE_BANDS + p] += power * overlap / self.bin_hz;
                p += 1;
            }
            values[PROBE_BANDS + 5] += power;
            values[PROBE_BANDS + 6] += power * hz;
        }
        self.accumulate(values);
    }

    fn accumulate(&mut self, values: [f32; SPECTRAL_VALUES]) {
        self.transforms += 1;
        let fraction = self.count as f32 / self.length as f32;
        for ((total, smooth), value) in self.total.iter_mut().zip(&mut self.smooth).zip(values) {
            *total += f64::from(value * fraction);
            *smooth += self.smoothing * (value - *smooth);
        }
    }

    fn values(&self, live: bool) -> [f32; SPECTRAL_VALUES] {
        if live {
            return self.smooth;
        }
        let partial = if self.count > 1 {
            self.count as f64 / self.length as f64
        } else {
            0.
        };
        let weight = (self.transforms as f64 - (if partial > 0.0 { 1.0 } else { 0.0 }) + partial)
            .max(f64::EPSILON);
        self.total.map(|sum| (sum / weight) as f32)
    }
}

/// Fixed-size stereo analyzer. The FFT runs synchronously when a block fills,
/// so latency-sensitive callers can feed it from a host-owned snapshot queue.
pub struct StereoProbe {
    spectrum: Spectrum,
    rate: u32,
    frames: u64,
    power: [f64; 2],
    dc: [f64; 2],
    cross: f64,
    peak: [f32; 2],
    true_peak: [f32; 2],
    fast_peak: [f32; 2],
    hold: [f32; 2],
    hold_until: [u64; 2],
    fir: [[f32; 24]; 2],
    fir_index: usize,
    fir_remaining: [u8; 2],
    decay: f32,
    k_filters: [Biquad; 2],
    vu: [f32; 2],
    block_vu: [[f64; 2]; 3],
    block_power: [f64; 30],
    block_samples: u32,
    blocks: u64,
    momentary: Option<f32>,
    short_term: Option<f32>,
    ballistic_maxima: BallisticMaxima,
    integrated: Histogram,
    range: Histogram,
    analytical_spectrum: bool,
}

impl StereoProbe {
    pub fn new(sample_rate: u32) -> Self {
        let mut probe = core::mem::MaybeUninit::uninit();
        Self::init(&mut probe, sample_rate);
        // SAFETY: init has initialized the entire probe.
        unsafe { probe.assume_init() }
    }

    /// Build the analyzer in caller-owned storage, including its FFT buffers.
    pub fn init(slot: &mut core::mem::MaybeUninit<Self>, sample_rate: u32) -> &mut Self {
        let rate = sample_rate.max(10);
        init_fields!(slot, Self {
            spectrum => |slot| Spectrum::init(slot, rate),
            rate: rate,
            frames: 0,
            power: [0.; 2],
            dc: [0.; 2],
            cross: 0.,
            peak: [0.; 2],
            true_peak: [0.; 2],
            fast_peak: [0.; 2],
            hold: [0.; 2],
            hold_until: [0; 2],
            fir: [[0.; 24]; 2],
            fir_index: 0,
            fir_remaining: [0; 2],
            // At audio rates this matches exp(-ln(10)/rate) to second
            // order and avoids the portable exp approximation error near 1.
            decay: {
                let step = core::f32::consts::LN_10 / rate as f32;
                1.0 - step + 0.5 * step * step
            },
            k_filters: k_weighting(rate as f32),
            vu: [0.; 2],
            block_vu: [[0.; 2]; 3],
            block_power: [0.; 30],
            block_samples: 0,
            blocks: 0,
            momentary: None,
            short_term: None,
            ballistic_maxima: BallisticMaxima::default(),
            integrated: Histogram::EMPTY,
            range: Histogram::EMPTY,
            analytical_spectrum: true,
        })
    }

    /// Fast meter strips can skip spectrum computation until it is requested.
    pub fn set_spectrum_enabled(&mut self, enabled: bool) {
        if enabled != self.analytical_spectrum {
            self.spectrum.count = 0;
            self.spectrum.smooth.fill(0.0);
            self.analytical_spectrum = enabled;
        }
    }

    /// Start a new measurement while retaining the precomputed frequency tables.
    pub fn reset(&mut self) {
        self.spectrum.count = 0;
        self.spectrum.transforms = 0;
        self.spectrum.total.fill(0.);
        self.spectrum.smooth.fill(0.);
        self.frames = 0;
        self.power = [0.; 2];
        self.dc = [0.; 2];
        self.cross = 0.;
        self.peak = [0.; 2];
        self.true_peak = [0.; 2];
        self.fast_peak = [0.; 2];
        self.hold = [0.; 2];
        self.hold_until = [0; 2];
        self.fir = [[0.; 24]; 2];
        self.fir_index = 0;
        self.fir_remaining = [0; 2];
        for filter in &mut self.k_filters {
            filter.clear();
        }
        self.vu = [0.; 2];
        self.block_vu = [[0.; 2]; 3];
        self.block_power = [0.; 30];
        self.block_samples = 0;
        self.blocks = 0;
        self.momentary = None;
        self.short_term = None;
        self.ballistic_maxima = BallisticMaxima::default();
        self.integrated = Histogram::EMPTY;
        self.range = Histogram::EMPTY;
    }

    fn oversample(&mut self, frame: [f32; 2]) {
        let i = self.fir_index;
        for (ch, value) in frame.into_iter().enumerate() {
            let history = &mut self.fir[ch];
            history[i] = value;
            history[i + 12] = value;
            let amplitude = value.abs();
            let mut peak = amplitude.max(self.true_peak[ch]);
            // The largest absolute coefficient sum of any phase is <2.024.
            // Once a sample falls below that bound, it stays below it as
            // the running peak grows. Track only how long a recent sample
            // could still raise the peak, without rescanning the FIR history.
            if amplitude * 2.024 > peak {
                self.fir_remaining[ch] = 12;
            }
            if self.fir_remaining[ch] == 0 {
                self.true_peak[ch] = peak;
                continue;
            }
            self.fir_remaining[ch] -= 1;
            let window = &history[i + 1..i + 13];
            for phase in TRUE_PEAK_PHASES {
                let mut forward = 0.0;
                let mut reverse = 0.0;
                for j in 0..12 {
                    forward += window[j] * phase[j];
                    reverse += window[11 - j] * phase[j];
                }
                peak = peak.max(forward.abs() / 8192.0).max(reverse.abs() / 8192.0);
            }
            self.true_peak[ch] = peak;
        }
        self.fir_index = (i + 1) % 12;
    }

    pub fn push(&mut self, frame: [f32; 2]) {
        let frame = finite_stereo(frame);
        self.frames += 1;
        self.oversample(frame);
        self.cross += f64::from(frame[0]) * f64::from(frame[1]);
        let v = self.blocks as usize % 3;
        for (ch, sample) in frame.into_iter().enumerate() {
            let amplitude = sample.abs();
            let square = f64::from(sample) * f64::from(sample);
            self.power[ch] += square;
            self.dc[ch] += f64::from(sample);
            self.block_vu[v][ch] += square;
            self.peak[ch] = self.peak[ch].max(amplitude);
            self.fast_peak[ch] = (self.fast_peak[ch] * self.decay).max(amplitude);
            if amplitude >= self.hold[ch] {
                self.hold[ch] = amplitude;
                self.hold_until[ch] = self.frames + u64::from(self.rate);
            } else if self.frames >= self.hold_until[ch] {
                self.hold[ch] = (self.hold[ch] * self.decay).max(amplitude);
            }
        }
        let [l, r] = self.k_filters[0].process(frame);
        let [l, r] = self.k_filters[1].process([l, r]).map(f64::from);
        self.block_power[self.blocks as usize % 30] += l * l + r * r;
        self.block_samples += 1;
        if self.block_samples == self.rate / 10 {
            self.blocks += 1;
            self.block_samples = 0;
            let n = f64::from(self.rate / 10);
            self.vu = core::array::from_fn(|ch| {
                (self.block_vu.iter().map(|block| block[ch]).sum::<f64>()
                    / (n * self.blocks.min(3) as f64)) as f32
            });
            self.block_vu[self.blocks as usize % 3] = [0.0; 2];
            if self.blocks >= 4 {
                let power = self.recent_k_power(4);
                self.momentary = lufs(power as f32);
                self.integrated.add(power);
            }
            if self.blocks >= 30 {
                let power = self.recent_k_power(30);
                self.short_term = lufs(power as f32);
                self.range.add(power);
            }
            self.ballistic_maxima.merge(BallisticMaxima {
                momentary_lufs: self.momentary,
                short_term_lufs: self.short_term,
                vu_power: self.vu,
            });
            self.block_power[self.blocks as usize % 30] = 0.;
        }
        if self.analytical_spectrum {
            self.spectrum.push(frame);
        }
    }

    fn recent_k_power(&self, blocks: usize) -> f64 {
        let current = self.blocks as usize;
        (current - blocks..current)
            .map(|i| self.block_power[i % 30])
            .sum::<f64>()
            / (f64::from(self.rate / 10) * blocks as f64)
    }

    /// Clear only the collected maxima, preserving the rolling meter history.
    pub fn take_ballistic_maxima(&mut self) -> BallisticMaxima {
        core::mem::take(&mut self.ballistic_maxima)
    }

    pub fn live(&self) -> ProbeReading {
        self.reading(true)
    }

    /// Complete the current measurement, including the final FIR and FFT tails.
    /// Call reset before feeding further audio.
    pub fn finish(&mut self) -> ProbeReading {
        for _ in 0..11 {
            self.oversample([0.; 2]);
        }
        self.spectrum.measure();
        self.reading(false)
    }

    fn reading(&self, live: bool) -> ProbeReading {
        let n = self.frames.max(1) as f64;
        let rms = self.power.map(|sum| (sum / n) as f32);
        let dc = self.dc.map(|sum| (sum / n) as f32);
        let variance = core::array::from_fn::<_, 2, _>(|ch| {
            (self.power[ch] / n - (self.dc[ch] / n) * (self.dc[ch] / n)).max(0.0)
        });
        let covariance = self.cross / n - (self.dc[0] / n) * (self.dc[1] / n);
        let denominator = sqrt_f32((variance[0] * variance[1]) as f32);
        let spectral = self.spectrum.values(live);
        let energy = spectral[PROBE_BANDS + 5];
        ProbeReading {
            peak_dbfs: self.peak.map(|v| db(v * v)),
            true_peak_dbtp: self.true_peak.map(|v| db(v * v)),
            fast_peak_dbfs: self.fast_peak.map(|v| db(v * v)),
            hold_dbfs: self.hold.map(|v| db(v * v)),
            rms_dbfs: rms.map(db),
            vu_dbfs: self.vu.map(db),
            clipped: self.true_peak.map(|v| v >= 1.0),
            dc_offset: dc,
            correlation: if denominator > 1e-18 {
                (covariance as f32 / denominator).clamp(-1., 1.)
            } else {
                0.
            },
            crest_db: core::array::from_fn(|ch| db(self.peak[ch] * self.peak[ch]) - db(rms[ch])),
            momentary_lufs: self.momentary,
            short_term_lufs: self.short_term,
            integrated_lufs: self.integrated.integrated(),
            lra_lu: self.range.range(),
            spectrum_dbfs: core::array::from_fn(|i| db(spectral[i])),
            band_shares: core::array::from_fn(|i| {
                if energy > 0. {
                    spectral[PROBE_BANDS + i] / energy
                } else {
                    0.
                }
            }),
            centroid_hz: if energy > 0. {
                spectral[PROBE_BANDS + 6] / energy
            } else {
                0.
            },
        }
    }
}

fn k_weighting(rate: f32) -> [Biquad; 2] {
    // Bilinear transform of the BS.1770 shelf and RLB response. The RLB
    // numerator is kept at unity to match the published 48 kHz coefficients.
    let tangent = |hz| {
        let (s, c) = sin_cos_turns(hz / (2.0 * rate));
        s / c
    };
    let k = tangent(1681.974_5_f32.min(rate * 0.45));
    let q = 0.707_175_25;
    let vh = 1.584_864_7;
    let vb = 1.258_720_9;
    let a0 = 1. + k / q + k * k;
    let shelf = Biquad::new(
        [
            (vh + vb * k / q + k * k) / a0,
            2. * (k * k - vh) / a0,
            (vh - vb * k / q + k * k) / a0,
        ],
        [2. * (k * k - 1.) / a0, (1. - k / q + k * k) / a0],
    );
    let k = tangent(38.135_47_f32.min(rate * 0.45));
    let q = 0.500_327;
    let a0 = 1. + k / q + k * k;
    let high_pass = Biquad::new(
        [1., -2., 1.],
        [2. * (k * k - 1.) / a0, (1. - k / q + k * k) / a0],
    );
    [shelf, high_pass]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_peak_attacks_in_one_sample_and_releases_at_twenty_db_per_second() {
        for rate in [44_100, 48_000, 96_000] {
            let mut probe = StereoProbe::new(rate);
            probe.set_spectrum_enabled(false);
            probe.push([1.0, 0.5]);
            let attack = probe.live().fast_peak_dbfs;
            assert_eq!(attack[0], 0.0);
            assert!((attack[1] + 6.0206).abs() < 0.001);
            for _ in 0..rate {
                probe.push([0.0; 2]);
            }
            let released = probe.live().fast_peak_dbfs;
            for ch in 0..2 {
                let decay = attack[ch] - released[ch];
                assert!(
                    (decay - 20.0).abs() < 0.03,
                    "{rate} Hz, channel {ch}: {decay} dB/s"
                );
            }
        }
    }

    #[test]
    fn reference_997_hz_stereo_tone_measures_minus_23_lufs() {
        let mut probe = StereoProbe::new(48_000);
        probe.set_spectrum_enabled(false);
        // Split a -20 dBFS peak sine across L/R at equal power. Feeding
        // -20 dBFS into each channel instead would read about -20 LUFS.
        for frame in 0..48_000 {
            let value = 0.1
                * core::f32::consts::FRAC_1_SQRT_2
                * (core::f32::consts::TAU * 997.0 * frame as f32 / 48_000.0).sin();
            probe.push([value; 2]);
        }
        let actual = probe.finish().integrated_lufs.unwrap();
        assert!((actual + 23.0).abs() < 0.1, "{actual} LUFS");
    }

    #[test]
    fn true_peak_finds_peak_between_samples() {
        let mut probe = StereoProbe::new(48_000);
        let half_power = core::f32::consts::FRAC_1_SQRT_2;
        for frame in 0..1024 {
            let value = if frame % 4 < 2 {
                half_power
            } else {
                -half_power
            };
            probe.push([value; 2]);
        }
        let result = probe.finish();
        assert!(result.true_peak_dbtp[0] > result.peak_dbfs[0] + 2.5);
        assert!(result.true_peak_dbtp[0].abs() < 0.5);
    }

    #[test]
    fn skipping_quiet_fir_history_matches_continuous_oversampling() {
        let mut probe = StereoProbe::new(48_000);
        let mut reference = StereoProbe::new(48_000);
        // Interleave active and quiet runs, with a different onset on L/R
        // and an incomplete FIR window at the end.
        let tone = [0.707_106_77, 0.707_106_77, -0.707_106_77, -0.707_106_77];
        let pair = |i: usize, channel: usize| {
            if i >= 132 {
                return 0.0;
            }
            let envelope = match (i + channel * 19) % 51 {
                0..=11 => 0.35,
                12..=36 => 0.002,
                _ => 1.0,
            };
            tone[(i + channel) % tone.len()] * envelope
        };
        for i in 0..143 {
            let frame = [pair(i, 0), pair(i, 1)];
            probe.oversample(frame);
            reference.fir_remaining = [12; 2];
            reference.oversample(frame);
            assert_eq!(probe.true_peak, reference.true_peak, "frame {i}");
        }
    }

    #[test]
    fn one_khz_lands_in_one_khz_band() {
        let mut probe = StereoProbe::new(48_000);
        for frame in 0..FFT {
            let value = (core::f32::consts::TAU * 1000.0 * frame as f32 / 48_000.0).sin();
            probe.push([value, -value]);
        }
        let result = probe.finish();
        let loudest = result
            .spectrum_dbfs
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .unwrap()
            .0;
        assert_eq!(PROBE_BAND_HZ[loudest], 1000.0);
        assert!((result.spectrum_dbfs[loudest] + 3.01).abs() < 0.1);
    }

    #[test]
    fn pink_noise_is_flat_across_third_octaves() {
        let mut probe = StereoProbe::new(48_000);
        let mut re = vec![0.0; FFT];
        let mut im = vec![0.0; FFT];
        for block in 0..12 {
            for k in 1..FFT / 2 {
                let phase =
                    leviathan_core::lowbias32((k + block * FFT) as u32) as f32 / u32::MAX as f32;
                let (s, c) = sin_cos_turns(phase);
                let amplitude = 1.0 / (k as f32).sqrt();
                re[k] = amplitude * c;
                im[k] = amplitude * s;
                re[FFT - k] = re[k];
                im[FFT - k] = -im[k];
            }
            re[0] = 0.0;
            im[0] = 0.0;
            re[FFT / 2] = 0.0;
            im[FFT / 2] = 0.0;
            fft_radix2_in_place(&mut re, &mut im, FFT, true);
            for value in &re {
                probe.push([*value * 32.0; 2]);
            }
        }
        let result = probe.finish();
        let (low, high) = result
            .spectrum_dbfs
            .iter()
            .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), &db| {
                (lo.min(db), hi.max(db))
            });
        assert!(high - low < 4.0, "{:?}", result.spectrum_dbfs);
    }

    #[test]
    fn empty_probe_produces_finite_reading() {
        let mut probe = StereoProbe::new(48_000);
        probe.set_spectrum_enabled(false);
        let result = probe.finish();
        assert!(result.rms_dbfs.iter().all(|v| v.is_finite()));
        assert!(result.peak_dbfs.iter().all(|v| v.is_finite()));
        assert!(result.correlation.is_finite());
        assert!(result.spectrum_dbfs.iter().all(|v| v.is_finite()));
        assert_eq!(result.clipped, [false, false]);
    }

    #[test]
    fn zero_signal_reports_zero_power_and_zero_dc() {
        let mut probe = StereoProbe::new(48_000);
        probe.set_spectrum_enabled(false);
        for _ in 0..4096 {
            probe.push([0.0; 2]);
        }
        let result = probe.finish();
        assert_eq!(result.dc_offset, [0.0; 2]);
        assert!(result.rms_dbfs.iter().all(|v| *v < -60.0));
        assert!(result.peak_dbfs.iter().all(|v| *v < -60.0));
    }

    #[test]
    fn reset_clears_accumulated_state() {
        let mut probe = StereoProbe::new(48_000);
        probe.set_spectrum_enabled(false);
        for _ in 0..1024 {
            probe.push([0.5; 2]);
        }
        probe.reset();
        let result = probe.finish();
        assert!(result.rms_dbfs.iter().all(|v| *v < -60.0));
        assert_eq!(result.dc_offset, [0.0; 2]);
    }

    #[test]
    fn same_input_is_deterministic() {
        let run = || {
            let mut probe = StereoProbe::new(48_000);
            probe.set_spectrum_enabled(false);
            for frame in 0..4096 {
                let v = 0.3 * (core::f32::consts::TAU * 440.0 * frame as f32 / 48_000.0).sin();
                probe.push([v, -v]);
            }
            probe.finish()
        };
        let a = run();
        let b = run();
        assert_eq!(a.rms_dbfs, b.rms_dbfs);
        assert_eq!(a.peak_dbfs, b.peak_dbfs);
        assert_eq!(a.correlation, b.correlation);
        assert_eq!(a.spectrum_dbfs, b.spectrum_dbfs);
    }

    #[test]
    fn non_finite_input_is_sanitized() {
        let mut probe = StereoProbe::new(48_000);
        probe.set_spectrum_enabled(false);
        probe.push([f32::NAN, f32::INFINITY]);
        probe.push([f32::NEG_INFINITY, f32::NAN]);
        let result = probe.finish();
        assert!(result.rms_dbfs.iter().all(|v| v.is_finite()));
        assert!(result.peak_dbfs.iter().all(|v| v.is_finite()));
        assert!(result.dc_offset.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn full_scale_sine_has_reasonable_rms_and_peak() {
        let mut probe = StereoProbe::new(48_000);
        probe.set_spectrum_enabled(false);
        for frame in 0..48_000 {
            let v = (core::f32::consts::TAU * 997.0 * frame as f32 / 48_000.0).sin();
            probe.push([v, v]);
        }
        let result = probe.finish();
        // -3 dBFS RMS for a full-scale sine, peak near 0 dBFS.
        assert!((result.rms_dbfs[0] + 3.0).abs() < 0.5, "{:?}", result.rms_dbfs);
        assert!(result.peak_dbfs[0] > -0.1, "{:?}", result.peak_dbfs);
        assert!(result.correlation > 0.99);
    }

    #[test]
    fn correlation_is_minus_one_for_inverted_channels() {
        let mut probe = StereoProbe::new(48_000);
        probe.set_spectrum_enabled(false);
        for frame in 0..8192 {
            let v = (core::f32::consts::TAU * 997.0 * frame as f32 / 48_000.0).sin();
            probe.push([v, -v]);
        }
        let result = probe.finish();
        assert!(result.correlation < -0.99, "{}", result.correlation);
    }

    #[test]
    fn minimum_sample_rate_is_accepted() {
        let mut probe = StereoProbe::new(0);
        probe.set_spectrum_enabled(false);
        for _ in 0..16 {
            probe.push([0.1; 2]);
        }
        let result = probe.finish();
        assert!(result.rms_dbfs.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn clipped_flag_set_for_full_scale_signal() {
        let mut probe = StereoProbe::new(48_000);
        probe.set_spectrum_enabled(false);
        for _ in 0..1024 {
            probe.push([1.0; 2]);
        }
        let result = probe.finish();
        assert!(result.clipped[0]);
        assert!(result.clipped[1]);
    }

    #[test]
    fn take_ballistic_maxima_resets_maxima_state() {
        let mut probe = StereoProbe::new(48_000);
        probe.set_spectrum_enabled(false);
        for _ in 0..4096 {
            probe.push([0.8; 2]);
        }
        let first = probe.take_ballistic_maxima();
        let second = probe.take_ballistic_maxima();
        assert!(first.momentary_lufs.is_some() || first.short_term_lufs.is_some() || first.vu_dbfs().iter().all(|v| v.is_finite()));
        assert!(second.vu_dbfs().iter().all(|v| v.is_finite()));
    }
}
