// SPDX-License-Identifier: BSD-3-Clause
// Copyright (c) 2026, Josiah Alan Lee

//! Spectral imprint ported at the author's request from Leviathan_Droid's
//! `memory.hpp` at 455a9a300db925c5640ad34080f2a59b0a8a6970.
//! See CLEANROOM.md for the source and adaptation boundary.
//!
//! The host builds one analyzer before entering its audio callback and lends
//! it to all readers. The 8 KiB analysis kernels do not belong to a voice or
//! lane. Only the small, interpolated coefficient state is lane/node owned.

use crate::droid_math::{exp2_wide, sin_radians};
use crate::droid_memory::MemoryView;

pub(crate) const INTERVAL: usize = 256;
pub(crate) type Coefficients = [f32; 16];

#[inline]
fn unit(value: f32) -> f32 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(0.0, 1.0)
    }
}

#[inline]
fn sine(phase: f32) -> f32 {
    sin_radians(core::f32::consts::TAU * phase)
}

/// Shared kernels for a 128-sample Hann-windowed, eight-harmonic analysis.
/// Construct this on the host thread, then borrow it on the audio thread.
#[derive(Clone, Debug)]
pub struct ImprintAnalyzer {
    sine: [[f32; 128]; 8],
    cosine: [[f32; 128]; 8],
}

impl Default for ImprintAnalyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl ImprintAnalyzer {
    pub fn new() -> Self {
        let mut analyzer = Self {
            sine: [[0.0; 128]; 8],
            cosine: [[0.0; 128]; 8],
        };
        for h in 1..=8 {
            for i in 0..128 {
                let window = 0.5 - 0.5 * sine(i as f32 / 128.0 + 0.25);
                let phase = (h * i) as f32 / 128.0;
                analyzer.sine[h - 1][i] = window * sine(phase) / 32.0;
                analyzer.cosine[h - 1][i] = window * sine(phase + 0.25) / 32.0;
            }
        }
        analyzer
    }

    /// Read a complete window from valid history. X selects its lookback;
    /// tilt weights the eight harmonics by h^(1.5*(tilt-0.5)). The coefficient
    /// L1 norm is capped at 0.85, exactly as in the source analyzer.
    pub fn analyze(&self, memory: MemoryView<'_>, x: f32, tilt: f32) -> [f32; 16] {
        let mut result = [0.0; 16];
        if memory.count() < 128 {
            return result;
        }
        let position = memory.location(unit(x), 127.0, false);
        if position < 0.0 {
            return result;
        }
        for i in 0..128 {
            let value = memory.read(position + i as f64);
            for h in 0..8 {
                result[2 * h] += value * self.sine[h][i];
                result[2 * h + 1] += value * self.cosine[h][i];
            }
        }

        // Fixed positive integer bases allow powf without a general-purpose
        // logarithm. Keep the source exponent in f32, then evaluate the
        // elementary function with wider intermediates and round once.
        const LOG2_HARMONIC: [f64; 8] = [
            0.0,
            1.0,
            1.584_962_500_721_156,
            2.0,
            2.321_928_094_887_362,
            2.584_962_500_721_156,
            2.807_354_922_057_604,
            3.0,
        ];
        let exponent = 1.5 * (unit(tilt) - 0.5);
        let mut norm = 0.0;
        for h in 0..8 {
            let gain = exp2_wide(LOG2_HARMONIC[h] * f64::from(exponent)) as f32;
            result[2 * h] *= gain;
            result[2 * h + 1] *= gain;
            norm += result[2 * h].abs() + result[2 * h + 1].abs();
        }
        if norm > 0.85 {
            for value in &mut result {
                *value *= 0.85 / norm;
            }
        }
        result
    }
}

/// Shared coefficient history, advanced once per sample before every reader.
/// The bank identity and generation invalidate the previous imprint at the
/// next analysis target. Ordinary note starts do not reset this state.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ImprintState {
    value: Coefficients,
    delta: Coefficients,
    remaining: u16,
    bank: usize,
    version: u32,
}

impl Default for ImprintState {
    fn default() -> Self {
        Self::new()
    }
}

impl ImprintState {
    pub(crate) const fn new() -> Self {
        Self {
            value: [0.0; 16],
            delta: [0.0; 16],
            remaining: 0,
            bank: usize::MAX,
            version: 0,
        }
    }

    pub(crate) fn target(
        &mut self,
        next: Coefficients,
        source: usize,
        generation: u32,
        persistence: f32,
    ) {
        if self.bank != source || self.version != generation {
            *self = Self::new();
            self.bank = source;
            self.version = generation;
        }
        for k in 0..16 {
            let target = if next[k].is_finite() { next[k] } else { 0.0 };
            self.delta[k] =
                (target - self.value[k]) * (1.0 - 0.9 * unit(persistence)) / INTERVAL as f32;
        }
        self.remaining = INTERVAL as u16;
    }

    pub(crate) fn advance(&mut self) {
        if self.remaining > 0 {
            for k in 0..16 {
                self.value[k] += self.delta[k];
            }
            self.remaining -= 1;
        }
    }

    pub(crate) fn sample(&self, phase: f32, increment: f32) -> f32 {
        let sine0 = sine(phase);
        let cosine0 = sine(phase + 0.25);
        let mut sine_h = sine0;
        let mut cosine_h = cosine0;
        let mut output = 0.0;
        for h in 1..=8 {
            let gain = unit((0.48 - increment * h as f32) / 0.08);
            if gain <= 0.0 {
                break;
            }
            output +=
                gain * (self.value[2 * (h - 1)] * sine_h + self.value[2 * (h - 1) + 1] * cosine_h);
            let next_sine = sine_h * cosine0 + cosine_h * sine0;
            cosine_h = cosine_h * cosine0 - sine_h * sine0;
            sine_h = next_sine;
        }
        output
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::droid_memory::{capacity_for_rate, AudioMemory, CaptureMode};

    struct Reader {
        bytes: &'static [u8],
        offset: usize,
    }

    impl Reader {
        fn u32(&mut self) -> u32 {
            let value =
                u32::from_le_bytes(self.bytes[self.offset..self.offset + 4].try_into().unwrap());
            self.offset += 4;
            value
        }

        fn u64(&mut self) -> u64 {
            let value =
                u64::from_le_bytes(self.bytes[self.offset..self.offset + 8].try_into().unwrap());
            self.offset += 8;
            value
        }

        fn f32(&mut self) -> f32 {
            f32::from_bits(self.u32())
        }

        fn coefficients(&mut self) -> Coefficients {
            core::array::from_fn(|_| self.f32())
        }
    }

    #[test]
    fn original_cpp_kernels_analysis_and_continuous_state_match() {
        let bytes = include_bytes!("../tests/fixtures/droid_imprint_455a9a3.bin");
        assert_eq!(&bytes[..8], b"LDIMP001");
        let mut reader = Reader { bytes, offset: 8 };
        let analyzer = ImprintAnalyzer::new();
        let mut kernel_error = 0.0_f32;
        let mut analysis_error = 0.0_f32;
        let mut state_error = 0.0_f32;
        let mut sample_error = 0.0_f32;

        // Each public-source impulse response observes all 16 kernel values
        // for one window position. No private-source-field instrumentation.
        let impulse = reader.f32();
        assert_eq!(reader.u32(), 128);
        let mut storage = std::vec![0.0; capacity_for_rate(8000.0)];
        for at in 0..128 {
            let expected = reader.coefficients();
            let mut memory = AudioMemory::new(storage.len());
            for i in 0..128 {
                memory.capture(
                    &mut storage,
                    if at == i { impulse } else { 0.0 },
                    CaptureMode::Replace,
                    0.0,
                    0.0,
                );
            }
            let observed = analyzer.analyze(memory.view(&storage), 0.0, 0.5);
            for k in 0..16 {
                let error = (observed[k] - expected[k]).abs();
                kernel_error = kernel_error.max(error);
                assert!(
                    error <= 5.0e-9,
                    "kernel position={at} coefficient={k}: {error}"
                );
            }
        }

        let pattern: std::vec::Vec<_> = (0..reader.u32()).map(|_| reader.f32()).collect();
        assert_eq!(pattern.len(), 257);
        let rates = reader.u32();
        assert_eq!(rates, 3);
        let mut analysis_cases = 0;
        for _ in 0..rates {
            let rate = reader.u32();
            let mut storage = std::vec![0.0; capacity_for_rate(rate as f32)];
            let mut memory = AudioMemory::new(storage.len());
            let mut frame = 0;
            for stage in 0..reader.u32() {
                let clear = reader.u32() != 0;
                let frames = reader.u32();
                let mode = match reader.u32() {
                    0 => CaptureMode::Off,
                    1 => CaptureMode::Replace,
                    2 => CaptureMode::Overdub,
                    value => panic!("invalid reference mode {value}"),
                };
                let retention = reader.f32();
                let dc = reader.f32();
                let expected_count = reader.u32();
                let expected_head = reader.u64();
                let expected_version = reader.u32();
                if clear {
                    memory.clear();
                }
                for _ in 0..frames {
                    memory.capture(
                        &mut storage,
                        pattern[frame % pattern.len()],
                        mode,
                        retention,
                        dc,
                    );
                    frame += 1;
                }
                let view = memory.view(&storage);
                assert_eq!(
                    view.count(),
                    expected_count as usize,
                    "rate={rate} stage={stage}"
                );
                assert_eq!(view.end(), expected_head, "rate={rate} stage={stage}");
                assert_eq!(
                    view.version(),
                    expected_version,
                    "rate={rate} stage={stage}"
                );
                for case in 0..reader.u32() {
                    let x = reader.f32();
                    let tilt = reader.f32();
                    let expected = reader.coefficients();
                    let observed = analyzer.analyze(view, x, tilt);
                    let norm: f32 = observed.iter().map(|value| value.abs()).sum();
                    assert!(norm <= 0.850_000_3, "rate={rate} stage={stage} norm={norm}");
                    for k in 0..16 {
                        let error = (observed[k] - expected[k]).abs();
                        analysis_error = analysis_error.max(error);
                        assert!(
                            error <= 1.5e-6,
                            "rate={rate} stage={stage} case={case} coefficient={k}: {error}"
                        );
                    }
                    analysis_cases += 1;
                }
            }
        }
        assert_eq!(analysis_cases, 675);

        let traces = reader.u32();
        assert_eq!(traces, 9);
        let mut checkpoints = 0;
        for trace in 0..traces {
            let increment = reader.f32();
            let mut state = ImprintState::new();
            let mut frames = 0;
            for segment in 0..reader.u32() {
                let next = reader.coefficients();
                let bank = reader.u32() as usize;
                let version = reader.u32();
                let persistence = reader.f32();
                state.target(next, bank, version, persistence);
                assert_eq!(state.bank, bank);
                assert_eq!(state.version, version);
                for point in 0..reader.u32() {
                    let advances = reader.u32();
                    for _ in 0..advances {
                        state.advance();
                    }
                    frames += advances;
                    let phase = reader.f32();
                    let expected_value = reader.coefficients();
                    let expected_delta = reader.coefficients();
                    let remaining = reader.u32();
                    let expected_sample = reader.f32();
                    assert_eq!(state.remaining as u32, remaining);
                    for k in 0..16 {
                        let error = (state.value[k] - expected_value[k]).abs();
                        state_error = state_error.max(error);
                        assert!(
                            error <= 2.0e-7,
                            "trace={trace} segment={segment} point={point} value {k}: {error}"
                        );
                        assert_eq!(
                            state.delta[k], expected_delta[k],
                            "trace={trace} segment={segment} point={point} delta {k}"
                        );
                    }
                    let sample = state.sample(phase, increment);
                    let error = (sample - expected_sample).abs();
                    sample_error = sample_error.max(error);
                    assert!(
                        error <= 5.0e-7,
                        "trace={trace} segment={segment} point={point} sample: {error}"
                    );
                    // Release overlap and multiple readers must not double
                    // advance the shared interpolation history.
                    assert_eq!(state.sample(phase, increment), sample);
                    checkpoints += 1;
                }
            }
            assert_eq!(frames, 1075);
        }
        assert_eq!(checkpoints, 846);
        assert_eq!(reader.offset, bytes.len());
        std::println!(
            "imprint source max errors: kernel={kernel_error:e} analysis={analysis_error:e} \
             state={state_error:e} output={sample_error:e}"
        );
    }

    #[test]
    fn imprint_history_survives_reads_and_resets_at_bank_generation_changes() {
        let mut state = ImprintState::new();
        let mut coefficients = [0.0; 16];
        coefficients[0] = 0.5;
        state.target(coefficients, 0, 0, 0.0);
        for _ in 0..INTERVAL {
            state.advance();
        }
        let before = state.value;
        assert_eq!(state.remaining, 0);
        for _ in 0..1024 {
            assert_eq!(state.sample(0.25, 0.01), 0.5);
            state.advance();
        }
        assert_eq!(state.value, before);
        state.target([0.0; 16], 0, 0, 1.0);
        for _ in 0..INTERVAL {
            state.advance();
        }
        // The source adds the same f32 delta 256 times rather than assigning
        // an algebraic endpoint, so the accumulated rounding is retained.
        assert!((state.value[0] - 0.45).abs() < 5.0e-6);
        state.target([0.0; 16], 0, 1, 1.0);
        assert_eq!(state.value, [0.0; 16]);
        state.advance();
        assert_eq!(state.sample(0.25, 0.01), 0.0);
        state.target(coefficients, 1, 1, 0.0);
        state.advance();
        assert_eq!(state.value[0], 0.5 / INTERVAL as f32);
        state.target(coefficients, 2, 1, 0.0);
        assert_eq!(state.value, [0.0; 16]);
    }

    #[test]
    fn imprint_is_silent_without_valid_history_and_bounds_malformed_controls() {
        let analyzer = ImprintAnalyzer::new();
        assert_eq!(core::mem::size_of::<ImprintAnalyzer>(), 8192);
        assert!(core::mem::size_of::<ImprintState>() <= 160);
        assert_eq!(analyzer.analyze(MemoryView::empty(), 0.0, 0.5), [0.0; 16]);
        let mut storage = [0.0; 256];
        let mut memory = AudioMemory::new(storage.len());
        for i in 0..256 {
            memory.capture(
                &mut storage,
                (i % 7) as f32 / 7.0,
                CaptureMode::Replace,
                0.0,
                0.0,
            );
            if i < 127 {
                assert_eq!(analyzer.analyze(memory.view(&storage), 0.5, 0.5), [0.0; 16]);
            }
        }
        for x in [f32::NAN, f32::NEG_INFINITY, f32::INFINITY, -1.0, 2.0] {
            let coefficients = analyzer.analyze(memory.view(&storage), x, x);
            assert!(coefficients.iter().all(|value| value.is_finite()));
            let mut state = ImprintState::new();
            state.target(coefficients, 0, 0, x);
            for _ in 0..INTERVAL {
                state.advance();
            }
            assert!(state.sample(0.37, 0.01).is_finite());
            assert_eq!(state.sample(0.37, 0.48), 0.0);
        }
        memory.clear();
        assert_eq!(analyzer.analyze(memory.view(&storage), 0.5, 0.5), [0.0; 16]);
    }

    #[test]
    fn analyze_with_empty_memory_returns_zeros() {
        let analyzer = ImprintAnalyzer::new();
        assert_eq!(analyzer.analyze(MemoryView::empty(), 0.5, 0.5), [0.0; 16]);
    }

    #[test]
    fn analyze_with_less_than_128_samples_returns_zeros() {
        let analyzer = ImprintAnalyzer::new();
        let mut storage = [0.0; 256];
        let mut memory = AudioMemory::new(storage.len());
        for _ in 0..100 {
            memory.capture(&mut storage, 0.5, CaptureMode::Replace, 0.0, 0.0);
        }
        assert_eq!(memory.count(), 100);
        assert_eq!(analyzer.analyze(memory.view(&storage), 0.5, 0.5), [0.0; 16]);
    }

    #[test]
    fn analyze_output_is_capped_and_finite() {
        let analyzer = ImprintAnalyzer::new();
        let mut storage = [0.0; 256];
        let mut memory = AudioMemory::new(storage.len());
        for i in 0..256 {
            memory.capture(&mut storage, ((i as f32) * 0.1).sin(), CaptureMode::Replace, 0.0, 0.0);
        }
        let view = memory.view(&storage);
        for x in [0.0, 0.25, 0.5, 0.75, 1.0] {
            for tilt in [0.0, 0.5, 1.0] {
                let out = analyzer.analyze(view, x, tilt);
                let norm: f32 = out.iter().map(|v| v.abs()).sum();
                assert!(out.iter().all(|v| v.is_finite()));
                assert!(norm <= 0.85 + 1.0e-6, "norm {norm}");
            }
        }
    }

    #[test]
    fn analyze_is_deterministic_for_same_inputs() {
        let analyzer = ImprintAnalyzer::new();
        let mut storage = [0.0; 256];
        let mut memory = AudioMemory::new(storage.len());
        for i in 0..256 {
            memory.capture(&mut storage, ((i as f32) * 0.37).cos(), CaptureMode::Replace, 0.0, 0.0);
        }
        let view = memory.view(&storage);
        let a = analyzer.analyze(view, 0.5, 0.5);
        let b = analyzer.analyze(view, 0.5, 0.5);
        assert_eq!(a, b);
    }

    #[test]
    fn analyze_after_clear_returns_zeros() {
        let analyzer = ImprintAnalyzer::new();
        let mut storage = [0.0; 256];
        let mut memory = AudioMemory::new(storage.len());
        for _ in 0..256 {
            memory.capture(&mut storage, 0.5, CaptureMode::Replace, 0.0, 0.0);
        }
        memory.clear();
        assert_eq!(analyzer.analyze(memory.view(&storage), 0.5, 0.5), [0.0; 16]);
    }

    #[test]
    fn state_advances_toward_target() {
        let mut state = ImprintState::new();
        let mut coefficients = [0.0; 16];
        coefficients[0] = 0.5;
        state.target(coefficients, 0, 0, 0.0);
        for _ in 0..INTERVAL {
            state.advance();
        }
        assert!((state.value[0] - 0.5).abs() < 1.0e-3);
    }

    #[test]
    fn state_resets_on_bank_change() {
        let mut state = ImprintState::new();
        let mut coefficients = [0.0; 16];
        coefficients[0] = 0.5;
        state.target(coefficients, 0, 0, 0.0);
        for _ in 0..128 {
            state.advance();
        }
        state.target([0.0; 16], 1, 0, 0.0);
        assert_eq!(state.value, [0.0; 16]);
    }

    #[test]
    fn state_sample_is_finite_and_deterministic() {
        let mut state = ImprintState::new();
        let mut coefficients = [0.0; 16];
        coefficients[0] = 0.25;
        coefficients[2] = 0.1;
        state.target(coefficients, 0, 0, 0.5);
        for _ in 0..10 {
            state.advance();
        }
        let a = state.sample(0.5, 0.01);
        let b = state.sample(0.5, 0.01);
        assert!(a.is_finite());
        assert_eq!(a, b);
    }
}
