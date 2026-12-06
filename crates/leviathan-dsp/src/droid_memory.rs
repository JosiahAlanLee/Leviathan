// SPDX-License-Identifier: BSD-3-Clause
// Copyright (c) 2026, Josiah Alan Lee

//! Rolling capture and granular playback from the author's Leviathan Droid.
//!
//! The host allocates each two-second PCM bank before rendering. This module
//! keeps only its cursor, validity and voice state; a logical clear never
//! touches the large storage slice. Render every reader before calling
//! [`AudioMemory::capture`] for the current frame.

use crate::droid_math::{exp2_wide, sin_radians, tanh};

/// Source capture modes. Off freezes the existing history and its DC state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CaptureMode {
    #[default]
    Off,
    Replace,
    Overdub,
}

impl CaptureMode {
    pub const ALL: [Self; 3] = [Self::Off, Self::Replace, Self::Overdub];

    pub const fn from_index(index: usize) -> Self {
        match index {
            1 => Self::Replace,
            2 => Self::Overdub,
            _ => Self::Off,
        }
    }

    pub const fn index(self) -> usize {
        match self {
            Self::Off => 0,
            Self::Replace => 1,
            Self::Overdub => 2,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Replace => "Replace",
            Self::Overdub => "Overdub",
        }
    }
}

/// The source's two-second bank capacity, with its 8–192 kHz allocation cap.
/// Invalid host rates use 48 kHz; normal source rates retain f32 arithmetic.
pub fn capacity_for_rate(rate: f32) -> usize {
    let rate = if rate.is_finite() { rate } else { 48_000.0 };
    (2.0 * rate.clamp(8_000.0, 192_000.0)) as usize
}

#[inline]
fn unit(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Small state for one host-owned mono rolling bank.
#[derive(Clone, Debug, Default)]
pub struct AudioMemory {
    capacity: usize,
    head: u64,
    used: usize,
    dc: f32,
    generation: u32,
}

impl AudioMemory {
    /// `storage` passed to capture/view must contain at least this many cells.
    /// A zero capacity is a safe, permanently empty bank.
    pub const fn new(capacity: usize) -> Self {
        Self {
            capacity,
            head: 0,
            used: 0,
            dc: 0.0,
            generation: 0,
        }
    }

    pub const fn capacity(&self) -> usize {
        self.capacity
    }
    pub const fn count(&self) -> usize {
        self.used
    }
    pub const fn end(&self) -> u64 {
        self.head
    }
    pub const fn begin(&self) -> u64 {
        self.head - self.used as u64
    }
    pub const fn version(&self) -> u32 {
        self.generation
    }

    /// Invalidate history in constant time. Previously written cells cannot
    /// leak into a new overdub until this generation fills the entire bank.
    pub fn clear(&mut self) {
        self.used = 0;
        self.dc = 0.0;
        self.generation = self.generation.wrapping_add(1);
    }

    pub fn view<'a>(&self, storage: &'a [f32]) -> MemoryView<'a> {
        if self.capacity == 0 || storage.len() < self.capacity {
            return MemoryView::empty();
        }
        MemoryView {
            samples: &storage[..self.capacity],
            head: self.head,
            used: self.used,
            generation: self.generation,
        }
    }

    /// Capture one frame after every voice has read this frame's history.
    /// The source removes DC, applies tanh(2*x), then optionally retains up to
    /// 85% of the overwritten cell. Nonfinite input is treated as silence.
    pub fn capture(
        &mut self,
        storage: &mut [f32],
        input: f32,
        mode: CaptureMode,
        retention: f32,
        dc_coef: f32,
    ) {
        if mode == CaptureMode::Off || self.capacity == 0 || storage.len() < self.capacity {
            return;
        }
        // u64 exhaustion requires millions of years at supported rates. It
        // still has defined fail-silent behavior instead of a debug panic.
        if self.head == u64::MAX {
            self.clear();
            self.head = 0;
        }
        let input = if input.is_finite() { input } else { 0.0 };
        let mut clean = input - self.dc;
        // A pair of opposite finite f32 extremes can overflow subtraction.
        // Recover the small DC state instead of poisoning every later frame;
        // ordinary finite audio retains the source's exact update order.
        if !clean.is_finite() {
            self.dc = 0.0;
            clean = input;
        }
        let next_dc = self.dc + unit(dc_coef) * clean;
        self.dc = if next_dc.is_finite() { next_dc } else { 0.0 };
        let current = tanh(2.0 * clean);
        let index = (self.head % self.capacity as u64) as usize;
        let old = if self.used == self.capacity {
            storage[index]
        } else {
            0.0
        };
        let keep = if mode == CaptureMode::Overdub {
            0.85 * unit(retention)
        } else {
            0.0
        };
        storage[index] = ((1.0 - keep) * current + keep * old).clamp(-1.0, 1.0);
        self.head += 1;
        self.used = (self.used + 1).min(self.capacity);
    }
}

/// Immutable current-frame history. The borrow prevents writes through this
/// storage while a voice or analyzer is reading it.
#[derive(Clone, Copy, Debug)]
pub struct MemoryView<'a> {
    samples: &'a [f32],
    head: u64,
    used: usize,
    generation: u32,
}

impl MemoryView<'_> {
    pub const fn empty() -> Self {
        Self {
            samples: &[],
            head: 0,
            used: 0,
            generation: 0,
        }
    }

    pub const fn capacity(self) -> usize {
        self.samples.len()
    }
    pub const fn count(self) -> usize {
        self.used
    }
    pub const fn end(self) -> u64 {
        self.head
    }
    pub const fn begin(self) -> u64 {
        self.head - self.used as u64
    }
    pub const fn version(self) -> u32 {
        self.generation
    }

    /// Linear interpolation in absolute sample coordinates. Future, cleared
    /// and overwritten addresses all return silence.
    pub fn read(self, pos: f64) -> f32 {
        if !pos.is_finite()
            || self.used == 0
            || pos < self.begin() as f64
            || pos > (self.head - 1) as f64
        {
            return 0.0;
        }
        let i = pos as u64;
        let j = i.saturating_add(1).min(self.head - 1);
        let a = self.samples[(i % self.samples.len() as u64) as usize];
        let b = self.samples[(j % self.samples.len() as u64) as usize];
        a + (b - a) * (pos - i as f64) as f32
    }

    /// Place a complete forward/reverse grain inside valid current history.
    /// Capture may overwrite older positions later; read() rejects them.
    pub fn location(self, lookback: f32, span: f64, reverse: bool) -> f64 {
        if self.used < 2 || !span.is_finite() || span < 0.0 || span > (self.used - 1) as f64 {
            return -1.0;
        }
        let start = self.begin() as f64;
        let latest = (self.head - 1) as f64 - span;
        let low = latest - (latest - start) * f64::from(unit(lookback));
        if reverse {
            low + span
        } else {
            low
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Grain {
    pos: f64,
    step: f64,
    age: u32,
    length: u32,
}

/// Two bounded, independently windowed grains for one Droid note.
#[derive(Clone, Debug)]
pub struct GranularVoice {
    grains: [Grain; 2],
    wait: i32,
    bank: usize,
    version: u32,
    random: u32,
}

impl Default for GranularVoice {
    fn default() -> Self {
        Self {
            grains: [Grain::default(); 2],
            wait: 0,
            bank: usize::MAX,
            version: 0,
            random: 1,
        }
    }
}

impl GranularVoice {
    pub fn seed(&mut self, value: u32) {
        self.random = value.max(1);
    }

    fn noise(&mut self) -> f32 {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 17;
        self.random ^= self.random << 5;
        (self.random >> 8) as f32 / 8_388_607.5 - 1.0
    }

    pub fn sample(
        &mut self,
        mem: MemoryView<'_>,
        bank: usize,
        rate: f32,
        note_ratio: f32,
        xyzw: [f32; 4],
        reverse: bool,
    ) -> f32 {
        if self.bank != bank || self.version != mem.version() {
            self.bank = bank;
            self.version = mem.version();
            self.grains = [Grain::default(); 2];
            self.wait = 0;
        }
        if mem.count() < 64 {
            self.grains = [Grain::default(); 2];
            self.wait = 0;
            return 0.0;
        }
        let [x, y, z, w] = xyzw.map(unit);
        let rate = if rate.is_finite() {
            rate.clamp(8_000.0, 768_000.0)
        } else {
            48_000.0
        };
        let note_ratio = if note_ratio.is_finite() {
            note_ratio
        } else {
            1.0
        };
        if self.wait <= 0 {
            if let Some(slot) = self.grains.iter().position(|g| g.length == 0) {
                let speed = (f64::from(note_ratio) * exp2_wide(2.0 * (f64::from(z) - 0.5)))
                    .clamp(0.125, 4.0);
                let desired = (rate * (0.012 + 0.168 * y * y)) as u32;
                let length = desired
                    .max(8)
                    .min((((mem.count() - 1) as f64 / speed) as u32).saturating_add(1));
                if length >= 8 {
                    let span = f64::from(length - 1) * speed;
                    let position = unit(x + 0.18 * w * self.noise());
                    let at = mem.location(position, span, reverse);
                    if at >= 0.0 {
                        self.grains[slot] = Grain {
                            pos: at,
                            step: if reverse { -speed } else { speed },
                            age: 0,
                            length,
                        };
                    }
                    self.wait = ((length as f32 * (1.0 - 0.5 * w)) as i32).max(1);
                } else {
                    self.wait = 16;
                }
            } else {
                self.wait = 1;
            }
        }
        self.wait -= 1;
        let mut sum = 0.0;
        for grain in &mut self.grains {
            if grain.length == 0 {
                continue;
            }
            let t = grain.age as f32 / (grain.length - 1) as f32;
            let window = sin_radians(core::f32::consts::PI * t);
            let window = window * window;
            sum += 0.5 * window * mem.read(grain.pos);
            grain.pos += grain.step;
            grain.age += 1;
            if grain.age >= grain.length {
                *grain = Grain::default();
            }
        }
        sum
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capacity_for_rate_clamps_and_handles_nonfinite() {
        assert_eq!(capacity_for_rate(0.0), 16_000);
        assert_eq!(capacity_for_rate(1_000.0), 16_000);
        assert_eq!(capacity_for_rate(48_000.0), 96_000);
        assert_eq!(capacity_for_rate(1_000_000.0), 384_000);
        assert_eq!(capacity_for_rate(f32::NAN), 96_000);
        assert_eq!(capacity_for_rate(f32::INFINITY), 96_000);
        assert_eq!(capacity_for_rate(-5.0), 16_000);
    }

    #[test]
    fn capture_counts_and_rolls_end_without_overwriting_full_bank() {
        let mut state = AudioMemory::new(4);
        let mut storage = [0.0f32; 4];
        for i in 0..6 {
            state.capture(
                &mut storage,
                (i as f32) * 0.1,
                CaptureMode::Replace,
                0.0,
                0.01,
            );
        }
        assert_eq!(state.count(), 4);
        assert_eq!(state.end(), 6);
        assert_eq!(state.begin(), 2);
        let view = state.view(&storage);
        assert_eq!(view.count(), 4);
        assert_eq!(view.begin(), 2);
        assert_eq!(view.end(), 6);
    }

    #[test]
    fn view_read_interpolates_and_rejects_out_of_range() {
        let mut state = AudioMemory::new(4);
        let mut storage = [0.0f32; 4];
        for _ in 0..4 {
            state.capture(&mut storage, 1.0, CaptureMode::Replace, 0.0, 0.0);
        }
        let view = state.view(&storage);
        let expected = tanh(2.0);
        let mid = view.read(1.5);
        assert!((mid - expected).abs() < 1e-6, "mid {mid}");
        assert_eq!(view.read(4.0), 0.0);
        assert_eq!(view.read(-1.0), 0.0);
        assert_eq!(view.read(f64::NAN), 0.0);
        assert_eq!(view.read(f64::INFINITY), 0.0);
    }

    #[test]
    fn off_mode_capture_is_a_no_op() {
        let mut state = AudioMemory::new(4);
        let mut storage = [0.0f32; 4];
        state.capture(&mut storage, 1.0, CaptureMode::Off, 0.0, 0.01);
        assert_eq!(state.count(), 0);
        assert_eq!(state.end(), 0);
        assert_eq!(storage, [0.0f32; 4]);
    }

    #[test]
    fn nonfinite_input_stores_finite_value() {
        let mut state = AudioMemory::new(4);
        let mut storage = [0.0f32; 4];
        state.capture(&mut storage, f32::NAN, CaptureMode::Replace, 0.0, 0.01);
        state.capture(&mut storage, f32::INFINITY, CaptureMode::Replace, 0.0, 0.01);
        assert!(storage[0].is_finite());
        assert!(storage[1].is_finite());
        assert_eq!(state.count(), 2);
    }

    #[test]
    fn clear_resets_count_and_bumps_generation() {
        let mut state = AudioMemory::new(4);
        let mut storage = [0.0f32; 4];
        for _ in 0..2 {
            state.capture(&mut storage, 0.5, CaptureMode::Replace, 0.0, 0.01);
        }
        let before = state.version();
        state.clear();
        assert_eq!(state.count(), 0);
        assert_eq!(state.begin(), state.end());
        assert_ne!(state.version(), before);
        let view = state.view(&storage);
        assert_eq!(view.count(), 0);
        assert_eq!(view.read(0.0), 0.0);
    }

    #[test]
    fn view_with_too_small_storage_is_empty() {
        let mut state = AudioMemory::new(4);
        let mut storage = [0.0f32; 4];
        state.capture(&mut storage, 0.5, CaptureMode::Replace, 0.0, 0.0);
        let small = [0.0f32; 2];
        let view = state.view(&small);
        assert_eq!(view.count(), 0);
        assert_eq!(view.read(0.0), 0.0);
    }

    #[test]
    fn overdub_capture_keeps_storage_bounded_and_finite() {
        let mut state = AudioMemory::new(8);
        let mut storage = [0.0f32; 8];
        for i in 0..64 {
            state.capture(
                &mut storage,
                (i as f32 - 32.0) * 0.05,
                CaptureMode::Overdub,
                0.85,
                0.1,
            );
        }
        assert_eq!(state.count(), 8);
        for &v in storage.iter() {
            assert!(v.is_finite());
            assert!((-1.0..=1.0).contains(&v));
        }
    }

    #[test]
    fn location_rejects_bad_span_and_stays_in_history() {
        let mut state = AudioMemory::new(8);
        let mut storage = [0.0f32; 8];
        for _ in 0..8 {
            state.capture(&mut storage, 0.25, CaptureMode::Replace, 0.0, 0.0);
        }
        let view = state.view(&storage);
        assert_eq!(view.location(0.5, 100.0, false), -1.0);
        assert_eq!(view.location(0.5, f64::NAN, false), -1.0);
        assert_eq!(view.location(0.5, -1.0, false), -1.0);
        let pos = view.location(0.5, 4.0, false);
        assert!(pos >= view.begin() as f64 && pos <= (view.end() - 1) as f64);
        let pos_rev = view.location(0.5, 4.0, true);
        assert!(pos_rev >= view.begin() as f64 && pos_rev <= (view.end() - 1) as f64);
    }

    #[test]
    fn granular_voice_silences_history_under_threshold() {
        let mut voice = GranularVoice::default();
        let mut state = AudioMemory::new(4);
        let mut storage = [0.0f32; 4];
        for _ in 0..4 {
            state.capture(&mut storage, 0.5, CaptureMode::Replace, 0.0, 0.0);
        }
        let view = state.view(&storage);
        assert_eq!(voice.sample(view, 0, 48_000.0, 1.0, [0.0; 4], false), 0.0);
    }

    #[test]
    fn same_sequence_is_deterministic() {
        fn run() -> ([f32; 16], u32) {
            let mut state = AudioMemory::new(16);
            let mut storage = [0.0f32; 16];
            for i in 0..16 {
                state.capture(
                    &mut storage,
                    (i as f32 - 8.0) * 0.1,
                    CaptureMode::Overdub,
                    0.5,
                    0.1,
                );
            }
            let version = state.version();
            (storage, version)
        }
        let (a, av) = run();
        let (b, bv) = run();
        assert_eq!(a, b);
        assert_eq!(av, bv);
    }

    struct Reader {
        bytes: &'static [u8],
        cursor: usize,
    }
    impl Reader {
        fn u32(&mut self) -> u32 {
            let value =
                u32::from_le_bytes(self.bytes[self.cursor..self.cursor + 4].try_into().unwrap());
            self.cursor += 4;
            value
        }
        fn u64(&mut self) -> u64 {
            let value =
                u64::from_le_bytes(self.bytes[self.cursor..self.cursor + 8].try_into().unwrap());
            self.cursor += 8;
            value
        }
        fn f32(&mut self) -> f32 {
            f32::from_bits(self.u32())
        }
        fn f64(&mut self) -> f64 {
            f64::from_bits(self.u64())
        }
    }

    // Only deterministic input stimuli are duplicated from the driver. All
    // expected audio, cursor, placement and grain state comes from C++.
    fn input(n: u32) -> f32 {
        ((n.wrapping_mul(17) % 257) as i32 - 128) as f32 / 128.0 * 0.34
            + ((n.wrapping_mul(7) % 113) as i32 - 56) as f32 / 56.0 * 0.13
    }
    fn stimulus(n: u32, invalid: bool) -> f32 {
        if invalid {
            match n % 7 {
                0 => return f32::NAN,
                1 => return f32::INFINITY,
                2 => return f32::NEG_INFINITY,
                _ => (),
            }
        }
        input(n)
    }
    fn controls(kind: usize, stage: bool) -> [f32; 4] {
        let mut xyzw = [
            [0.0, 0.0, 0.0, 0.0],
            [1.0, 1.0, 1.0, 1.0],
            [0.42, 0.3, 0.5, 0.65],
            [0.79, 0.61, 0.173, 0.81],
            [0.1, 0.0, 0.72, 1.0],
            [1.0, 1.0, 0.93, 1.0],
        ][kind];
        if stage {
            xyzw[0] = 1.0 - xyzw[0];
            xyzw[1] = 0.05 + 0.8 * xyzw[1];
            xyzw[2] = 1.0 - xyzw[2];
        }
        xyzw
    }

    #[test]
    fn rolling_capture_and_continuous_grains_match_observed_cpp() {
        let bytes = include_bytes!("../tests/fixtures/droid_memory_455a9a3.bin");
        assert_eq!(&bytes[..8], b"LDMEM001");
        let mut reference = Reader { bytes, cursor: 8 };
        let mut worst_audio_error = 0.0_f32;
        let mut worst_position_error = 0.0_f64;
        assert_eq!(reference.u32(), 5);
        for case in 0..5 {
            let rate = reference.u32();
            let capacity = reference.u32() as usize;
            assert_eq!(capacity_for_rate(rate as f32), capacity);
            let dc = reference.f32();
            let events = reference.u32();
            let mut state = AudioMemory::new(capacity);
            let mut storage = std::vec![0.0; capacity];
            let mut n = 0;
            for event in 0..events {
                let count = reference.u32();
                let mode = CaptureMode::from_index(reference.u32() as usize);
                let retention = reference.f32();
                if reference.u32() != 0 {
                    state.clear();
                }
                let invalid = reference.u32() != 0;
                for _ in 0..count {
                    state.capture(&mut storage, stimulus(n, invalid), mode, retention, dc);
                    n += 1;
                }
                assert_eq!(
                    state.count(),
                    reference.u32() as usize,
                    "memory count {case}/{event}"
                );
                assert_eq!(state.end(), reference.u64(), "memory head {case}/{event}");
                assert_eq!(
                    state.version(),
                    reference.u32(),
                    "memory version {case}/{event}"
                );
                let view = state.view(&storage);
                for _ in 0..reference.u32() {
                    let pos = reference.f64();
                    let expected = reference.f32();
                    let actual = view.read(pos);
                    let error = (actual - expected).abs();
                    worst_audio_error = worst_audio_error.max(error);
                    assert!(
                        error <= 2.4e-7,
                        "memory read {case}/{event}/{pos}: {actual} != {expected}"
                    );
                }
                for _ in 0..reference.u32() {
                    let lookback = reference.f32();
                    let span = reference.f64();
                    let reverse = reference.u32() != 0;
                    let expected = reference.f64();
                    let actual = view.location(lookback, span, reverse);
                    assert_eq!(
                        actual, expected,
                        "memory location {case}/{event}/{lookback}/{span}/{reverse}"
                    );
                }
            }
        }
        assert_eq!(reference.u32(), 30);
        for case in 0..30 {
            let rate = reference.u32();
            let kind = reference.u32() as usize;
            let fill = reference.u32();
            let seed = reference.u32();
            let frames = reference.u32();
            let dc = reference.f32();
            let ratio = reference.f32();
            let capacity = capacity_for_rate(rate as f32);
            let mut memories = [AudioMemory::new(capacity), AudioMemory::new(capacity)];
            let mut storage = [std::vec![0.0; capacity], std::vec![0.0; capacity]];
            for n in 0..fill {
                memories[0].capture(&mut storage[0], input(n), CaptureMode::Replace, 0.5, dc);
                memories[1].capture(
                    &mut storage[1],
                    -input(n + 371),
                    CaptureMode::Replace,
                    0.5,
                    dc,
                );
            }
            let mut voice = GranularVoice::default();
            voice.seed(seed);
            let mut checkpoint = reference.u32();
            for frame in 0..frames {
                let bank = usize::from(frame >= frames / 3);
                if frame == frames / 2 {
                    memories[bank].clear();
                }
                let xyzw = controls(kind, frame >= frames * 2 / 3);
                let reverse = (kind == 3 || kind == 5) ^ (frame >= frames * 3 / 4);
                let actual = voice.sample(
                    memories[bank].view(&storage[bank]),
                    bank,
                    rate as f32,
                    ratio,
                    xyzw,
                    reverse,
                );
                for b in 0..2 {
                    let value =
                        if b == 0 { 1.0 } else { -1.0 } * input(fill + frame + b as u32 * 371);
                    let mode = if kind == 5 {
                        CaptureMode::Overdub
                    } else {
                        CaptureMode::Replace
                    };
                    memories[b].capture(&mut storage[b], value, mode, 0.73, dc);
                }
                assert!(actual.is_finite() && actual.abs() <= 1.000_001);
                if frame == checkpoint {
                    let expected = reference.f32();
                    let error = (actual - expected).abs();
                    worst_audio_error = worst_audio_error.max(error);
                    assert!(
                        error <= 3.0e-7,
                        "grain sample {case}/{frame}: {actual} != {expected} ({error})"
                    );
                    assert_eq!(
                        voice.wait as u32,
                        reference.u32(),
                        "grain wait {case}/{frame}"
                    );
                    assert_eq!(
                        voice.bank as u32,
                        reference.u32(),
                        "grain bank {case}/{frame}"
                    );
                    assert_eq!(
                        voice.version,
                        reference.u32(),
                        "grain version {case}/{frame}"
                    );
                    assert_eq!(voice.random, reference.u32(), "grain random {case}/{frame}");
                    for (g, grain) in voice.grains.iter().enumerate() {
                        let pos = reference.f64();
                        let step = reference.f64();
                        let error = (grain.pos - pos).abs();
                        worst_position_error = worst_position_error.max(error);
                        assert!(
                            error <= 1.0e-8,
                            "grain position {case}/{frame}/{g}: {} != {pos} ({error})",
                            grain.pos
                        );
                        assert!(
                            (grain.step - step).abs() <= 1.0e-14,
                            "grain increment {case}/{frame}/{g}: {} != {step}",
                            grain.step
                        );
                        assert_eq!(grain.age, reference.u32(), "grain age {case}/{frame}/{g}");
                        assert_eq!(
                            grain.length,
                            reference.u32(),
                            "grain length {case}/{frame}/{g}"
                        );
                    }
                    checkpoint = reference.u32();
                }
            }
            assert_eq!(checkpoint, u32::MAX);
        }
        assert_eq!(reference.cursor, reference.bytes.len());
        std::println!("Droid capture/grains: max observed audio error {worst_audio_error:e}, position error {worst_position_error:e}");
    }

    #[test]
    fn clear_is_logical_and_new_overdubs_cannot_reuse_old_generation() {
        let mut state = AudioMemory::new(8);
        let mut storage = [0.0; 8];
        for _ in 0..16 {
            state.capture(&mut storage, 0.75, CaptureMode::Replace, 0.0, 0.0);
        }
        let old_storage = storage;
        let old_end = state.end();
        state.clear();
        assert_eq!(storage, old_storage);
        assert_eq!(state.end(), old_end);
        assert_eq!(state.count(), 0);
        assert_eq!(state.version(), 1);
        assert_eq!(state.view(&storage).read((old_end - 1) as f64), 0.0);
        for _ in 0..8 {
            state.capture(&mut storage, 0.0, CaptureMode::Overdub, 1.0, 0.0);
        }
        assert_eq!(storage, [0.0; 8]);
    }

    #[test]
    fn off_freezes_capture_and_stale_or_future_addresses_are_silent() {
        let mut state = AudioMemory::new(4);
        let mut storage = [0.0; 4];
        for n in 0..4 {
            state.capture(
                &mut storage,
                n as f32 * 0.1,
                CaptureMode::Replace,
                0.0,
                0.01,
            );
        }
        let before = storage;
        let previous_dc = state.dc;
        state.capture(&mut storage, 1.0, CaptureMode::Off, 1.0, 1.0);
        assert_eq!(state.end(), 4);
        assert_eq!(state.dc, previous_dc);
        assert_eq!(storage, before);
        let old = state.view(&storage).read(1.0);
        state.capture(&mut storage, 0.9, CaptureMode::Replace, 0.0, 0.01);
        let view = state.view(&storage);
        assert_eq!(view.read(0.0), 0.0);
        assert_eq!(view.read(1.0), old);
        assert_eq!(view.read(4.5), 0.0);
        assert_eq!(view.read(5.0), 0.0);
        assert_eq!(view.read(3.5), before[3] + (storage[0] - before[3]) * 0.5);
    }

    #[test]
    fn invalid_storage_and_controls_are_safe_and_bank_state_stays_small() {
        assert_eq!(capacity_for_rate(0.0), 16_000);
        assert_eq!(capacity_for_rate(1_000_000.0), 384_000);
        assert_eq!(capacity_for_rate(f32::NAN), 96_000);
        assert!(core::mem::size_of::<AudioMemory>() <= 40);
        assert!(core::mem::size_of::<GranularVoice>() <= 80);
        let mut empty = AudioMemory::default();
        empty.capture(&mut [], 1.0, CaptureMode::Replace, 1.0, 1.0);
        assert_eq!(empty.count(), 0);
        let mut state = AudioMemory::new(128);
        let mut storage = [0.0; 128];
        state.capture(&mut storage[..64], 1.0, CaptureMode::Replace, 1.0, 1.0);
        assert_eq!(state.count(), 0);
        assert_eq!(state.view(&storage[..64]).count(), 0);
        for n in 0..128 {
            state.capture(&mut storage, input(n), CaptureMode::Replace, 0.5, 0.002);
        }
        let mut voice = GranularVoice::default();
        voice.seed(0);
        assert_eq!(voice.random, 1);
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            state.capture(&mut storage, bad, CaptureMode::Overdub, bad, bad);
            assert!(voice
                .sample(state.view(&storage), 0, bad, bad, [bad; 4], true)
                .is_finite());
        }
        let view = state.view(&storage);
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.0] {
            assert_eq!(view.location(0.5, bad, false), -1.0);
        }
    }

    #[test]
    fn clear_and_bank_switch_invalidate_grains_before_audio_is_read() {
        let mut state = AudioMemory::new(512);
        let mut storage = [0.0; 512];
        for n in 0..512 {
            state.capture(&mut storage, input(n), CaptureMode::Replace, 0.0, 0.0);
        }
        let mut voice = GranularVoice::default();
        let params = [0.4, 0.1, 0.5, 1.0];
        for _ in 0..10 {
            voice.sample(state.view(&storage), 0, 8_000.0, 1.0, params, false);
        }
        assert!(voice.grains.iter().any(|g| g.age > 0));
        let changed = voice.sample(state.view(&storage), 1, 8_000.0, 1.0, params, false);
        assert_eq!(changed, 0.0); // A new grain starts at a zero window.
        assert_eq!(voice.grains[0].age, 1);
        state.clear();
        assert_eq!(
            voice.sample(state.view(&storage), 1, 8_000.0, 1.0, params, false),
            0.0
        );
        assert!(voice.grains.iter().all(|g| g.length == 0));
        assert_eq!(voice.wait, 0);
    }

    #[test]
    fn opposite_finite_extremes_do_not_poison_future_capture() {
        let mut state = AudioMemory::new(16);
        let mut storage = [0.0; 16];
        for input in [f32::MAX, -f32::MAX, f32::MAX, -f32::MAX, 0.25, 0.5] {
            state.capture(&mut storage, input, CaptureMode::Replace, 0.0, 1.0);
            assert!(state.dc.is_finite());
            assert!(storage.iter().all(|value| value.is_finite()));
        }
        assert_eq!(state.dc, 0.5);
        assert_eq!(state.view(&storage).read(5.0), tanh(1.0));
        state.capture(&mut storage, 0.5, CaptureMode::Replace, 0.0, 1.0);
        assert_eq!(state.view(&storage).read(6.0), 0.0);
    }
}
