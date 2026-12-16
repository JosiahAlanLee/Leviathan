//! The spectrum and triggered trace behind the `audio_spectra` texture.
//!
//! It runs on the audio thread beside `AudioScopeTap` and never allocates there: every buffer
//! is sized in `new`, and `reset` clears them in place. Every 512 samples it analyses the latest
//! 4096 with one complex FFT, left as the real part and right as the imaginary part, and
//! smooths each band like a spectrum analyser: a fast rise and a slow fall, so the picture
//! does not flicker with every frame. Snapshots copy the latest bands and a trace that starts
//! at a rising zero crossing, so a steady tone holds still.
use leviathan_dsp::seance::fft_radix2_in_place;
use leviathan_gpu::spectra::{SPECTRUM_FLOOR_DB, SPECTRUM_HIGH_HZ, SPECTRUM_LOW_HZ, TRACE_SCALE};
use leviathan_gpu::{AudioScopeSnapshot, SPECTRUM_BANDS};

const SIZE: usize = 4096;
const HOP: usize = 512;
/// Samples the trace spans: two per point.
const SPAN: usize = 2 * SPECTRUM_BANDS;
const RISE_SECONDS: f32 = 0.010;
const FALL_SECONDS: f32 = 0.250;
/// The peak falls at this many dB per second.
const PEAK_FALL_DB: f32 = 20.0;

pub(crate) struct SpectrumTap {
    ring: Vec<[f32; 2]>,
    write: usize,
    since: usize,
    window: Vec<f32>,
    re: Vec<f32>,
    im: Vec<f32>,
    /// Squared magnitudes per bin, then decibels for the bins that narrow bands read.
    power: Vec<[f32; 3]>,
    /// Band edges in bins, `SPECTRUM_BANDS + 1` of them, for the current sample rate.
    edges: Vec<f32>,
    /// Bins below this are read by bands narrower than a bin, and are kept in decibels.
    fine: usize,
    levels: Vec<[f32; 4]>,
    sample_rate: f32,
    rise: f32,
    fall: f32,
    peak_fall: f32,
}

impl SpectrumTap {
    pub(crate) fn new(sample_rate: f32) -> Self {
        let window = (0..SIZE)
            .map(|n| 0.5 - 0.5 * (std::f32::consts::TAU * n as f32 / SIZE as f32).cos())
            .collect();
        let mut tap = Self {
            ring: vec![[0.0; 2]; SIZE],
            write: 0,
            since: 0,
            window,
            re: vec![0.0; SIZE],
            im: vec![0.0; SIZE],
            power: vec![[0.0; 3]; SIZE / 2 + 1],
            edges: vec![0.0; SPECTRUM_BANDS + 1],
            fine: 0,
            levels: vec![[0.0; 4]; SPECTRUM_BANDS],
            sample_rate: 48_000.0,
            rise: 0.0,
            fall: 0.0,
            peak_fall: 0.0,
        };
        tap.reset(sample_rate);
        tap
    }

    /// Silence at a new start, without allocating.
    pub(crate) fn reset(&mut self, sample_rate: f32) {
        self.sample_rate = if sample_rate.is_finite() && sample_rate >= 8_000.0 { sample_rate } else { 48_000.0 };
        let hop_seconds = HOP as f32 / self.sample_rate;
        self.rise = 1.0 - (-hop_seconds / RISE_SECONDS).exp();
        self.fall = 1.0 - (-hop_seconds / FALL_SECONDS).exp();
        self.peak_fall = PEAK_FALL_DB / -SPECTRUM_FLOOR_DB * hop_seconds;
        let bin_hz = self.sample_rate / SIZE as f32;
        let ratio = SPECTRUM_HIGH_HZ / SPECTRUM_LOW_HZ;
        for (b, edge) in self.edges.iter_mut().enumerate() {
            *edge = SPECTRUM_LOW_HZ * ratio.powf(b as f32 / SPECTRUM_BANDS as f32) / bin_hz;
        }
        let last = (SIZE / 2) as f32;
        self.fine = (0..SPECTRUM_BANDS)
            .filter(|&b| self.edges[b] < last && self.edges[b + 1].min(last).floor() < self.edges[b].ceil())
            .map(|b| (self.edges[b] * self.edges[b + 1]).sqrt().floor() as usize + 3)
            .max()
            .unwrap_or(0)
            .min(SIZE / 2 + 1);
        self.ring.fill([0.0; 2]);
        self.levels.fill([0.0; 4]);
        self.write = 0;
        self.since = 0;
    }

    #[inline]
    pub(crate) fn push_stereo(&mut self, left: f32, right: f32) {
        let clean = |s: f32| if s.is_finite() { s.clamp(-2.0, 2.0) } else { 0.0 };
        self.ring[self.write] = [clean(left), clean(right)];
        self.write = (self.write + 1) % SIZE;
        self.since += 1;
        if self.since == HOP {
            self.since = 0;
            self.analyse();
        }
    }

    /// The ring's samples, oldest first.
    fn sample(&self, i: usize) -> [f32; 2] {
        self.ring[(self.write + i) % SIZE]
    }

    fn analyse(&mut self) {
        for i in 0..SIZE {
            let [l, r] = self.sample(i);
            self.re[i] = l * self.window[i];
            self.im[i] = r * self.window[i];
        }
        fft_radix2_in_place(&mut self.re, &mut self.im, SIZE, false);
        // Separate the two real spectra: L = (Z[k] + conj Z[N-k]) / 2, R = (Z[k] - conj Z[N-k]) / 2i.
        // A full-scale sine at a bin centre gives N/4 through the Hann window.
        let scale = 16.0 / (SIZE * SIZE) as f32;
        for k in 0..=SIZE / 2 {
            let j = (SIZE - k) % SIZE;
            let (zr, zi, wr, wi) = (self.re[k], self.im[k], self.re[j], self.im[j]);
            let (lr, li) = (0.5 * (zr + wr), 0.5 * (zi - wi));
            let (rr, ri) = (0.5 * (zi + wi), 0.5 * (wr - zr));
            let (mr, mi) = (0.5 * (lr + rr), 0.5 * (li + ri));
            self.power[k] = [lr * lr + li * li, rr * rr + ri * ri, mr * mr + mi * mi].map(|p| p * scale);
        }
        let db = |power: f32| 10.0 * power.max(1.0e-20).log10();
        for k in 0..self.fine {
            self.power[k] = self.power[k].map(db);
        }
        let last = (SIZE / 2) as f32;
        for b in 0..SPECTRUM_BANDS {
            let (k0, k1) = (self.edges[b], self.edges[b + 1].min(last));
            let band = if k0 >= last {
                [-200.0; 3]
            } else if k1.floor() < k0.ceil() {
                // Narrower than a bin: Catmull-Rom through the decibels of the four nearest
                // bins, the blend of the parabolas through each three. A windowed tone's peak
                // is close to parabolic, so it lands on its own band without a seam.
                let centre = (k0 * k1).sqrt();
                let i = (centre.floor() as usize).clamp(1, SIZE / 2 - 2);
                let t = centre - i as f32;
                let y = [i - 1, i, i + 1, i + 2].map(|k| self.power[k]);
                let parabola = |a: f32, m: f32, b: f32, x: f32| m + 0.5 * (b - a) * x + 0.5 * (b - 2.0 * m + a) * x * x;
                [0, 1, 2].map(|c| {
                    let left = parabola(y[0][c], y[1][c], y[2][c], t);
                    let right = parabola(y[1][c], y[2][c], y[3][c], t - 1.0);
                    left + (right - left) * t
                })
            } else {
                let first = k0.ceil() as usize;
                let bins = &self.power[first..=k1.floor() as usize];
                if first < self.fine {
                    // A band that starts among the decibel bins compares decibels.
                    bins.iter().enumerate().fold([-200.0f32; 3], |most, (n, p)| {
                        let p = if first + n < self.fine { *p } else { p.map(db) };
                        [0, 1, 2].map(|c| most[c].max(p[c]))
                    })
                } else {
                    bins.iter().fold([0.0f32; 3], |most, p| [0, 1, 2].map(|c| most[c].max(p[c]))).map(db)
                }
            };
            let level = &mut self.levels[b];
            for c in 0..3 {
                let target = ((band[c] - SPECTRUM_FLOOR_DB) / -SPECTRUM_FLOOR_DB).clamp(0.0, 1.0);
                let rate = if target > level[c] { self.rise } else { self.fall };
                level[c] += rate * (target - level[c]);
            }
            level[3] = (level[3] - self.peak_fall).max(level[2]);
        }
    }

    /// Copy the latest bands and a triggered trace into a snapshot.
    pub(crate) fn write(&self, scope: &mut AudioScopeSnapshot) {
        for (out, level) in scope.spectrum.iter_mut().zip(&self.levels) {
            *out = level.map(|v| (v.clamp(0.0, 1.0) * 65_535.0).round() as u16);
        }
        let mid = |i: usize| {
            let [l, r] = self.sample(i);
            l + r
        };
        let start = (1..=SIZE - SPAN).rev().find(|&i| mid(i - 1) < 0.0 && mid(i) >= 0.0).unwrap_or(SIZE - SPAN);
        for (j, out) in scope.trace.iter_mut().enumerate() {
            let [a, b] = [self.sample(start + 2 * j), self.sample(start + 2 * j + 1)];
            *out = [0, 1].map(|c| (0.5 * (a[c] + b[c]) * TRACE_SCALE).round().clamp(-32_767.0, 32_767.0) as i16);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use leviathan_gpu::spectra::band_centre_hz;

    fn run(tap: &mut SpectrumTap, seconds: f32, mut signal: impl FnMut(f32) -> [f32; 2]) -> AudioScopeSnapshot {
        let n = (seconds * tap.sample_rate) as usize;
        for i in 0..n {
            let [l, r] = signal(i as f32 / tap.sample_rate);
            tap.push_stereo(l, r);
        }
        let mut scope = AudioScopeSnapshot::default();
        tap.write(&mut scope);
        scope
    }

    fn db(level: u16) -> f32 {
        f32::from(level) / 65_535.0 * -SPECTRUM_FLOOR_DB + SPECTRUM_FLOOR_DB
    }

    fn loudest(scope: &AudioScopeSnapshot, channel: usize) -> usize {
        (0..SPECTRUM_BANDS).max_by_key(|&b| scope.spectrum[b][channel]).unwrap()
    }

    #[test]
    fn a_full_scale_sine_peaks_at_its_band_near_zero_db() {
        for hz in [55.0, 440.0, 3_000.0, 12_000.0] {
            let mut tap = SpectrumTap::new(48_000.0);
            let scope = run(&mut tap, 0.5, |t| [(std::f32::consts::TAU * hz * t).sin(); 2]);
            let band = loudest(&scope, 2);
            let centre = band_centre_hz(band);
            assert!((centre / hz).log2().abs() < 0.05, "{hz} Hz peaked at {centre} Hz");
            // Between bin centres the Hann window loses up to 1.4 dB.
            assert!((-1.6..=0.2).contains(&db(scope.spectrum[band][2])), "{hz} Hz at {} dB", db(scope.spectrum[band][2]));
            // Two octaves away the level is far down.
            let far = if hz < 1_000.0 { band + 103 } else { band - 103 };
            assert!(db(scope.spectrum[far][2]) < -60.0, "{hz} Hz leaks {} dB", db(scope.spectrum[far][2]));
        }
    }

    #[test]
    fn left_and_right_separate_and_mid_cancels() {
        let mut tap = SpectrumTap::new(48_000.0);
        let tau = std::f32::consts::TAU;
        let scope = run(&mut tap, 0.5, |t| [(tau * 200.0 * t).sin(), 0.5 * (tau * 5_000.0 * t).sin()]);
        assert!((band_centre_hz(loudest(&scope, 0)) / 200.0).log2().abs() < 0.05);
        assert!((band_centre_hz(loudest(&scope, 1)) / 5_000.0).log2().abs() < 0.05);
        let right = loudest(&scope, 1);
        assert!((db(scope.spectrum[right][1]) + 6.0).abs() < 1.6, "right at {} dB", db(scope.spectrum[right][1]));
        assert!(db(scope.spectrum[right][0]) < -60.0, "left leaks {} dB", db(scope.spectrum[right][0]));
        // Opposite polarity cancels in mid but not in left or right.
        let mut tap = SpectrumTap::new(48_000.0);
        let scope = run(&mut tap, 0.5, |t| {
            let s = (tau * 1_000.0 * t).sin();
            [s, -s]
        });
        let band = loudest(&scope, 0);
        assert!(db(scope.spectrum[band][0]) > -2.0 && db(scope.spectrum[band][2]) < -60.0);
    }

    #[test]
    fn levels_rise_fast_fall_slowly_and_peaks_hold_longer() {
        let mut tap = SpectrumTap::new(48_000.0);
        let tone = |t: f32| [(std::f32::consts::TAU * 1_000.0 * t).sin(); 2];
        let on = run(&mut tap, 0.5, tone);
        let band = loudest(&on, 2);
        let level = |s: &AudioScopeSnapshot, c: usize| f32::from(s.spectrum[band][c]) / 65_535.0;
        // After 100 ms of silence the band has fallen part way; the peak has fallen only 2 dB.
        let after = run(&mut tap, 0.1, |_| [0.0; 2]);
        assert!(level(&after, 2) < level(&on, 2) - 0.05 && level(&after, 2) > 0.3, "{} -> {}", level(&on, 2), level(&after, 2));
        // The peak falls no faster than 20 dB a second, and stays above the level.
        assert!(level(&on, 3) - level(&after, 3) <= 0.0205, "peak {} -> {}", level(&on, 3), level(&after, 3));
        assert!(level(&after, 3) > level(&after, 2));
        // A fresh tone is at full height once it fills the 85 ms window.
        let mut fresh = SpectrumTap::new(48_000.0);
        let quick = run(&mut fresh, 0.1, tone);
        assert!(level(&quick, 2) > level(&on, 2) - 0.02, "{} vs {}", level(&quick, 2), level(&on, 2));
        // Reset clears without reallocating.
        let ring = fresh.ring.as_ptr();
        fresh.reset(48_000.0);
        assert_eq!(fresh.ring.as_ptr(), ring);
        let mut scope = AudioScopeSnapshot::default();
        fresh.write(&mut scope);
        assert_eq!(scope, AudioScopeSnapshot::default());
    }

    #[test]
    fn white_noise_is_smooth_across_the_narrow_and_wide_bands() {
        // Equal power per bin: narrow bands interpolate bins, wide ones take their maximum, so
        // levels rise gently with band width, without a step where one method meets the other.
        let mut tap = SpectrumTap::new(48_000.0);
        let mut seed = 0x9e37_79b9u32;
        let mut noise = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as f32 / u32::MAX as f32 - 0.5
        };
        let scope = run(&mut tap, 2.0, |_| {
            let n = noise();
            [n, n]
        });
        let seam = (0..SPECTRUM_BANDS).find(|&b| tap.edges[b + 1].floor() >= tap.edges[b].ceil()).unwrap();
        let around: Vec<f32> = (seam - 8..seam + 8).map(|b| db(scope.spectrum[b][2])).collect();
        let (low, high) = around.iter().fold((f32::MAX, f32::MIN), |(a, b), &v| (a.min(v), b.max(v)));
        assert!(high - low < 6.0, "levels around the seam at band {seam}: {around:?}");
    }

    #[test]
    fn trace_starts_at_a_rising_zero_crossing() {
        let tau = std::f32::consts::TAU;
        for offset in [0.0, 0.3, 0.71] {
            let mut tap = SpectrumTap::new(48_000.0);
            let scope = run(&mut tap, 0.2 + offset / 300.0, |t| [0.5 * (tau * 300.0 * t).sin(), 0.25 * (tau * 300.0 * t).sin()]);
            let [l0, r0] = scope.trace[0].map(f32::from);
            assert!(l0.abs() < 0.04 * TRACE_SCALE && r0.abs() < 0.04 * TRACE_SCALE, "starts at {l0}, {r0}");
            assert!(scope.trace[4][0] > 0 && scope.trace[4][1] > 0, "rising");
            // 300 Hz over 1024 samples at 48 kHz is 6.4 cycles: the peak is near half scale.
            let peak = scope.trace.iter().map(|p| p[0]).max().unwrap();
            assert!((f32::from(peak) / TRACE_SCALE - 0.5).abs() < 0.02, "peak {peak}");
        }
        // Silence has no crossing and gives a flat trace of the newest samples.
        let mut tap = SpectrumTap::new(48_000.0);
        let scope = run(&mut tap, 0.1, |_| [0.0; 2]);
        assert!(scope.trace.iter().all(|p| *p == [0, 0]));
    }

    #[test]
    fn bands_wholly_above_nyquist_stay_silent_at_low_rates() {
        let mut tap = SpectrumTap::new(16_000.0);
        let scope = run(&mut tap, 0.5, |t| [(std::f32::consts::TAU * 2_000.0 * t).sin(); 2]);
        let nyquist = (0..SPECTRUM_BANDS).find(|&b| band_centre_hz(b) > 8_000.0).unwrap();
        // The band that straddles 8 kHz holds rounding noise from just below it.
        assert!(scope.spectrum[nyquist + 1..].iter().all(|l| l[..3] == [0, 0, 0]));
        assert!((band_centre_hz(loudest(&scope, 2)) / 2_000.0).log2().abs() < 0.05);
    }
}
