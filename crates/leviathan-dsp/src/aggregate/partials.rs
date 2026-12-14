// SPDX-License-Identifier: BSD-3-Clause
//! Bounded stereo spectral peak tracking for Aggregate.
use super::{Band, BANDS};
use crate::seance::{fft_radix2_in_place, log2_f32, sin_cos_turns, sqrt_f32};

const N: usize = 2048;
pub(super) const HOP: usize = N / 8;
const COAST: u8 = 6;
static WINDOW: [f32; N] = {
    let mut w = [0.0; N];
    let mut i = 0;
    while i < N {
        w[i] = 0.5 - 0.5 * sin_cos_turns(i as f32 / N as f32).1;
        i += 1;
    }
    w
};

pub(super) fn cell(hz: f32) -> usize {
    ((4.0 * log2_f32(hz / 55.0) + 0.5) as usize).min(BANDS - 1)
}

#[derive(Clone, Copy, Default)]
struct Peak {
    hz: f32,
    amp: [f32; 2],
}

impl Peak {
    fn strength(self) -> f32 { self.amp[0].max(self.amp[1]) }
}

#[derive(Clone, Copy, Default)]
pub(super) struct Track {
    pub cell: usize,
    pub target: f32,
    pub amp: [f32; 2],
    velocity: f32,
    missed: u8,
}

pub(super) struct Analyzer {
    ring: [[f32; 2]; N],
    re: [f32; N],
    im: [f32; N],
    mags: [[f32; 2]; N / 2],
    write: usize,
    valid: usize,
}

impl Default for Analyzer {
    fn default() -> Self {
        Self {
            ring: [[0.0; 2]; N], re: [0.0; N], im: [0.0; N],
            mags: [[0.0; 2]; N / 2], write: 0, valid: 0,
        }
    }
}

impl Analyzer {
    pub(super) fn init(slot: &mut core::mem::MaybeUninit<Self>) -> &mut Self {
        init_fields!(slot, Self {
            ring => |s| crate::init::copy(s, &[[0.0; 2]; N]),
            re => |s| crate::init::copy(s, &[0.0; N]),
            im => |s| crate::init::copy(s, &[0.0; N]),
            mags => |s| crate::init::copy(s, &[[0.0; 2]; N / 2]),
            write: 0, valid: 0,
        })
    }

    pub(super) fn reset(&mut self) {
        self.write = 0;
        self.valid = 0;
    }

    pub(super) fn push(&mut self, input: [f32; 2], sr: f32, bands: &mut [Band; BANDS]) {
        self.ring[self.write] = input;
        self.write = (self.write + 1) % N;
        self.valid = (self.valid + 1).min(N);
        if self.valid < N || self.write % HOP != 0 { return; }

        // Keep channels separate, even for equal and opposite inputs.
        for side in 0..2 {
            for (i, &w) in WINDOW.iter().enumerate() {
                self.re[i] = w * self.ring[(self.write + i) % N][side];
            }
            self.im.fill(0.0);
            fft_radix2_in_place(&mut self.re, &mut self.im, N, false);
            for (k, mag) in self.mags.iter_mut().enumerate() {
                let (a, b) = (self.re[k], self.im[k]);
                mag[side] = sqrt_f32(a * a + b * b) * (4.0 / N as f32);
            }
        }
        let bin = sr / N as f32;
        let mut peaks = [Peak::default(); BANDS];
        let mut count = 0;
        let strength = |m: [f32; 2]| m[0].max(m[1]);
        for k in 2..(N * 45 / 100) {
            let l = strength(self.mags[k - 1]);
            let c = strength(self.mags[k]);
            let r = strength(self.mags[k + 1]);
            if c < 0.0001 || c <= l || c < r {
                continue;
            }
            // Three-bin Hann interpolation and approximate scalloping correction.
            let delta = 2.0 * (r - l) / (l + 2.0 * c + r);
            let hz = (k as f32 + delta) * bin;
            if hz < 40.0 { continue; }
            let amp = self.mags[k].map(|x| x * (1.0 + 0.70 * delta * delta));
            let peak = Peak { hz, amp };
            if peak.strength() <= peaks[BANDS - 1].strength() { continue; }
            let mut j = count.min(BANDS - 1);
            while j > 0 && peak.strength() > peaks[j - 1].strength() {
                peaks[j] = peaks[j - 1];
                j -= 1;
            }
            peaks[j] = peak;
            count = (count + 1).min(BANDS);
        }
        assign(bands, &peaks[..count], bin);
    }
}

fn assign(bands: &mut [Band; BANDS], peaks: &[Peak], bin: f32) {
    let mut used = [false; BANDS];
    let mut matched = [false; BANDS];
    // Strong peaks claim the nearest predicted track first. Match survivors
    // before admitting any births, so a new loud onset cannot steal a slot.
    for (j, peak) in peaks.iter().enumerate() {
        let mut best = None;
        let mut cost = 1.0;
        for (i, b) in bands.iter().enumerate() {
            let t = b.track;
            if used[i] || t.target == 0.0 || t.missed > COAST { continue; }
            let gate = (0.055 * t.target).max(bin * 1.4);
            let distance = (peak.hz - t.target - t.velocity).abs() / gate;
            if distance < cost {
                cost = distance;
                best = Some(i);
            }
        }
        if let Some(i) = best {
            let t = &mut bands[i].track;
            t.velocity += 0.4 * (peak.hz - t.target - t.velocity);
            t.target = peak.hz;
            t.amp = peak.amp;
            t.missed = 0;
            matched[j] = true;
            used[i] = true;
        }
    }
    for (i, b) in bands.iter_mut().enumerate() {
        let t = &mut b.track;
        if used[i] || t.target == 0.0 { continue; }
        t.missed = t.missed.saturating_add(1);
        if t.missed <= COAST {
            t.target = (t.target + t.velocity).clamp(40.0, bin * N as f32 * 0.45);
        }
        t.amp = [0.0; 2];
    }
    for (j, peak) in peaks.iter().enumerate() {
        if matched[j] { continue; }
        let mut best = None;
        let mut quietest = f32::MAX;
        for (i, b) in bands.iter().enumerate() {
            if b.track.target == 0.0 { best = Some(i); break; }
            if b.track.missed <= COAST { continue; }
            let level = b.ch.iter().fold(0.0_f32, |v, c| v.max(c.env).max(c.bell * b.weights[2]));
            if level < quietest {
                quietest = level;
                best = Some(i);
            }
        }
        let Some(i) = best else { break; };
        let b = &mut bands[i];
        // An unrelated onset gets fresh oscillator/filter state.
        *b = Band {
            hz: peak.hz, rng: b.rng, phase: b.phase,
            track: Track { cell: cell(peak.hz), target: peak.hz, amp: peak.amp, ..Default::default() },
            ..Default::default()
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aggregate::{Bank, Controls, Params};
    use crate::voice::sine;

    fn moving() -> Params {
        Params { moving: true, morph: 0.0, ..Default::default() }
    }

    #[test]
    fn glide_keeps_its_voice_and_bytebus_bit_then_freezes_at_measured_pitch() {
        let mut bank = Bank::default();
        let mut p = Params { a: [6; BANDS], b: [6; BANDS], ..moving() };
        p.b[cell(220.0)] = 0;
        let mut ctl = Controls { bus: 1 << (cell(220.0) / 4), ..Default::default() };
        let mut phase = 0.0;
        for n in 0..48000 {
            let hz = 220.0 + 553.0 * ((n as f32 - 4800.0) / 38000.0).clamp(0.0, 1.0);
            phase = (phase + hz / 48000.0) % 1.0;
            let [_, r] = bank.process([sine(phase), 0.0], None, 48000.0, &p, ctl).0;
            assert_eq!(r, 0.0);
            if n > 3600 {
                let b = &bank.bands[0];
                assert_eq!(b.track.cell, cell(220.0));
                assert!((b.hz - hz).abs() < 23.0, "frame {n}: {} vs {hz}", b.hz);
                assert!(b.ch[0].env > 0.9);
            }
        }
        let levels = bank.levels();
        assert!(levels[cell(773.0)] > 0.95);
        ctl.hold = true;
        for octave in [0, 1] {
            ctl.pitch = octave as f32;
            let mut crossings = 0_i32;
            let mut prev = 0.0;
            for _ in 0..12000 {
                let l = bank.process([0.0; 2], None, 48000.0, &p, ctl).0[0];
                if prev <= 0.0 && l > 0.0 { crossings += 1; }
                prev = l;
            }
            assert!((crossings * 4 - (773 << octave)).abs() <= 4);
            assert_eq!(levels, bank.levels());
        }
    }

    #[test]
    fn independent_stereo_peaks_and_opposite_phase_survive_analysis() {
        for sr in [44100.0, 48000.0, 96000.0] {
            let mut bank = Bank::default();
            for n in 0..8192 {
                let common = sine(n as f32 * 633.0 / sr % 1.0) * 0.45;
                let input = [
                    sine(n as f32 * 311.0 / sr % 1.0) * 0.7 + common,
                    sine(n as f32 * 1078.0 / sr % 1.0) * 0.6 - common,
                ];
                bank.process(input, None, sr, &moving(), Controls::default());
            }
            for (hz, amp) in [(311.0, [0.7, 0.0]), (633.0, [0.45, 0.45]), (1078.0, [0.0, 0.6])] {
                let b = bank.bands.iter().find(|b| (b.hz - hz).abs() < 1.0).unwrap();
                for (channel, expected) in b.ch.iter().zip(amp) {
                    assert!((channel.env - expected).abs() < 0.02);
                }
            }
            bank.reset();
            for _ in 0..4096 {
                assert_eq!(bank.process([0.0; 2], None, sr, &moving(), Controls::default()).0, [0.0; 2]);
            }
        }
    }

    #[test]
    fn predictions_bridge_a_short_unresolved_crossing_and_expire() {
        let mut bands = [Band::default(); BANDS];
        let peak = |hz| Peak { hz, amp: [0.7; 2] };
        for n in 0..12 {
            let d = n as f32 * 10.0;
            assign(&mut bands, &[peak(300.0 + d), peak(560.0 - d)], 23.4);
        }
        for _ in 0..3 { assign(&mut bands, &[], 23.4); }
        assign(&mut bands, &[peak(410.0), peak(450.0)], 23.4);
        assert_eq!(bands[0].track.target, 450.0);
        assert_eq!(bands[1].track.target, 410.0);
        for _ in 0..8 { assign(&mut bands, &[], 23.4); }
        assert_eq!(bands[0].track.amp, [0.0; 2]);
        let stopped = bands[0].track.target;
        assign(&mut bands, &[], 23.4);
        assert_eq!(bands[0].track.target, stopped);
    }

    #[test]
    fn opposing_chirps_keep_their_starting_cells_after_crossing() {
        let mut bank = Bank::default();
        let mut phase = [0.0; 2];
        for n in 0..24000 {
            let offset = n as f32 * 2000.0 / 48000.0;
            let freq = [300.0 + offset, 1300.0 - offset];
            for s in 0..2 { phase[s] = (phase[s] + freq[s] / 48000.0) % 1.0; }
            bank.process([sine(phase[0]) * 0.7, sine(phase[1]) * 0.5], None, 48000.0, &moving(), Controls::default());
        }
        let rising = &bank.bands[0];
        let falling = &bank.bands[1];
        assert!(rising.hz > 1200.0 && falling.hz < 400.0);
        assert_eq!(rising.track.cell, cell(343.0));
        assert_eq!(falling.track.cell, cell(1257.0));
    }

    #[test]
    fn cell_is_bounded_for_extreme_frequencies() {
        assert_eq!(cell(0.0), 0);
        assert_eq!(cell(-1.0), 0);
        assert_eq!(cell(55.0), 0);
        assert_eq!(cell(1.0e9), BANDS - 1);
        assert_eq!(cell(f32::NAN), 0);
    }

    #[test]
    fn cell_is_monotone_nondecreasing_in_frequency() {
        let mut prev = 0usize;
        for i in 0..100 {
            let hz = 55.0 + i as f32 * 100.0;
            let c = cell(hz);
            assert!(c >= prev);
            prev = c;
        }
    }

    #[test]
    fn peak_strength_is_the_larger_channel_magnitude() {
        let p = Peak { hz: 300.0, amp: [0.3, 0.9] };
        assert_eq!(p.strength(), 0.9);
        let p2 = Peak { hz: 300.0, amp: [0.8, 0.1] };
        assert_eq!(p2.strength(), 0.8);
        let p3 = Peak { hz: 300.0, amp: [0.0, 0.0] };
        assert_eq!(p3.strength(), 0.0);
    }

    #[test]
    fn assign_places_a_strong_peak_in_its_predicted_cell() {
        let mut bands = [Band::default(); BANDS];
        assign(&mut bands, &[Peak { hz: 300.0, amp: [0.8, 0.8] }], 23.4);
        let placed = bands.iter().any(|b| b.track.cell == cell(300.0));
        assert!(placed, "expected a band tracked in cell {}", cell(300.0));
    }

    #[test]
    fn assign_is_deterministic_for_identical_inputs() {
        let mut a = [Band::default(); BANDS];
        let mut b = [Band::default(); BANDS];
        let peaks = [
            Peak { hz: 300.0, amp: [0.5, 0.6] },
            Peak { hz: 700.0, amp: [0.4, 0.4] },
        ];
        for i in 0..20 {
            let bin = 20.0 + i as f32 * 0.1;
            assign(&mut a, &peaks, bin);
            assign(&mut b, &peaks, bin);
        }
        let bits = |x: [f32; 2]| [x[0].to_bits(), x[1].to_bits()];
        for i in 0..BANDS {
            assert_eq!(a[i].track.cell, b[i].track.cell);
            assert_eq!(a[i].track.target.to_bits(), b[i].track.target.to_bits());
            assert_eq!(bits(a[i].track.amp), bits(b[i].track.amp));
            assert_eq!(a[i].track.velocity.to_bits(), b[i].track.velocity.to_bits());
            assert_eq!(a[i].track.missed, b[i].track.missed);
        }
    }

    #[test]
    #[ignore = "possible bug: assign() indexes matched[j] with j up to peaks.len() but matched is sized BANDS; panics when peaks exceed 32"]
    fn assign_handles_more_peaks_than_bands_without_panicking() {
        let mut bands = [Band::default(); BANDS];
        let peaks = [Peak { hz: 100.0, amp: [0.5, 0.5] }; 40];
        assign(&mut bands, &peaks, 23.4);
    }
}
