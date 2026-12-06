// SPDX-License-Identifier: BSD-3-Clause
//! Stereo feedback delay with caller-owned storage and stationary crossfaded taps.

use crate::seance::{exp2_f32, exp_f32, flush_denorm};

pub const MAX_DELAY_SECONDS: f64 = 4.0;
pub const MIN_DELAY_BEATS: f32 = 1.0 / 32.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DelayTimeMode {
    #[default]
    Beats,
    Ms,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DelayParams {
    pub time_mode: DelayTimeMode,
    pub beats: f32,
    pub ms: f32,
    pub feedback: f32,
    pub tone: f32,
    pub low_cut_hz: f32,
    pub mix: f32,
    pub ping_pong: bool,
}

impl Default for DelayParams {
    fn default() -> Self {
        Self {
            time_mode: DelayTimeMode::Beats,
            beats: 0.75,
            ms: 250.0,
            feedback: 0.35,
            tone: 0.5,
            low_cut_hz: 20.0,
            mix: 1.0,
            ping_pong: false,
        }
    }
}

impl DelayParams {
    pub(crate) fn is_valid(self) -> bool {
        (MIN_DELAY_BEATS..=16.0).contains(&self.beats)
            && (1.0..=4000.0).contains(&self.ms)
            && (0.0..=0.98).contains(&self.feedback)
            && (0.0..=1.0).contains(&self.tone)
            && (20.0..=2000.0).contains(&self.low_cut_hz)
            && (0.0..=1.0).contains(&self.mix)
    }

    pub fn requested_seconds(self, bpm: f64) -> f64 {
        let bpm = if bpm.is_finite() && bpm > 0.0 {
            bpm
        } else {
            120.0
        };
        match self.time_mode {
            DelayTimeMode::Beats => f64::from(self.beats) * 60.0 / bpm,
            DelayTimeMode::Ms => f64::from(self.ms) / 1000.0,
        }
    }
}

/// Frames per node, including room for a fractional tap at the capacity limit.
pub fn delay_capacity(sample_rate: f32) -> usize {
    (f64::from(sample_rate.max(8000.0)) * MAX_DELAY_SECONDS) as usize + 1
}

/// A first-order Thiran all-pass read. Splitting off an integer delay keeps
/// the remaining group delay in 0.5..=1.5 samples, hence |pole| <= 1/3.
/// Unit magnitude avoids cumulative high-frequency loss in the feedback loop.
#[derive(Default)]
struct Tap {
    frames: f64,
    offset: usize,
    coefficient: f32,
    history: [f32; 2],
}

impl Tap {
    fn new(frames: f64) -> Self {
        let nearest = (frames + 0.5) as usize;
        let fraction = frames - nearest as f64;
        Self {
            frames,
            offset: if fraction == 0.0 {
                nearest
            } else {
                nearest - 1
            },
            coefficient: (-fraction / (2.0 + fraction)) as f32,
            history: [0.0; 2],
        }
    }

    fn read(&mut self, line: &[[f32; 2]], write: usize, valid: usize) -> [f32; 2] {
        let input = if valid < self.offset {
            [0.0; 2]
        } else {
            let index = if write >= self.offset {
                write - self.offset
            } else {
                write + (line.len() - self.offset)
            };
            line[index]
        };
        if self.coefficient == 0.0 {
            return input;
        }
        core::array::from_fn(|channel| {
            let output = self.coefficient * input[channel] + self.history[channel];
            self.history[channel] = flush_denorm(input[channel] - self.coefficient * output);
            output
        })
    }
}

#[derive(Default)]
pub(crate) struct DelayState {
    write: usize,
    valid: usize,
    tap: Tap,
    next_tap: Tap,
    fade_remaining: u32,
    filter_settings: Option<(f32, f32, f32)>,
    tone_amount: f32,
    low_cut_amount: f32,
    tone_history: [f32; 2],
    low_cut_history: [f32; 2],
}

impl DelayState {
    pub(crate) fn process(
        &mut self,
        line: &mut [[f32; 2]],
        dry: [f32; 2],
        send_v: Option<f32>,
        params: DelayParams,
        bpm: f64,
        sample_rate: f32,
    ) -> [f32; 2] {
        if line.len() < 2 {
            return dry.map(|sample| sample * (1.0 - params.mix));
        }

        let frames = (params.requested_seconds(bpm).min(MAX_DELAY_SECONDS)
            * f64::from(sample_rate))
        .clamp(2.0, line.len() as f64);
        let fade_frames = (0.03 * sample_rate) as u32;
        if self.tap.frames == 0.0 {
            self.tap = Tap::new(frames);
        } else if self.fade_remaining == 0 && self.tap.frames != frames {
            // Complete the in-progress transition before accepting the latest
            // request. A stream of automated edits never restarts a fade.
            self.next_tap = Tap::new(frames);
            self.fade_remaining = fade_frames;
        }
        let mut wet = self.tap.read(line, self.write, self.valid);
        if self.fade_remaining != 0 {
            let incoming = self.next_tap.read(line, self.write, self.valid);
            let blend = 1.0 - self.fade_remaining as f32 / fade_frames as f32;
            // Smoothstep keeps the slope continuous at both ends.
            let blend = blend * blend * (3.0 - 2.0 * blend);
            for channel in 0..2 {
                wet[channel] = (1.0 - blend) * wet[channel] + blend * incoming[channel];
            }
            self.fade_remaining -= 1;
            if self.fade_remaining == 0 {
                core::mem::swap(&mut self.tap, &mut self.next_tap);
            }
        }

        let settings = (params.tone, params.low_cut_hz, sample_rate);
        if self.filter_settings != Some(settings) {
            self.filter_settings = Some(settings);
            let amount = |hz| 1.0 - exp_f32(-core::f32::consts::TAU * hz / sample_rate);
            self.tone_amount = amount(300.0 * exp2_f32(6.0 * params.tone));
            self.low_cut_amount = amount(params.low_cut_hz);
        }
        // The filters sit after the read, so the first repeat is already
        // darker than the input and repeat k has passed through them k times.
        for (channel, sample) in wet.iter_mut().enumerate() {
            let low = &mut self.low_cut_history[channel];
            *low = flush_denorm(*low + self.low_cut_amount * (*sample - *low));
            if params.low_cut_hz > 20.0 {
                *sample -= *low;
            }
            let dark = &mut self.tone_history[channel];
            *dark = flush_denorm(*dark + self.tone_amount * (*sample - *dark));
            if params.tone < 1.0 {
                *sample = *dark;
            }
        }
        let mut feedback = wet;

        let send = (send_v.unwrap_or(10.0) * 0.1).clamp(0.0, 1.0);
        let input = if params.ping_pong {
            feedback.swap(0, 1);
            [0.5 * dry[0] + 0.5 * dry[1], 0.0]
        } else {
            dry
        };
        let gain = params.feedback.clamp(0.0, 0.98);
        for channel in 0..2 {
            let value = send * input[channel] + gain * feedback[channel];
            // Leave headroom above nominal audio while containing unusual
            // input levels and repeated tap changes in a time-varying loop.
            line[self.write][channel] = if value.is_finite() {
                flush_denorm(value.clamp(-8.0, 8.0))
            } else {
                0.0
            };
        }
        self.write += 1;
        if self.write == line.len() {
            self.write = 0;
        }
        self.valid = (self.valid + 1).min(line.len());

        if params.mix == 0.0 {
            dry
        } else if params.mix == 1.0 {
            wet
        } else {
            core::array::from_fn(|channel| {
                dry[channel] * (1.0 - params.mix) + wet[channel] * params.mix
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::seance::fft_radix2_in_place;
    use std::vec;
    use std::vec::Vec;

    fn noise(seed: &mut u32) -> f32 {
        *seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (*seed >> 8) as f32 / 8388608.0 - 1.0
    }

    fn render(params: DelayParams, rate: f32, bpm: f64, input: &[f32], frames: usize) -> Vec<f32> {
        let mut delay = DelayState::default();
        let mut line = vec![[0.0; 2]; delay_capacity(rate)];
        (0..frames)
            .map(|n| {
                delay.process(
                    &mut line,
                    [input.get(n).copied().unwrap_or(0.0), 0.0],
                    None,
                    params,
                    bpm,
                    rate,
                )[0]
            })
            .collect()
    }

    #[test]
    fn fractional_impulse_timing_and_gain_in_beats_and_ms() {
        let bpm = 140.6;
        let mut worst_timing = 0.0_f64;
        let mut worst_db = 0.0_f64;
        for (mode, rate) in [
            (DelayTimeMode::Beats, 44100.0),
            (DelayTimeMode::Beats, 48000.0),
            (DelayTimeMode::Beats, 96000.0),
            (DelayTimeMode::Ms, 48000.0),
        ] {
            let params = DelayParams {
                time_mode: mode,
                beats: 1.0 / 3.0,
                ms: 137.37,
                feedback: 0.6,
                tone: 1.0,
                ..DelayParams::default()
            };
            let exact = match mode {
                DelayTimeMode::Beats => 20.0 / bpm,
                DelayTimeMode::Ms => 0.13737,
            } * f64::from(rate);
            let response = render(params, rate, bpm, &[1.0], (6.0 * exact) as usize);
            for repeat in 1..=5_i32 {
                let expected = exact * f64::from(repeat);
                let start = expected as usize - 32;
                let tap = &response[start..start + 96];
                let (peak, _) = tap
                    .iter()
                    .enumerate()
                    .max_by(|(_, a), (_, b)| a.abs().total_cmp(&b.abs()))
                    .unwrap();
                let timing = ((start + peak) as f64 - expected).abs();
                worst_timing = worst_timing.max(timing);
                assert!(
                    timing <= f64::from(repeat),
                    "{mode:?} {rate} Hz repeat {repeat}: {timing}"
                );
                // A fractional impulse spans samples. Measure the gain of the
                // full tap, with the signed moment giving its DC group delay.
                let sum: f64 = tap.iter().map(|&x| f64::from(x)).sum();
                let moment = tap
                    .iter()
                    .enumerate()
                    .map(|(n, &x)| n as f64 * f64::from(x))
                    .sum::<f64>()
                    / sum
                    + start as f64;
                assert!((moment - expected).abs() < 0.01, "{moment} vs {expected}");
                let energy: f64 = tap.iter().map(|&x| f64::from(x).powi(2)).sum();
                let gain = f64::from(params.feedback).powi(repeat - 1);
                let error = (10.0 * (energy / gain.powi(2)).log10()).abs();
                worst_db = worst_db.max(error);
                assert!(
                    error < 0.1,
                    "{mode:?} {rate} Hz repeat {repeat}: {error} dB"
                );
            }
        }
        std::println!("Delay impulse: max peak timing error {worst_timing:.4} samples, gain error {worst_db:.6} dB");
    }

    #[test]
    fn dry_is_bit_exact_and_wet_has_no_dry_bleed() {
        let mut params = DelayParams {
            time_mode: DelayTimeMode::Ms,
            ms: 1.0,
            tone: 1.0,
            mix: 0.0,
            ..DelayParams::default()
        };
        let mut delay = DelayState::default();
        let mut line = [[0.0; 2]; 96];
        for dry in [[-0.0, 0.0], [0.625, -0.25], [1.0e-30, -2.0]] {
            let out = delay.process(&mut line, dry, None, params, 120.0, 48000.0);
            assert_eq!(out.map(f32::to_bits), dry.map(f32::to_bits));
        }
        params.mix = 1.0;
        let response = render(params, 48000.0, 120.0, &[0.625], 49);
        assert!(response[..48].iter().all(|&x| x == 0.0));
        assert_eq!(response[48], 0.625);
    }

    fn spectrum(frames: &[f32]) -> Vec<f64> {
        let mut re = frames.to_vec();
        let mut im = vec![0.0; frames.len()];
        fft_radix2_in_place(&mut re, &mut im, frames.len(), false);
        re[..=frames.len() / 2]
            .iter()
            .zip(im)
            .map(|(&r, i)| f64::from(r).powi(2) + f64::from(i).powi(2))
            .collect()
    }

    #[test]
    fn tone_darkens_each_repeat_and_open_tone_preserves_the_spectrum() {
        let rate = 48000.0;
        let mut seed = 4;
        let mut burst = vec![0.0; 2048];
        for sample in &mut burst[32..1024] {
            *sample = noise(&mut seed) * 0.25;
        }
        let mut worst_db = 0.0_f64;
        for tone in [0.3, 1.0] {
            let params = DelayParams {
                beats: 1.0 / 3.0,
                feedback: 0.75,
                tone,
                ..DelayParams::default()
            };
            let period = params.requested_seconds(140.6) * f64::from(rate);
            let output = render(params, rate, 140.6, &burst, (5.0 * period) as usize);
            let original = spectrum(&burst);
            let centroid = |power: &[f64]| {
                power
                    .iter()
                    .enumerate()
                    .map(|(bin, &level)| bin as f64 * level)
                    .sum::<f64>()
                    / power.iter().sum::<f64>()
                    * f64::from(rate)
                    / burst.len() as f64
            };
            let mut previous = centroid(&original);
            for repeat in 1..=4_i32 {
                let start = (f64::from(repeat) * period) as usize;
                let power = spectrum(&output[start..start + burst.len()]);
                let center = centroid(&power);
                if tone < 1.0 {
                    assert!(
                        center < previous,
                        "repeat {repeat}: {center} Hz vs {previous} Hz"
                    );
                }
                if tone == 1.0 {
                    let gain = f64::from(params.feedback).powi(2 * (repeat - 1));
                    let bins = (16000.0 * burst.len() as f32 / rate) as usize;
                    for (&measured, &expected) in power[..=bins].iter().zip(&original) {
                        let error = (10.0 * (measured / (expected * gain)).log10()).abs();
                        worst_db = worst_db.max(error);
                        assert!(error < 0.5, "repeat {repeat}: {error} dB");
                    }
                }
                previous = center;
            }
        }
        std::println!("Delay open tone: max spectral error through 16 kHz {worst_db:.4} dB");
    }

    #[test]
    fn open_fractional_delay_keeps_a_top_octave_sweep_in_band() {
        let rate = 48000.0;
        let params = DelayParams {
            time_mode: DelayTimeMode::Ms,
            ms: 257.37,
            feedback: 0.8,
            tone: 1.0,
            ..DelayParams::default()
        };
        let mut burst = vec![0.0; 8192];
        let mut phase = 0.0;
        for (n, sample) in burst[64..4160].iter_mut().enumerate() {
            let t = n as f64 / 4096.0;
            phase += core::f64::consts::TAU * (12000.0 + 11200.0 * t) / f64::from(rate);
            *sample = (phase.sin() * (core::f64::consts::PI * t).sin().powi(2) * 0.25) as f32;
        }
        let period = params.requested_seconds(120.0) * f64::from(rate);
        let output = render(params, rate, 120.0, &burst, (4.0 * period) as usize);
        let original = spectrum(&burst);
        let energy: f64 = original.iter().sum();
        let mut worst_leakage = f64::NEG_INFINITY;
        for repeat in 1..=3_i32 {
            let start = (period * f64::from(repeat)) as usize;
            let power = spectrum(&output[start..start + burst.len()]);
            let total: f64 = power.iter().sum();
            let out_of_band: f64 = power[..1706].iter().sum();
            let leakage_db = 10.0 * (out_of_band / total).log10();
            worst_leakage = worst_leakage.max(leakage_db);
            assert!(leakage_db < -70.0, "{leakage_db} dB below 10 kHz");
            let gain = f64::from(params.feedback).powi(2 * (repeat - 1));
            assert!((10.0 * (total / (energy * gain)).log10()).abs() < 0.1);
        }
        std::println!("Delay top-octave sweep: {worst_leakage:.1} dB below 10 kHz");
    }

    #[test]
    fn low_cut_reduces_60_hz_faster_than_1_khz() {
        let params = DelayParams {
            time_mode: DelayTimeMode::Ms,
            ms: 150.0,
            feedback: 0.8,
            tone: 1.0,
            low_cut_hz: 300.0,
            ..DelayParams::default()
        };
        let phase = |hz, n| core::f64::consts::TAU * hz * n as f64 / 48000.0;
        let input: Vec<_> = (0..4800)
            .map(|n| (0.25 * (phase(60.0, n).sin() + phase(1000.0, n).sin())) as f32)
            .collect();
        let output = render(params, 48000.0, 120.0, &input, 28800);
        let magnitude = |signal: &[f32], hz| {
            let (in_phase, quadrature) =
                signal[..4800].iter().enumerate().fold((0.0, 0.0), |(i, q), (n, &x)| {
                    let x = f64::from(x);
                    (i + x * phase(hz, n).cos(), q + x * phase(hz, n).sin())
                });
            in_phase.hypot(quadrature)
        };
        // The filter sits after the read, so the first repeat is already cut.
        let first_low = magnitude(&output[7200..], 60.0) / magnitude(&input, 60.0);
        let first_high = magnitude(&output[7200..], 1000.0) / magnitude(&input, 1000.0);
        assert!(first_low < 0.3 && first_high > 0.9, "{first_low}, {first_high}");
        for repeat in 1..=2 {
            let low = magnitude(&output[7200 * (repeat + 1)..], 60.0)
                / magnitude(&output[7200 * repeat..], 60.0);
            let high = magnitude(&output[7200 * (repeat + 1)..], 1000.0)
                / magnitude(&output[7200 * repeat..], 1000.0);
            assert!(low < 0.2 && high > 0.7, "repeat {repeat}: {low}, {high}");
        }
        std::println!("Delay low cut, first repeat against the input: 60 Hz {first_low:.3}, 1 kHz {first_high:.3}");
    }

    #[test]
    fn ping_pong_alternates_stereo_repeats() {
        let params = DelayParams {
            time_mode: DelayTimeMode::Ms,
            ms: 1.0,
            feedback: 0.5,
            tone: 1.0,
            ping_pong: true,
            ..DelayParams::default()
        };
        let mut line = [[0.0; 2]; 96];
        let mut delay = DelayState::default();
        for n in 0_usize..=192 {
            let input = if n == 0 { [0.25, 0.75] } else { [0.0; 2] };
            let mut expected = [0.0; 2];
            if n > 0 && n % 48 == 0 {
                let repeat = n / 48;
                expected[(repeat - 1) % 2] = 0.5_f32.powi(repeat as i32);
            }
            assert_eq!(
                delay.process(&mut line, input, None, params, 120.0, 48000.0),
                expected
            );
        }
    }

    #[test]
    fn time_edits_crossfade_stationary_taps_then_settle() {
        let rate = 48000.0;
        let mut delay = DelayState::default();
        let mut line = vec![[0.0; 2]; delay_capacity(rate)];
        let mut params = DelayParams {
            beats: 1.0 / 3.0,
            feedback: 0.0,
            tone: 1.0,
            ..DelayParams::default()
        };
        let mut bpm = 120.0;
        let tone =
            |n: f64| (0.2 * (n * 220.0 * core::f64::consts::TAU / f64::from(rate)).sin()) as f32;
        let mut previous = 0.0_f32;
        let mut jump = 0.0_f32;
        let mut settled_error = 0.0_f32;
        for n in 0..33000 {
            if n == 24000 {
                params.beats = 2.0 / 3.0;
            }
            if n == 25000 {
                bpm = 140.6;
            }
            let output =
                delay.process(&mut line, [tone(f64::from(n)); 2], None, params, bpm, rate)[0];
            // Measure across both edits with a filled input history.
            if n >= 23000 {
                jump = jump.max((output - previous).abs());
            }
            if n >= 27000 {
                let position = f64::from(n) - params.requested_seconds(bpm) * f64::from(rate);
                settled_error = settled_error.max((output - tone(position)).abs());
            }
            previous = output;
        }
        assert!(jump < 0.008, "jump {jump}");
        assert!(settled_error < 0.00005, "settled error {settled_error}");
        std::println!("Delay time changes: max jump {jump:.6} (limit 0.008), settled error {settled_error:.8}");
    }

    #[test]
    fn max_feedback_remains_finite_for_sixty_seconds_of_noise() {
        let rate = 48000.0;
        let params = DelayParams {
            time_mode: DelayTimeMode::Ms,
            ms: 3.777,
            feedback: 0.98,
            tone: 1.0,
            ..DelayParams::default()
        };
        let mut delay = DelayState::default();
        let mut line = vec![[0.0; 2]; delay_capacity(rate)];
        let mut seed = 55;
        let mut peak = 0.0_f32;
        for _ in 0..48_000 * 60 {
            let input = [noise(&mut seed) * 0.2, noise(&mut seed) * 0.2];
            for output in delay.process(&mut line, input, None, params, 120.0, rate) {
                assert!(output.is_finite());
                peak = peak.max(output.abs());
            }
        }
        assert!(peak < 4.0, "{peak}");
        std::println!("Delay 60 s noise: peak {peak:.4} (limit 4.0)");
    }
}
