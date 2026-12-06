// SPDX-License-Identifier: BSD-3-Clause
// Copyright (c) 2026, Josiah Alan Lee

//! Neural and recurrent spectrum cores ported at the author's request from
//! Leviathan_Droid's neural.hpp, neural_weights.hpp and recurrent.hpp at
//! 455a9a300db925c5640ad34080f2a59b0a8a6970. See CLEANROOM.md.
//!
//! These small models were trained on synthetic Fourier targets and synthetic
//! control trajectories, not recorded audio. Decoder weights are shared static
//! data. Spectrum interpolation and recurrent history belong to the host lane
//! or patch node and must survive ordinary note-on/release operations.

use crate::droid_math::{sin_radians, tanh};

pub(crate) const INTERVAL: usize = 32;
pub(crate) type Spectrum = [f32; 16];

// Preserve the decimal weights from the pinned source. 4x16 input weights,
// 16 hidden biases, 16x16 output weights, then 16 output biases.
// Trained on synthetic labeled Fourier targets: 384 train / 96 holdout,
// deterministic seed 0x4f1bbcdd, 140 SGD epochs. Source-reported holdout
// coefficient MSE: 0.02865195 -> 0.00159688.
#[allow(clippy::excessive_precision)]
#[rustfmt::skip]
static FACTORY_WEIGHTS: [f32; 352] = [
    -0.31963207, 0.03145311, 0.01078275, 0.05943057, -0.07086494, 0.01059701, -0.51004375, 0.22726897,
    -0.08592058, 0.10466699, -0.14268991, -0.14988844, -0.06588337, -0.01274458, 0.04302505, 0.15179317,
    -0.06161167, 0.01808543, -0.01779042, 0.05076500, -0.02417813, 0.07380337, -0.05887164, -0.05809446,
    0.04072746, -0.08616121, -0.03721843, -0.21927042, -0.12765920, -0.08936458, -0.03233421, -0.14256368,
    -0.06189954, -0.14069724, -0.19765964, -0.13386867, 0.00163861, -0.08236909, 0.20848942, -0.09683248,
    0.14178502, -0.01101768, -0.16328833, 0.14557010, 0.33681139, -0.00978339, 0.06874586, -0.02776116,
    0.24917003, -0.07179943, -0.28373537, -0.06091177, -0.16872362, 0.00329430, -0.02240982, -0.03943152,
    0.11998437, -0.03643466, 0.09759567, -0.14752457, -0.04054640, -0.07905191, 0.15404084, -0.00102395,
    -0.12614737, 0.43706100, -0.05686295, 0.18971222, 0.07493883, -0.15142342, -0.05071132, 0.04272978,
    -0.14534040, 0.11531668, 0.15542414, 0.17793452, -0.24327376, 0.01329685, -0.11947716, 0.02587051,
    0.25669765, 0.11392393, 0.17341406, 0.15296933, 0.01405603, -0.10956165, 0.09084390, 0.21967885,
    -0.09402068, 0.13481721, 0.00313596, -0.28783971, -0.16619944, 0.24825778, -0.06266776, 0.08453187,
    -0.12614788, 0.11262419, -0.05381817, -0.04425820, -0.06481511, -0.06678600, 0.12649510, -0.10404887,
    -0.12272749, 0.11668013, -0.16601111, -0.03285531, 0.03458011, 0.16433262, -0.16137058, -0.03292765,
    0.19545763, 0.09668154, -0.04488190, 0.02641768, -0.13048412, -0.16142732, 0.08427425, 0.11913814,
    0.21476851, -0.01386245, -0.15729742, -0.01506473, -0.05800129, 0.04937196, 0.04657618, 0.18794443,
    -0.13734757, -0.08986346, -0.13748599, 0.05997680, 0.14638058, 0.09916556, 0.03397961, -0.09257133,
    0.00881785, 0.07259414, -0.17642760, -0.09547233, -0.00200569, -0.04530962, -0.09801832, -0.04563551,
    0.12462963, 0.16427432, 0.14894382, 0.03482793, 0.00646511, 0.08636048, 0.20319222, -0.01896462,
    0.10183027, 0.16456453, -0.09905458, 0.11691816, -0.23007951, -0.02392813, 0.11382956, -0.06248549,
    0.06452239, -0.14930928, -0.01298509, 0.05200690, 0.06014555, -0.12524637, -0.00964046, -0.04572419,
    0.01063862, -0.00194219, -0.11505814, 0.16728217, -0.12413674, -0.07785864, -0.06161243, 0.11090597,
    -0.04164416, 0.04364050, -0.00161464, -0.07120777, 0.00914446, -0.08275595, 0.10725368, 0.18613781,
    0.03057076, -0.07352619, -0.02121691, 0.02746153, -0.08997142, -0.11922866, 0.03099069, 0.08503858,
    0.11309359, -0.09407692, -0.12216505, -0.09844161, 0.01158488, -0.13229639, 0.12023096, -0.08205436,
    -0.21195318, -0.02710579, 0.02514720, -0.09451248, -0.00105316, 0.02972682, 0.15906781, 0.12932491,
    0.04194682, 0.15660034, -0.03133848, -0.21539985, -0.02642232, 0.02834535, 0.07095586, -0.06329281,
    0.04768632, 0.12886331, -0.11095622, 0.14538379, -0.12263693, -0.05935907, 0.05733505, -0.07383436,
    -0.15556299, -0.18193118, 0.05489695, 0.10594628, -0.11737748, -0.05906616, -0.16744815, -0.00136785,
    0.07349127, 0.06929405, 0.00834567, -0.02024901, -0.20889516, -0.10789341, -0.04518548, 0.14788526,
    0.16079817, 0.04921346, 0.11209164, 0.12417247, -0.09790391, -0.05130554, 0.10592488, 0.00270701,
    -0.05690689, 0.11506823, 0.05955101, 0.05078396, 0.05807236, -0.14838284, 0.10351133, 0.02487133,
    -0.00429938, -0.15110637, -0.03158627, 0.10370831, -0.13956783, -0.05280784, -0.02104591, -0.09262224,
    0.07555078, -0.16011059, 0.00590475, 0.05957556, -0.12280466, 0.11020949, 0.06201462, 0.08085158,
    -0.07454213, 0.19443134, 0.02281022, -0.02115366, -0.14080604, 0.13134927, 0.05732288, -0.02563282,
    -0.04034746, 0.14203529, -0.09049652, 0.05418359, -0.08543189, -0.06106874, -0.04563261, 0.11222682,
    -0.17920072, -0.11199061, -0.06374514, 0.04031736, 0.04884242, 0.05727200, -0.09039398, 0.06152980,
    -0.00282946, 0.13343086, 0.14303736, -0.06985122, -0.14741203, 0.10684163, 0.03058713, -0.10644633,
    -0.11874092, 0.13939008, -0.06137305, 0.09663581, -0.02734968, -0.00996867, 0.02455280, 0.10265933,
    -0.15721988, 0.02214441, -0.15249260, -0.07992582, 0.02170759, 0.00287156, 0.11874150, -0.06991342,
    0.13917243, 0.05065271, 0.08979902, 0.00401813, 0.07894320, -0.00508956, -0.03461652, 0.08633505,
    -0.14609905, 0.18264833, 0.03564321, 0.11479173, 0.07662772, -0.03321078, 0.02282161, 0.08792956,
    0.24900978, -0.05911273, 0.16166032, 0.03521489, 0.08439331, -0.01473077, 0.04209084, 0.04703649,
    0.02278428, -0.03176400, -0.00370048, 0.03143823, -0.07858669, -0.04805983, -0.05925608, -0.05844409,
];

// Teacher-forced fit to a synthetic coupled nonlinear control trajectory:
// 2048 train / 512 holdout, seed 0x78c51a12, 75 SGD epochs. Source-reported
// one-step held-out MSE: 0.13506206 -> 0.00023291.
#[allow(clippy::excessive_precision)]
#[rustfmt::skip]
static RECURRENT_WEIGHTS: [f32; 36] = [
    0.787264709, 0.133603182, -0.060126007, -0.050558274, 0.203392357, -0.000405680, 0.163891972, -0.002318107,
    -0.035600066, 0.755073210, 0.102423709, -0.024175941, -0.004563450, 0.211239341, 0.008885825, 0.156287845,
    -0.062636691, -0.078191572, 0.787358224, 0.154906766, 0.163423626, 0.000930581, 0.206735997, -0.002203999,
    0.128008382, -0.025377520, -0.052821089, 0.757949653, 0.005960187, 0.165321535, -0.001310390, 0.214626796,
    -0.000132520, 0.001902882, -0.003748973, -0.000378671,
];

#[inline]
fn unit(value: f32) -> f32 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(0.0, 1.0)
    }
}

/// Decode four resolved controls to eight sine/cosine coefficient pairs.
/// Keep accumulation in source order and normalize the coefficient L1 sum
/// to at most 0.85, independently of harmonic phase alignment.
pub(crate) fn decode(latent: [f32; 4]) -> Spectrum {
    let mut hidden = [0.0; 16];
    for h in 0..16 {
        let mut sum = FACTORY_WEIGHTS[64 + h];
        for i in 0..4 {
            sum += FACTORY_WEIGHTS[4 * h + i] * (2.0 * unit(latent[i]) - 1.0);
        }
        hidden[h] = tanh(sum);
    }
    let mut result = [0.0; 16];
    let mut norm = 0.0;
    for k in 0..16 {
        let mut sum = FACTORY_WEIGHTS[336 + k];
        for h in 0..16 {
            sum += FACTORY_WEIGHTS[80 + k * 16 + h] * hidden[h];
        }
        result[k] = sum.clamp(-1.0, 1.0);
        norm += result[k].abs();
    }
    if norm > 0.85 {
        let scale = 0.85 / norm;
        for value in &mut result {
            *value *= scale;
        }
    }
    result
}

/// Shared, 32-sample coefficient and wet-mix interpolation. Call target at
/// the control tick, advance once per audio sample, then sample for every
/// active voice. Sampling is immutable and never advances a shared clock.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SpectralState {
    value: Spectrum,
    increment: Spectrum,
    pub(crate) mix: f32,
    mix_step: f32,
    remaining: u8,
    pub(crate) active: bool,
}

impl Default for SpectralState {
    fn default() -> Self {
        Self::new()
    }
}

impl SpectralState {
    pub(crate) const fn new() -> Self {
        Self {
            value: [0.0; 16],
            increment: [0.0; 16],
            mix: 0.0,
            mix_step: 0.0,
            remaining: 0,
            active: false,
        }
    }

    pub(crate) fn target(&mut self, next: Spectrum, wet: f32) {
        for k in 0..16 {
            let target = if next[k].is_finite() { next[k] } else { 0.0 };
            self.increment[k] = (target - self.value[k]) / INTERVAL as f32;
        }
        self.mix_step = (unit(wet) - self.mix) / INTERVAL as f32;
        self.remaining = INTERVAL as u8;
        self.active = true;
    }

    pub(crate) fn advance(&mut self) {
        if self.remaining > 0 {
            for k in 0..16 {
                self.value[k] += self.increment[k];
            }
            self.mix += self.mix_step;
            self.remaining -= 1;
        }
    }

    pub(crate) fn sample(&self, phase: f32, inc: f32) -> f32 {
        let sine = sin_radians(core::f32::consts::TAU * phase);
        let cosine = sin_radians(core::f32::consts::TAU * (phase + 0.25));
        if !self.active || self.mix <= 0.0 {
            return 0.65 * sine;
        }
        let mut s = sine;
        let mut c = cosine;
        let mut y = 0.0;
        for h in 1..=8 {
            // Source attenuation: fully present through 0.40 cycles/sample,
            // linearly removed by 0.48, including the fundamental.
            let gain = unit((0.48 - inc * h as f32) / 0.08);
            if gain <= 0.0 {
                break;
            }
            y += gain * (self.value[2 * (h - 1)] * s + self.value[2 * (h - 1) + 1] * c);
            let next_s = s * cosine + c * sine;
            c = c * cosine - s * sine;
            s = next_s;
        }
        let dry = 0.65 * sine;
        dry + (y - dry) * unit(self.mix)
    }
}

/// Four recurrent controls with a 100 Hz elapsed-time clock. Hosts reset
/// this on source deactivation or panic, not on individual note events.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RecurrentState {
    state: [f32; 4],
    elapsed: f64,
}

impl Default for RecurrentState {
    fn default() -> Self {
        Self::new()
    }
}

impl RecurrentState {
    pub(crate) const fn new() -> Self {
        Self {
            state: [0.0; 4],
            elapsed: 0.0,
        }
    }

    pub(crate) fn reset(&mut self) {
        *self = Self::new();
    }

    fn step(&mut self, latent: [f32; 4]) {
        let mut next = [0.0; 4];
        for i in 0..4 {
            let mut x = RECURRENT_WEIGHTS[32 + i];
            for j in 0..4 {
                x += RECURRENT_WEIGHTS[8 * i + j] * self.state[j];
                x += RECURRENT_WEIGHTS[8 * i + 4 + j] * (2.0 * unit(latent[j]) - 1.0);
            }
            next[i] = if x.is_finite() { tanh(x) } else { 0.0 };
        }
        self.state = next;
    }

    /// Advance control history, normally by 32 / sample_rate seconds. A
    /// malformed interval cannot induce an unbounded audio-thread catch-up:
    /// nonfinite/negative time is ignored and a call is capped at one second
    /// (at most 100 recurrent steps). Normal source timing is unchanged.
    pub(crate) fn advance(&mut self, latent: [f32; 4], seconds: f64, depth: f32) -> [f32; 4] {
        if seconds.is_finite() && seconds > 0.0 {
            self.elapsed += seconds.min(1.0);
        }
        while self.elapsed >= 0.01 {
            self.elapsed -= 0.01;
            self.step(latent);
        }
        let mix = unit(depth);
        let mut out = [0.0; 4];
        for j in 0..4 {
            let input = if latent[j].is_finite() {
                latent[j]
            } else {
                0.0
            };
            out[j] = unit(input + (0.5 + 0.5 * self.state[j] - input) * mix);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Reader {
        bytes: &'static [u8],
        cursor: usize,
    }

    impl Reader {
        fn u32(&mut self) -> u32 {
            let result =
                u32::from_le_bytes(self.bytes[self.cursor..self.cursor + 4].try_into().unwrap());
            self.cursor += 4;
            result
        }

        fn f32(&mut self) -> f32 {
            f32::from_bits(self.u32())
        }

        fn f64(&mut self) -> f64 {
            let result =
                f64::from_le_bytes(self.bytes[self.cursor..self.cursor + 8].try_into().unwrap());
            self.cursor += 8;
            result
        }

        fn array<const N: usize>(&mut self) -> [f32; N] {
            core::array::from_fn(|_| self.f32())
        }
    }

    #[test]
    fn trained_models_and_shared_clocks_match_observed_cpp_headers() {
        let bytes = include_bytes!("../tests/fixtures/droid_spectrum_455a9a3.bin");
        assert_eq!(&bytes[..8], b"LDSPC001");
        let mut reference = Reader { bytes, cursor: 8 };
        for weight in FACTORY_WEIGHTS {
            assert_eq!(weight.to_bits(), reference.f32().to_bits());
        }
        for weight in RECURRENT_WEIGHTS {
            assert_eq!(weight.to_bits(), reference.f32().to_bits());
        }
        let decoder_cases = reference.u32();
        assert_eq!(decoder_cases, 89);
        for case in 0..decoder_cases {
            let latent = reference.array();
            let expected: Spectrum = reference.array();
            let actual = decode(latent);
            for k in 0..16 {
                assert!(
                    (actual[k] - expected[k]).abs() <= 1.5e-7,
                    "decoder {case}, coefficient {k}: {} != {}",
                    actual[k],
                    expected[k]
                );
            }
            assert!(actual.iter().map(|x| x.abs()).sum::<f32>() <= 0.850_000_4);
        }
        let spectral_cases = reference.u32();
        assert_eq!(spectral_cases, 9);
        for case in 0..spectral_cases {
            let inc = reference.f32();
            let frames = reference.u32();
            let mut state = SpectralState::new();
            for frame in 0..frames {
                if reference.u32() != 0 {
                    let next = reference.array();
                    let wet = reference.f32();
                    state.target(next, wet);
                }
                state.advance();
                let phase = reference.f32();
                let expected: Spectrum = reference.array();
                // Supplying the observed target isolates exact f32 ramps
                // from the separately checked elementary-function tolerance.
                assert_eq!(state.value, expected, "ramp {case}, sample {frame}");
                assert_eq!(state.mix, reference.f32());
                assert_eq!(state.mix_step, reference.f32());
                assert_eq!(u32::from(state.remaining), reference.u32());
                assert_eq!(u32::from(state.active), reference.u32());
                let expected_sample = reference.f32();
                let actual = state.sample(phase, inc);
                assert!(
                    (actual - expected_sample).abs() <= 3.0e-7,
                    "spectrum {case}, sample {frame}: {actual} != {expected_sample}"
                );
            }
        }
        let recurrent_cases = reference.u32();
        assert_eq!(recurrent_cases, 5);
        for _ in 0..recurrent_cases {
            let rate = reference.u32();
            let checkpoints = reference.u32();
            let mut state = RecurrentState::new();
            for point in 0..checkpoints {
                let repeats = reference.u32();
                if reference.u32() != 0 {
                    state.reset();
                }
                let latent = reference.array();
                let seconds = reference.f64();
                let depth = reference.f32();
                let expected_out: [f32; 4] = reference.array();
                let expected_state: [f32; 4] = reference.array();
                let expected_elapsed = reference.f64();
                let mut actual = [0.0; 4];
                for _ in 0..repeats {
                    actual = state.advance(latent, seconds, depth);
                }
                for k in 0..4 {
                    assert!(
                        (actual[k] - expected_out[k]).abs() <= 4.0e-7,
                        "recurrent output {rate}/{point}/{k}: {} != {}",
                        actual[k],
                        expected_out[k]
                    );
                    assert!(
                        (state.state[k] - expected_state[k]).abs() <= 5.0e-7,
                        "recurrent state {rate}/{point}/{k}: {} != {}",
                        state.state[k],
                        expected_state[k]
                    );
                }
                assert_eq!(
                    state.elapsed, expected_elapsed,
                    "100 Hz clock {rate}/{point}"
                );
            }
        }
        assert_eq!(reference.cursor, reference.bytes.len());
    }

    #[test]
    fn spectrum_advances_once_per_sample_and_sampling_is_immutable() {
        let mut state = SpectralState::new();
        let target = decode([0.25, 0.35, 0.5, 0.5]);
        state.target(target, 1.0);
        for _ in 0..INTERVAL {
            state.advance();
            let before = state;
            for voice in 0..8 {
                assert!(state.sample(voice as f32 / 8.0, 0.01).is_finite());
            }
            assert_eq!(state.value, before.value);
            assert_eq!(state.remaining, before.remaining);
            assert_eq!(state.mix, before.mix);
        }
        assert_eq!(state.remaining, 0);
        assert_eq!(state.mix, 1.0);
        let settled = state.value;
        for _ in 0..100 {
            state.advance();
        }
        assert_eq!(state.value, settled);
        for k in 0..16 {
            assert!((settled[k] - target[k]).abs() <= 1.5e-7);
        }
    }

    #[test]
    fn source_attenuation_and_dry_sine_are_preserved() {
        let mut fundamental = SpectralState::new();
        let mut coefficients = [0.0; 16];
        coefficients[0] = 0.8;
        fundamental.target(coefficients, 1.0);
        for _ in 0..INTERVAL {
            fundamental.advance();
        }
        let full = fundamental.sample(0.25, 0.4);
        let half = fundamental.sample(0.25, 0.44);
        assert!((full - 0.8).abs() < 1.0e-6);
        assert!((half - 0.4).abs() < 1.0e-6);
        assert_eq!(fundamental.sample(0.25, 0.48), 0.0);
        fundamental.target([0.0; 16], 0.0);
        for _ in 0..INTERVAL {
            fundamental.advance();
        }
        assert!((fundamental.sample(0.25, 0.48) - 0.65).abs() < 1.0e-6);
        assert_eq!(SpectralState::new().sample(0.25, 0.48), 0.65);
    }

    #[test]
    fn recurrence_uses_elapsed_time_and_runs_at_zero_depth() {
        let latent = [0.8, 0.2, 0.7, 0.1];
        let mut fine = RecurrentState::new();
        let mut coarse = RecurrentState::new();
        for _ in 0..1000 {
            fine.advance(latent, 0.001, 0.0);
        }
        for _ in 0..100 {
            coarse.advance(latent, 0.01, 1.0);
        }
        assert_eq!(fine.state, coarse.state);
        assert!(fine.state.iter().any(|x| x.abs() > 0.1));
        let dry = fine.advance(latent, 0.0, 0.0);
        assert_eq!(dry, latent);
        let wet = fine.advance(latent, 0.0, 1.0);
        for k in 0..4 {
            assert!((wet[k] - (0.5 + 0.5 * fine.state[k])).abs() < 1.0e-7);
        }
        fine.reset();
        assert_eq!(fine.state, [0.0; 4]);
        assert_eq!(fine.elapsed, 0.0);
    }

    #[test]
    fn malformed_inputs_are_bounded_and_model_data_is_not_per_state() {
        assert!(core::mem::size_of::<SpectralState>() <= 144);
        assert!(core::mem::size_of::<RecurrentState>() <= 24);
        let invalid = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::MAX];
        let coefficients = decode(invalid);
        assert!(coefficients.iter().all(|x| x.is_finite()));
        assert!(coefficients.iter().map(|x| x.abs()).sum::<f32>() <= 0.850_000_4);
        let mut recurrent = RecurrentState::new();
        for seconds in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.0, f64::MAX] {
            let out = recurrent.advance(invalid, seconds, f32::NAN);
            assert!(out.iter().all(|x| x.is_finite() && (0.0..=1.0).contains(x)));
            assert!((0.0..0.01).contains(&recurrent.elapsed));
        }
    }

    #[test]
    fn decode_is_deterministic_and_bounded() {
        for latent in [
            [0.0_f32, 0.0, 0.0, 0.0],
            [1.0, 1.0, 1.0, 1.0],
            [0.25, 0.5, 0.75, 1.0],
            [-1.0, -2.0, 3.0, 100.0],
        ] {
            let a = decode(latent);
            let b = decode(latent);
            assert_eq!(a, b);
            assert!(a.iter().all(|x| x.is_finite()));
            assert!(a.iter().all(|x| x.abs() <= 1.0));
            assert!(a.iter().map(|x| x.abs()).sum::<f32>() <= 0.850_000_4);
        }
    }

    #[test]
    fn spectral_target_ramps_to_target_and_completes() {
        let mut state = SpectralState::new();
        let target = decode([0.3, 0.6, 0.9, 0.15]);
        state.target(target, 1.0);
        assert!(state.active);
        for _ in 0..INTERVAL {
            state.advance();
        }
        for k in 0..16 {
            assert!((state.value[k] - target[k]).abs() < 1.0e-5);
        }
        assert!((state.mix - 1.0).abs() < 1.0e-6);
        assert_eq!(state.remaining, 0);
    }

    #[test]
    fn spectral_target_replaces_non_finite_entries_with_zero() {
        let mut state = SpectralState::new();
        let mut target = [0.5_f32; 16];
        target[0] = f32::NAN;
        target[1] = f32::INFINITY;
        target[2] = f32::NEG_INFINITY;
        state.target(target, f32::NAN);
        for _ in 0..INTERVAL {
            state.advance();
        }
        assert!(state.value.iter().all(|x| x.is_finite()));
        assert!(state.mix.is_finite());
        assert!(state.increment.iter().all(|x| x.is_finite()));
        assert!((state.value[0]).abs() < 1.0e-5);
    }

    #[test]
    fn spectral_sample_without_active_target_is_dry() {
        let state = SpectralState::new();
        let phase = 0.37_f32;
        let expected = 0.65 * sin_radians(core::f32::consts::TAU * phase);
        assert_eq!(state.sample(phase, 0.01), expected);
        assert_eq!(state.sample(0.0, 0.01), 0.0);
        assert!(state.sample(0.13, 0.5).is_finite());
    }

    #[test]
    fn decode_zero_latent_is_finite_and_bounded() {
        let coefficients = decode([0.0, 0.0, 0.0, 0.0]);
        assert!(coefficients.iter().all(|x| x.is_finite()));
        assert!(coefficients.iter().all(|x| x.abs() <= 1.0));
        assert!(coefficients.iter().map(|x| x.abs()).sum::<f32>() <= 0.850_000_4);
    }

    #[test]
    fn spectral_advance_with_no_active_target_is_noop() {
        let mut state = SpectralState::new();
        let before = state;
        state.advance();
        assert_eq!(state.value, before.value);
        assert_eq!(state.mix, before.mix);
        assert_eq!(state.remaining, before.remaining);
    }

    #[test]
    fn recurrent_reset_restores_defaults() {
        let mut recurrent = RecurrentState::new();
        recurrent.advance([0.4, 0.6, 0.2, 0.8], 0.5, 1.0);
        recurrent.reset();
        assert_eq!(recurrent.state, [0.0; 4]);
        assert_eq!(recurrent.elapsed, 0.0);
    }

    #[test]
    fn recurrent_advance_caps_elapsed_at_one_second() {
        let mut recurrent = RecurrentState::new();
        let out = recurrent.advance([0.5, 0.5, 0.5, 0.5], 10.0, 1.0);
        assert!(out.iter().all(|x| x.is_finite() && (0.0..=1.0).contains(x)));
        assert!(recurrent.elapsed < 0.01);
        assert!(recurrent.elapsed >= 0.0);
    }
}
