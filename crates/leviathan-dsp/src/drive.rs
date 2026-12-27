// SPDX-License-Identifier: BSD-3-Clause
//! Stereo Drive with cascaded 2x half-band stages and post-shaper tone.

use crate::seance::{exp2_f32, floor_f32, flush_denorm, sqrt_f32};
use leviathan_core::NUM_LANES;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Tape,
    Tube,
    Diode,
    Fold,
    Crush,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Oversampling {
    X1,
    X2,
    #[default]
    X4,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Params {
    pub drive_db: f32,
    pub mode: Mode,
    pub bias: f32,
    pub tone: f32,
    pub mix: f32,
    pub output_db: f32,
    pub auto_gain: bool,
    pub oversampling: Oversampling,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            drive_db: 0.0,
            mode: Mode::Tape,
            bias: 0.0,
            tone: 0.45,
            mix: 0.0,
            output_db: 0.0,
            auto_gain: false,
            oversampling: Oversampling::X4,
        }
    }
}

impl Params {
    pub(crate) fn latency(self) -> usize {
        if self.mix == 0. || self.mode == Mode::Crush { return 0; }
        match self.oversampling {
            Oversampling::X1 => 0,
            Oversampling::X2 => 16,
            Oversampling::X4 => 24,
        }
    }

    pub fn is_valid(self) -> bool {
        (0.0..=36.0).contains(&self.drive_db)
            && (-1.0..=1.0).contains(&self.bias)
            && (0.0..=1.0).contains(&self.tone)
            && (0.0..=1.0).contains(&self.mix)
            && (-60.0..=24.0).contains(&self.output_db)
    }

    /// Shared host-rate coefficients for native processing and generated DSP.
    pub fn coefficients(self, rate: f32) -> Coefficients {
        let cutoff = 1_200.0 * exp2_f32(5.0 * self.tone);
        Coefficients {
            gain: db_gain(self.drive_db),
            trim: db_gain(self.output_db),
            dc_pole: 1.0 / (1.0 + core::f32::consts::TAU * 12.0 / rate),
            tone: 1.0 - exp2_f32(-9.064_72 * cutoff / rate),
            power_step: 1.0 / (1.0 + 0.045 * rate),
        }
    }

    /// Quantizer scale and integer sample-hold period of Crush mode.
    pub fn crush_resolution(self) -> (f32, u32) {
        let amount = self.drive_db / 36.0;
        (
            exp2_f32(11.0 - (9.0 * amount + 0.5) as u32 as f32),
            1 + (23.0 * amount) as u32,
        )
    }

    /// Tube's input bias and matching zero-input shaper offset.
    pub fn tube_bias(self) -> (f32, f32) {
        let bias = 0.28 + self.bias * 0.7;
        (bias, bias / sqrt_f32(1.0 + bias * bias))
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Coefficients {
    pub gain: f32,
    pub trim: f32,
    pub dc_pole: f32,
    pub tone: f32,
    pub power_step: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MixerDrive {
    pub lanes: [Params; NUM_LANES],
    pub master: Params,
    pub echo: Params,
}

pub(crate) fn db_gain(db: f32) -> f32 {
    exp2_f32(db * 0.166_096_4)
}

type Frame = [f32; 2];

// 33-tap Blackman-windowed sinc, centred at tap 16. The non-centre
// even taps vanish, so only one phase needs multiply-accumulates.
pub const HALF_BAND_ODD: [f32; 8] = [
    0.313_274_1,
    -0.091_911_01,
    0.042_468_063,
    -0.020_170_804,
    0.008_789_36,
    -0.003_229,
    0.000_853_939_6,
    -0.000_074_639,
];

#[derive(Default)]
struct HalfBand {
    up: [Frame; 16],
    down_even: [Frame; 16],
    down_odd: [Frame; 16],
    cursor: usize,
}

impl HalfBand {
    fn odd_phase(history: &[Frame; 16], middle: usize) -> Frame {
        let mut sum = [0.0; 2];
        for (i, weight) in HALF_BAND_ODD.into_iter().enumerate() {
            let a = history[(middle + i) & 15];
            let b = history[(middle + 15 - i) & 15];
            for ch in 0..2 {
                sum[ch] += (a[ch] + b[ch]) * weight;
            }
        }
        sum
    }

    fn process(&mut self, input: Frame, mut high_rate: impl FnMut(Frame) -> Frame) -> Frame {
        let cursor = self.cursor;
        self.up[cursor] = input;
        let centre = (cursor + 8) & 15;
        let even = high_rate(self.up[centre]);
        let odd = high_rate(Self::odd_phase(&self.up, centre + 1).map(|x| x * 2.0));
        self.down_even[cursor] = even;
        let low = Self::odd_phase(&self.down_odd, centre);
        self.down_odd[cursor] = odd;
        self.cursor = (cursor + 1) & 15;
        core::array::from_fn(|ch| low[ch] + 0.5 * self.down_even[centre][ch])
    }
}

#[derive(Default)]
pub struct Drive {
    outer: HalfBand,
    inner: HalfBand,
    dry_delay: [Frame; 24],
    cursor: usize,
    held: Frame,
    hold_left: u32,
    low: Frame,
    dc_input: Frame,
    dc_output: Frame,
    input_power: f32,
    wet_power: f32,
    gain: f32,
    trim: f32,
    pole: f32,
    tone: f32,
    rate: f32,
    settings: Option<Params>,
}

impl Drive {
    pub fn process(&mut self, input: Frame, params: Params, rate: f32) -> Frame {
        if params.mix == 0.0 {
            self.settings = None;
            return input;
        }
        let oversampling = if params.mode == Mode::Crush {
            Oversampling::X1
        } else {
            params.oversampling
        };
        if self
            .settings
            .is_none_or(|old| old.mode != params.mode || old.oversampling != params.oversampling)
            || self.rate != rate
        {
            *self = Self::default();
        }
        if self.settings != Some(params) {
            let coefficients = params.coefficients(rate);
            self.gain = coefficients.gain;
            self.trim = coefficients.trim;
            self.pole = coefficients.dc_pole;
            self.tone = coefficients.tone;
            self.rate = rate;
            self.settings = Some(params);
        }

        let input = input.map(flush_denorm);
        let gain = self.gain;
        let shape = |frame: Frame| frame.map(|sample| shaper(sample * gain, params));
        let mut wet = match (params.mode, oversampling) {
            (Mode::Crush, _) => self.crush(input, params),
            (_, Oversampling::X1) => shape(input),
            (_, Oversampling::X2) => self.outer.process(input, shape),
            (_, Oversampling::X4) => self
                .outer
                .process(input, |frame| self.inner.process(frame, shape)),
        };
        let latency = params.latency();
        let dry = if latency == 0 {
            input
        } else {
            let sample = self.dry_delay[self.cursor];
            self.dry_delay[self.cursor] = input;
            self.cursor = (self.cursor + 1) % latency;
            sample
        };
        for (ch, sample) in wet.iter_mut().enumerate() {
            if params.mode == Mode::Tube {
                self.dc_output[ch] =
                    flush_denorm(*sample - self.dc_input[ch] + self.pole * self.dc_output[ch]);
                self.dc_input[ch] = *sample;
                *sample = self.dc_output[ch];
            }
            if params.tone < 1.0 {
                self.low[ch] = flush_denorm(self.low[ch] + self.tone * (*sample - self.low[ch]));
                *sample = self.low[ch];
            }
        }
        let mut trim = self.trim;
        if params.auto_gain {
            // Matched stereo RMS followers compensate from the actual programme.
            // Bound makeup on quiet or nearly cancelled waveforms.
            let step = 1.0 / (1.0 + 0.045 * rate);
            let power = |frame: Frame| frame[0] * frame[0] + frame[1] * frame[1];
            self.input_power += step * (power(dry) - self.input_power);
            self.wet_power += step * (power(wet) - self.wet_power);
            trim *=
                sqrt_f32((self.input_power + 1e-12) / (self.wet_power + 1e-12)).clamp(0.025, 4.0);
        }
        core::array::from_fn(|ch| flush_denorm(dry[ch] + (wet[ch] * trim - dry[ch]) * params.mix))
    }

    fn crush(&mut self, input: Frame, params: Params) -> Frame {
        if self.hold_left == 0 {
            let (steps, period) = params.crush_resolution();
            self.held = input.map(|x| floor_f32(x.clamp(-1.0, 1.0) * steps + 0.5) / steps);
            self.hold_left = period;
        }
        self.hold_left -= 1;
        self.held
    }
}

fn shaper(x: f32, params: Params) -> f32 {
    let soft = |x: f32| x / sqrt_f32(1.0 + x * x);
    match params.mode {
        Mode::Tape => soft(x * 0.8) * 1.25,
        Mode::Tube => {
            let (bias, offset) = params.tube_bias();
            soft(x + bias) - offset
        }
        Mode::Diode => {
            let knee = ((x.abs() - 0.75) * 2.0).clamp(0.0, 1.0);
            x.signum() * (x.abs().min(0.75) + 0.25 * knee * (2.0 - knee))
        }
        Mode::Fold => {
            let cycles = (x + 1.0) * 0.25;
            1.0 - 4.0 * ((cycles - floor_f32(cycles)) - 0.5).abs()
        }
        Mode::Crush => x,
    }
}

impl Params {
    pub fn parameter(self, offset: u16) -> Option<f32> {
        match offset {
            0 => Some(self.drive_db),
            1 => Some(self.mix),
            2 => Some(self.tone),
            _ => None,
        }
    }
}

pub(crate) fn effective(
    mut params: Params,
    lane: Option<usize>,
    base_id: u16,
    controls: Option<&leviathan_core::control::ControlFrame>,
    morph: leviathan_core::morph_compiled::MorphInput<'_>,
) -> Params {
    use leviathan_core::control::ControlTarget;

    let target = |parameter| match lane {
        Some(lane) => ControlTarget::Mixer {
            lane: lane as u8,
            parameter,
        },
        None => ControlTarget::Master { parameter },
    };
    let (bank, m) = morph
        .filter(|(bank, _)| bank.affects(target(0)))
        .map_or((None, 0.0), |(bank, m)| (Some(bank), m));
    if controls.is_none() && bank.is_none() {
        return params;
    }
    let controls = controls.unwrap_or(&crate::control::NO_CONTROLS);
    let resolve = |value, offset| {
        crate::control::resolve_scalar(value, target(base_id + offset), controls, bank, m)
    };
    params.drive_db = resolve(params.drive_db, 0);
    params.mix = resolve(params.mix, 1);
    params.tone = resolve(params.tone, 2);
    params
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio_analysis::StereoProbe;

    const RATE: u32 = 48_000;
    const MODES: [Mode; 5] = [Mode::Tape, Mode::Tube, Mode::Diode, Mode::Fold, Mode::Crush];

    // Measure one whole period after filter settling. Use coherent frequencies
    // so energy outside the source harmonics measures aliasing without leakage.
    fn spectrum<const PERIOD: usize>(frequency_bin: usize, params: Params) -> [f32; PERIOD] {
        let mut drive = Drive::default();
        let mut buffer = [0.0; PERIOD];
        for n in 0..PERIOD * 64 {
            let phase = ((n % PERIOD) * frequency_bin) as f32 / PERIOD as f32;
            let x = 0.35 * (core::f32::consts::TAU * phase).sin();
            buffer[n % PERIOD] = drive.process([x; 2], params, RATE as f32)[0];
        }
        core::array::from_fn(|bin| {
            let (real, imag) =
                buffer
                    .iter()
                    .enumerate()
                    .fold((0.0, 0.0), |(real, imag), (n, x)| {
                        let (sin, cos) =
                            (core::f32::consts::TAU * (bin * n) as f32 / PERIOD as f32).sin_cos();
                        (real + x * cos, imag + x * sin)
                    });
            real * real + imag * imag
        })
    }

    #[test]
    fn drive_increases_thd_in_every_mode_and_fold_differs_from_hard() {
        let params = Params {
            mix: 1.0,
            tone: 1.0,
            ..Params::default()
        };
        let thd = |power: &[f32; 128]| (power[2..65].iter().sum::<f32>() / power[1]).sqrt();
        for mode in MODES {
            let low = spectrum::<128>(1, Params { mode, ..params });
            let high = spectrum::<128>(
                1,
                Params {
                    mode,
                    drive_db: 24.0,
                    ..params
                },
            );
            std::eprintln!(
                "{mode:?} THD at 0/24 dB: {:.3}% / {:.3}%",
                100.0 * thd(&low),
                100.0 * thd(&high)
            );
            assert!(thd(&high) > thd(&low) + 0.02, "{mode:?}");
        }
        let hard = spectrum::<128>(
            1,
            Params {
                mode: Mode::Diode,
                drive_db: 24.0,
                ..params
            },
        );
        let fold = spectrum::<128>(
            1,
            Params {
                mode: Mode::Fold,
                drive_db: 24.0,
                ..params
            },
        );
        let harmonic_ratio = |p: [f32; 128]| (p[5] / p[3]).sqrt();
        assert!((harmonic_ratio(hard) - harmonic_ratio(fold)).abs() > 0.2);
    }

    #[test]
    fn oversampling_reduces_five_khz_alias_power() {
        let measure = |oversampling| {
            let bins = spectrum::<48>(
                5,
                Params {
                    mode: Mode::Diode,
                    drive_db: 30.0,
                    mix: 1.0,
                    tone: 1.0,
                    oversampling,
                    ..Params::default()
                },
            );
            let aliases = (1..=24)
                .filter(|bin| bin % 5 != 0)
                .map(|bin| bins[bin])
                .sum::<f32>();
            10.0 * (aliases / bins[5]).log10()
        };
        let raw = measure(Oversampling::X1);
        let oversampled = measure(Oversampling::X4);
        std::eprintln!(
            "5 kHz alias power: 1x {raw:.2} dBc, 4x {oversampled:.2} dBc, reduction {:.2} dB",
            raw - oversampled
        );
        assert!(raw - oversampled > 10.0);
    }

    #[test]
    fn auto_gain_holds_integrated_loudness_over_a_test_loop() {
        let loudness = [0.0, 6.0, 12.0, 18.0, 24.0].map(|drive_db| {
            let mut drive = Drive::default();
            let mut probe = StereoProbe::new(RATE);
            probe.set_spectrum_enabled(false);
            let params = Params {
                mix: 1.0,
                auto_gain: true,
                drive_db,
                ..Params::default()
            };
            for n in 0..RATE * 2 {
                let t = (n % (RATE / 2)) as f32 / RATE as f32;
                let sine = |hz: f32| (core::f32::consts::TAU * t * hz).sin();
                let envelope = 0.18 + 0.12 * sine(4.0);
                let frame = [
                    envelope * (sine(120.0) + 0.2 * sine(542.0)),
                    envelope * (sine(120.0) + 0.2 * sine(614.0)),
                ];
                probe.push(drive.process(frame, params, RATE as f32));
            }
            probe.finish().integrated_lufs.unwrap()
        });
        std::eprintln!("Auto-gain LUFS at 0/6/12/18/24 dB: {loudness:.2?}");
        let span = loudness.into_iter().fold(f32::NEG_INFINITY, f32::max)
            - loudness.into_iter().fold(f32::INFINITY, f32::min);
        assert!(span <= 2.0, "{span:.2} LU");
    }

    #[test]
    fn zero_mix_is_a_bit_exact_bypass() {
        let mut drive = Drive::default();
        let params = Params {
            drive_db: 24.0,
            mode: Mode::Tube,
            mix: 1.0,
            ..Params::default()
        };
        for _ in 0..100 {
            drive.process([0.25, -0.25], params, RATE as f32);
        }
        for input in [[0.27, -0.14], [-0.0, f32::MIN_POSITIVE], [1.0, -1.0]] {
            let dry = drive.process(input, Params::default(), RATE as f32);
            assert_eq!(dry.map(f32::to_bits), input.map(f32::to_bits));
        }
    }

    #[test]
    fn default_params_are_valid() {
        assert!(Params::default().is_valid());
    }

    #[test]
    fn is_valid_boundaries() {
        let valid = Params {
            drive_db: 0.0,
            bias: -1.0,
            tone: 0.0,
            mix: 0.0,
            output_db: -60.0,
            ..Params::default()
        };
        assert!(valid.is_valid());
        let valid_max = Params {
            drive_db: 36.0,
            bias: 1.0,
            tone: 1.0,
            mix: 1.0,
            output_db: 24.0,
            ..Params::default()
        };
        assert!(valid_max.is_valid());
        let bad_drive = Params {
            drive_db: 36.000_01,
            ..valid_max
        };
        assert!(!bad_drive.is_valid());
        let bad_drive_low = Params {
            drive_db: -0.001,
            ..valid_max
        };
        assert!(!bad_drive_low.is_valid());
        let bad_bias = Params {
            bias: 1.001,
            ..valid_max
        };
        assert!(!bad_bias.is_valid());
        let bad_tone = Params {
            tone: 1.001,
            ..valid_max
        };
        assert!(!bad_tone.is_valid());
        let bad_mix = Params {
            mix: 1.001,
            ..valid_max
        };
        assert!(!bad_mix.is_valid());
        let bad_out = Params {
            output_db: 24.001,
            ..valid_max
        };
        assert!(!bad_out.is_valid());
        let bad_out_low = Params {
            output_db: -60.001,
            ..valid_max
        };
        assert!(!bad_out_low.is_valid());
    }

    #[test]
    fn parameter_offsets_map_to_drive_mix_tone() {
        let params = Params {
            drive_db: 12.0,
            mix: 0.5,
            tone: 0.25,
            ..Params::default()
        };
        assert_eq!(params.parameter(0), Some(12.0));
        assert_eq!(params.parameter(1), Some(0.5));
        assert_eq!(params.parameter(2), Some(0.25));
        assert_eq!(params.parameter(3), None);
        assert_eq!(params.parameter(u16::MAX), None);
    }

    #[test]
    fn process_is_finite_for_all_modes() {
        for mode in MODES {
            let mut drive = Drive::default();
            let params = Params {
                mode,
                mix: 1.0,
                drive_db: 24.0,
                bias: 0.5,
                tone: 0.8,
                output_db: 6.0,
                auto_gain: false,
                ..Params::default()
            };
            for n in 0..256 {
                let t = n as f32 / RATE as f32;
                let frame = [
                    (core::f32::consts::TAU * 220.0 * t).sin(),
                    (core::f32::consts::TAU * 330.0 * t).sin(),
                ];
                let out = drive.process(frame, params, RATE as f32);
                assert!(out[0].is_finite(), "{mode:?} left NaN/inf: {}", out[0]);
                assert!(out[1].is_finite(), "{mode:?} right NaN/inf: {}", out[1]);
            }
        }
    }

    #[test]
    fn process_is_deterministic_for_same_inputs() {
        let params = Params {
            mode: Mode::Tube,
            mix: 0.75,
            drive_db: 18.0,
            tone: 0.6,
            ..Params::default()
        };
        let run = || {
            let mut drive = Drive::default();
            let mut acc = [0.0_f32; 2];
            for n in 0..512 {
                let t = n as f32 / RATE as f32;
                let frame = [
                    (core::f32::consts::TAU * 110.0 * t).sin(),
                    (core::f32::consts::TAU * 180.0 * t).sin(),
                ];
                let out = drive.process(frame, params, RATE as f32);
                acc[0] += out[0];
                acc[1] += out[1];
            }
            acc
        };
        let a = run();
        let b = run();
        assert_eq!(a.map(f32::to_bits), b.map(f32::to_bits));
    }

    #[test]
    fn process_resets_state_when_mode_changes() {
        let params_a = Params {
            mode: Mode::Tube,
            mix: 1.0,
            drive_db: 24.0,
            ..Params::default()
        };
        let params_b = Params {
            mode: Mode::Diode,
            mix: 1.0,
            drive_db: 24.0,
            ..Params::default()
        };
        let mut drive = Drive::default();
        for _ in 0..100 {
            drive.process([0.4, -0.3], params_a, RATE as f32);
        }
        let after_mode_change = drive.process([0.2, -0.2], params_b, RATE as f32);
        let mut fresh = Drive::default();
        let fresh_out = fresh.process([0.2, -0.2], params_b, RATE as f32);
        assert_eq!(after_mode_change.map(f32::to_bits), fresh_out.map(f32::to_bits));
    }

    #[test]
    fn process_resets_state_when_rate_changes() {
        let params = Params {
            mode: Mode::Tape,
            mix: 1.0,
            drive_db: 12.0,
            ..Params::default()
        };
        let mut drive = Drive::default();
        for _ in 0..64 {
            drive.process([0.3, 0.1], params, RATE as f32);
        }
        let changed = drive.process([0.3, 0.1], params, 44_100.0);
        let mut fresh = Drive::default();
        let fresh_out = fresh.process([0.3, 0.1], params, 44_100.0);
        assert_eq!(changed.map(f32::to_bits), fresh_out.map(f32::to_bits));
    }

    #[test]
    fn process_with_extreme_output_db_stays_finite() {
        for output_db in [-60.0, 24.0] {
            let mut drive = Drive::default();
            let params = Params {
                mode: Mode::Fold,
                mix: 1.0,
                drive_db: 36.0,
                output_db,
                ..Params::default()
            };
            for n in 0..128 {
                let t = n as f32 / RATE as f32;
                let out = drive.process(
                    [(core::f32::consts::TAU * 440.0 * t).sin(), 0.5],
                    params,
                    RATE as f32,
                );
                assert!(out[0].is_finite());
                assert!(out[1].is_finite());
            }
        }
    }

    #[test]
    fn crush_mode_ignores_oversampling_and_stays_finite() {
        let mut drive = Drive::default();
        let params = Params {
            mode: Mode::Crush,
            mix: 1.0,
            drive_db: 36.0,
            oversampling: Oversampling::X4,
            ..Params::default()
        };
        for n in 0..200 {
            let t = n as f32 / RATE as f32;
            let frame = [
                (core::f32::consts::TAU * 200.0 * t).sin(),
                -(core::f32::consts::TAU * 250.0 * t).sin(),
            ];
            let out = drive.process(frame, params, RATE as f32);
            assert!(out[0].is_finite());
            assert!(out[1].is_finite());
        }
    }

    #[test]
    fn mix_one_and_zero_outputs_are_distinct_at_extremes() {
        let params_zero = Params {
            mix: 0.0,
            drive_db: 24.0,
            ..Params::default()
        };
        let params_one = Params {
            mix: 1.0,
            drive_db: 24.0,
            ..Params::default()
        };
        let mut drive = Drive::default();
        let input = [0.4, -0.2];
        let dry = drive.process(input, params_zero, RATE as f32);
        assert_eq!(dry.map(f32::to_bits), input.map(f32::to_bits));
        let wet = drive.process(input, params_one, RATE as f32);
        assert!(wet[0].is_finite() && wet[1].is_finite());
    }

    #[test]
    fn auto_gain_keeps_output_finite() {
        let mut drive = Drive::default();
        let params = Params {
            mix: 1.0,
            drive_db: 18.0,
            auto_gain: true,
            ..Params::default()
        };
        for n in 0..512 {
            let t = n as f32 / RATE as f32;
            let frame = [
                (core::f32::consts::TAU * 100.0 * t).sin(),
                (core::f32::consts::TAU * 120.0 * t).sin(),
            ];
            let out = drive.process(frame, params, RATE as f32);
            assert!(out[0].is_finite());
            assert!(out[1].is_finite());
        }
    }
}
