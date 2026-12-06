// SPDX-License-Identifier: BSD-3-Clause
//! Allocation-free stereo loop buffer for the pickup looper.
//!
//! Storage lives with the caller (like echo storage) and is passed in as a
//! mutable slice; this struct only owns the read/write heads and loop length.
//! Overdub mixes new input into the existing sample with a feedback amount, so
//! a loop can be layered without first clearing it. See
//! `docs/PICKUP_LOOPER.md`.

/// Default maximum pickup loop duration per slot (8 seconds; 768k frames @ 96 kHz).
pub const PICKUP_MAX_SECONDS: f32 = 8.0;

/// Compute the caller-owned stereo frame capacity for one pickup looper slot.
pub fn pickup_loop_capacity(sample_rate: f32) -> usize {
    let sr = if sample_rate.is_finite() {
        sample_rate.clamp(8_000.0, 192_000.0)
    } else {
        48_000.0
    };
    (sr * PICKUP_MAX_SECONDS) as usize
}

#[derive(Clone, Debug, Default)]
pub struct LoopBuffer {
    read: usize,
    write: usize,
    length: usize,
}

impl LoopBuffer {
    pub fn length(&self) -> usize {
        self.length
    }

    pub fn read_pos(&self) -> usize {
        self.read
    }

    pub fn write_pos(&self) -> usize {
        self.write
    }

    /// Set the loop length in frames. `length = 0` disarms the buffer (record
    /// and play become no-ops). A length larger than storage is clamped, and
    /// both heads restart at zero.
    pub fn set_length(&mut self, storage_len: usize, length: usize) {
        self.length = length.min(storage_len);
        self.read = 0;
        self.write = 0;
    }

    /// Retune an armed loop without restarting it. Both heads retain their
    /// normalized positions, rounded to the nearest sample; explicit length
    /// edits and retriggers can still use their separate restart operations.
    pub fn resize_preserving_phase(&mut self, storage_len: usize, length: usize) {
        let next = length.min(storage_len);
        if self.length == 0 || next == 0 {
            self.set_length(storage_len, next);
        } else if self.length != next {
            let previous = self.length;
            let scale = next as f64 / previous as f64;
            let rescale = |position: usize| {
                (((position % previous) as f64 * scale + 0.5) as usize) % next
            };
            self.read = rescale(self.read);
            self.write = rescale(self.write);
            self.length = next;
        }
    }

    pub fn clear(&mut self, storage: &mut [[f32; 2]]) {
        for frame in storage.iter_mut() {
            *frame = [0.0, 0.0];
        }
        self.read = 0;
        self.write = 0;
    }

    /// Reset the playback head to the loop start without touching the audio.
    pub fn retrigger(&mut self) {
        self.read = 0;
    }

    /// Reset the record head to the loop start.
    pub fn begin_capture(&mut self) {
        self.write = 0;
    }

    /// Align the record head with the current playback head so mid-loop overdubs
    /// land in phase with what is playing.
    pub fn sync_write_to_read(&mut self) {
        self.write = self.read;
    }

    /// Write one frame with overdub: `out = old * (1 - feedback) + input * feedback`.
    #[inline]
    pub fn record(&mut self, storage: &mut [[f32; 2]], input: [f32; 2], feedback: f32) {
        let eff_len = self.length.min(storage.len());
        if eff_len == 0 {
            return;
        }
        if self.write >= eff_len {
            self.write %= eff_len;
        }
        let feedback = if feedback.is_finite() { feedback.clamp(0.0, 1.0) } else { 0.0 };
        let in_l = if input[0].is_finite() { input[0] } else { 0.0 };
        let in_r = if input[1].is_finite() { input[1] } else { 0.0 };
        let old = storage[self.write];
        let old_l = if old[0].is_finite() { old[0] } else { 0.0 };
        let old_r = if old[1].is_finite() { old[1] } else { 0.0 };
        storage[self.write] = [
            old_l * (1.0 - feedback) + in_l * feedback,
            old_r * (1.0 - feedback) + in_r * feedback,
        ];
        self.write = (self.write + 1) % eff_len;
    }

    /// Read the current playback frame and advance.
    #[inline]
    pub fn play(&mut self, storage: &[[f32; 2]]) -> [f32; 2] {
        let eff_len = self.length.min(storage.len());
        if eff_len == 0 {
            return [0.0, 0.0];
        }
        if self.read >= eff_len {
            self.read %= eff_len;
        }
        let frame = storage[self.read];
        self.read = (self.read + 1) % eff_len;
        frame
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_writes_and_wraps() {
        let mut buffer = LoopBuffer::default();
        let mut storage = [[0.0; 2]; 4];
        buffer.set_length(4, 4);
        for i in 0..6 {
            buffer.record(&mut storage, [i as f32, 0.0], 1.0);
        }
        // Wrapped: positions 4 and 5 overwrote positions 0 and 1.
        assert_eq!(storage[0][0], 4.0);
        assert_eq!(storage[1][0], 5.0);
        assert_eq!(storage[2][0], 2.0);
        assert_eq!(storage[3][0], 3.0);
    }

    #[test]
    fn play_reads_and_wraps() {
        let mut buffer = LoopBuffer::default();
        let storage = [[0.0, 0.0], [1.0, 2.0], [3.0, 4.0], [5.0, 6.0]];
        buffer.set_length(storage.len(), storage.len());
        let mut seen = Vec::new();
        for _ in 0..6 {
            seen.push(buffer.play(&storage)[0]);
        }
        assert_eq!(seen, vec![0.0, 1.0, 3.0, 5.0, 0.0, 1.0]);
    }

    #[test]
    fn overdub_mixes_rather_than_replaces() {
        let mut buffer = LoopBuffer::default();
        let mut storage = [[1.0, 0.0], [1.0, 0.0], [1.0, 0.0], [1.0, 0.0]];
        buffer.set_length(4, 4);
        buffer.record(&mut storage, [1.0, 0.0], 0.5);
        // old 1.0 * 0.5 + input 1.0 * 0.5 = 1.0
        assert_eq!(storage[0][0], 1.0);
        buffer.clear(&mut storage);
        buffer.set_length(4, 4);
        buffer.record(&mut storage, [1.0, 0.0], 0.5);
        // old 0.0 * 0.5 + input 1.0 * 0.5 = 0.5
        assert_eq!(storage[0][0], 0.5);
    }

    #[test]
    fn set_length_clamps_and_disarms_at_zero() {
        let mut buffer = LoopBuffer::default();
        let storage = [[0.0; 2]; 4];
        buffer.set_length(4, 100);
        assert_eq!(buffer.length(), 4);
        buffer.set_length(4, 0);
        assert_eq!(buffer.length(), 0);
        assert_eq!(buffer.play(&storage), [0.0, 0.0]);
    }

    #[test]
    fn non_finite_input_and_short_storage_never_panic_or_poison() {
        let mut buffer = LoopBuffer::default();
        let mut storage = [[0.25, -0.25]; 4];
        buffer.set_length(4, 4);
        buffer.record(&mut storage, [f32::NAN, f32::INFINITY], 0.5);
        assert!(storage[0][0].is_finite() && storage[0][1].is_finite());
        assert_eq!(storage[0], [0.125, -0.125]);
        // Shorter storage slice than configured length stays in-bounds.
        let mut short = [[0.0; 2]; 2];
        buffer.record(&mut short, [0.8, 0.4], 1.0);
        let out = buffer.play(&short);
        assert!(out[0].is_finite() && out[1].is_finite());
    }

    #[test]
    fn tempo_resize_preserves_both_head_phases_and_handles_disarmed_storage() {
        let mut buffer = LoopBuffer::default();
        let mut storage = [[0.0; 2]; 16];
        buffer.set_length(16, 8);
        for _ in 0..3 {
            buffer.record(&mut storage, [0.5; 2], 1.0);
            buffer.play(&storage);
        }
        buffer.resize_preserving_phase(16, 16);
        assert_eq!((buffer.read_pos(), buffer.write_pos()), (6, 6));
        buffer.resize_preserving_phase(16, 8);
        assert_eq!((buffer.read_pos(), buffer.write_pos()), (3, 3));
        buffer.resize_preserving_phase(0, 8);
        assert_eq!((buffer.length(), buffer.read_pos(), buffer.write_pos()), (0, 0, 0));
        buffer.resize_preserving_phase(16, 8);
        assert_eq!((buffer.length(), buffer.read_pos(), buffer.write_pos()), (8, 0, 0));
    }

    #[test]
    fn pickup_loop_capacity_clamps_sample_rate_and_defaults_non_finite() {
        assert_eq!(pickup_loop_capacity(48_000.0), 384_000);
        assert_eq!(pickup_loop_capacity(96_000.0), 768_000);
        // Below the 8 kHz floor clamps up; above 192 kHz clamps down.
        assert_eq!(pickup_loop_capacity(0.0), 64_000);
        assert_eq!(pickup_loop_capacity(1_000.0), 64_000);
        assert_eq!(pickup_loop_capacity(200_000.0), 1_536_000);
        assert_eq!(pickup_loop_capacity(192_000.0), 1_536_000);
        // Non-finite rates fall back to the 48 kHz default.
        assert_eq!(pickup_loop_capacity(f32::NAN), 384_000);
        assert_eq!(pickup_loop_capacity(f32::INFINITY), 384_000);
        assert_eq!(pickup_loop_capacity(f32::NEG_INFINITY), 384_000);
        // Huge finite rates stay clamped finite (8 s * clamped rate).
        assert_eq!(pickup_loop_capacity(f32::MAX), 1_536_000);
    }

    #[test]
    fn set_length_resets_heads_to_zero() {
        let mut buffer = LoopBuffer::default();
        let mut storage = [[0.0; 2]; 4];
        buffer.set_length(4, 4);
        for _ in 0..3 {
            buffer.record(&mut storage, [0.5; 2], 1.0);
            buffer.play(&storage);
        }
        assert_ne!((buffer.read_pos(), buffer.write_pos()), (0, 0));
        buffer.set_length(4, 4);
        assert_eq!(buffer.read_pos(), 0);
        assert_eq!(buffer.write_pos(), 0);
    }

    #[test]
    fn record_with_zero_length_is_noop() {
        let mut buffer = LoopBuffer::default();
        let mut storage = [[1.0, 2.0]; 4];
        buffer.set_length(4, 0);
        buffer.record(&mut storage, [9.0, 9.0], 1.0);
        assert_eq!(storage[0], [1.0, 2.0]);
        assert_eq!(buffer.write_pos(), 0);
    }

    #[test]
    fn record_with_empty_storage_is_noop() {
        let mut buffer = LoopBuffer::default();
        let mut storage: [[f32; 2]; 0] = [];
        buffer.set_length(4, 4);
        buffer.record(&mut storage, [1.0, 1.0], 1.0);
        assert_eq!(buffer.write_pos(), 0);
    }

    #[test]
    fn play_with_empty_storage_returns_zeros() {
        let mut buffer = LoopBuffer::default();
        let storage: [[f32; 2]; 0] = [];
        buffer.set_length(4, 4);
        assert_eq!(buffer.play(&storage), [0.0, 0.0]);
        assert_eq!(buffer.read_pos(), 0);
    }

    #[test]
    fn record_feedback_is_clamped_to_zero_one() {
        let mut buffer = LoopBuffer::default();
        let mut storage = [[1.0, 0.5]; 4];
        buffer.set_length(4, 4);
        buffer.record(&mut storage, [2.0, 0.25], 2.5); // > 1.0 clamps to 1.0
        assert_eq!(storage[0], [2.0, 0.25]);
        let mut buffer = LoopBuffer::default();
        let mut storage = [[1.0, 0.5]; 4];
        buffer.set_length(4, 4);
        buffer.record(&mut storage, [2.0, 0.25], -1.0); // < 0.0 clamps to 0.0
        assert_eq!(storage[0], [1.0, 0.5]);
    }

    #[test]
    fn record_non_finite_feedback_behaves_as_zero() {
        let mut buffer = LoopBuffer::default();
        let mut storage = [[1.0, 0.5]; 4];
        buffer.set_length(4, 4);
        buffer.record(&mut storage, [2.0, 2.0], f32::NAN);
        assert_eq!(storage[0], [1.0, 0.5]);
        let mut buffer = LoopBuffer::default();
        let mut storage = [[1.0, 0.5]; 4];
        buffer.set_length(4, 4);
        buffer.record(&mut storage, [2.0, 2.0], f32::INFINITY);
        assert_eq!(storage[0], [1.0, 0.5]);
    }

    #[test]
    fn record_replaces_content_at_full_feedback() {
        let mut buffer = LoopBuffer::default();
        let mut storage = [[1.0, 1.0]; 4];
        buffer.set_length(4, 4);
        buffer.record(&mut storage, [0.25, -0.5], 1.0);
        assert_eq!(storage[0], [0.25, -0.5]);
    }

    #[test]
    fn record_preserves_old_content_at_zero_feedback() {
        let mut buffer = LoopBuffer::default();
        let mut storage = [[1.0, 2.0]; 4];
        buffer.set_length(4, 4);
        buffer.record(&mut storage, [9.0, 9.0], 0.0);
        assert_eq!(storage[0], [1.0, 2.0]);
    }

    #[test]
    fn record_with_write_out_of_bounds_wraps() {
        let mut buffer = LoopBuffer::default();
        let mut storage = [[0.0; 2]; 4];
        buffer.set_length(4, 4);
        for _ in 0..3 {
            buffer.record(&mut storage, [0.5; 2], 1.0);
        }
        // write = 3; shorter storage slice of length 2 forces a wrap of 3 -> 1.
        let mut short = [[0.0; 2]; 2];
        buffer.record(&mut short, [1.0, 1.0], 1.0);
        assert_eq!(short[1], [1.0, 1.0]);
        assert_eq!(buffer.write_pos(), 0);
    }

    #[test]
    fn play_with_read_out_of_bounds_wraps() {
        let mut buffer = LoopBuffer::default();
        let storage = [[1.0, 2.0], [3.0, 4.0], [5.0, 6.0], [7.0, 8.0]];
        buffer.set_length(4, 4);
        for _ in 0..3 {
            buffer.play(&storage);
        }
        // Short storage slice of length 2: read = 3 -> wraps to 1.
        let short = [[9.0, 9.0], [8.0, 8.0]];
        let out = buffer.play(&short);
        assert_eq!(out, [8.0, 8.0]);
    }

    #[test]
    fn clear_zeroes_storage_and_resets_heads() {
        let mut buffer = LoopBuffer::default();
        let mut storage = [[1.0, 2.0], [3.0, 4.0], [5.0, 6.0], [7.0, 8.0]];
        buffer.set_length(4, 4);
        buffer.record(&mut storage, [1.0; 2], 1.0);
        buffer.play(&storage);
        buffer.clear(&mut storage);
        assert!(storage.iter().all(|f| f[0] == 0.0 && f[1] == 0.0));
        assert_eq!(buffer.read_pos(), 0);
        assert_eq!(buffer.write_pos(), 0);
    }

    #[test]
    fn retrigger_resets_only_playback_head() {
        let mut buffer = LoopBuffer::default();
        let mut storage = [[0.0; 2]; 4];
        buffer.set_length(4, 4);
        for _ in 0..3 {
            buffer.play(&storage);
            buffer.record(&mut storage, [0.5; 2], 1.0);
        }
        let write_before = buffer.write_pos();
        buffer.retrigger();
        assert_eq!(buffer.read_pos(), 0);
        assert_eq!(buffer.write_pos(), write_before);
    }

    #[test]
    fn begin_capture_resets_only_record_head() {
        let mut buffer = LoopBuffer::default();
        let mut storage = [[0.0; 2]; 4];
        buffer.set_length(4, 4);
        for _ in 0..3 {
            buffer.record(&mut storage, [0.5; 2], 1.0);
            buffer.play(&storage);
        }
        let read_before = buffer.read_pos();
        buffer.begin_capture();
        assert_eq!(buffer.write_pos(), 0);
        assert_eq!(buffer.read_pos(), read_before);
    }

    #[test]
    fn sync_write_to_read_aligns_heads() {
        let mut buffer = LoopBuffer::default();
        let mut storage = [[0.0; 2]; 4];
        buffer.set_length(4, 4);
        for _ in 0..3 {
            buffer.play(&storage);
            buffer.record(&mut storage, [0.5; 2], 1.0);
        }
        buffer.sync_write_to_read();
        assert_eq!(buffer.write_pos(), buffer.read_pos());
    }

    #[test]
    fn resize_preserving_phase_same_length_is_noop() {
        let mut buffer = LoopBuffer::default();
        let mut storage = [[0.0; 2]; 4];
        buffer.set_length(4, 4);
        for _ in 0..2 {
            buffer.play(&storage);
            buffer.record(&mut storage, [0.5; 2], 1.0);
        }
        let (read, write) = (buffer.read_pos(), buffer.write_pos());
        buffer.resize_preserving_phase(4, 4);
        assert_eq!((buffer.read_pos(), buffer.write_pos()), (read, write));
    }

    #[test]
    fn resize_preserving_phase_keeps_heads_in_bounds() {
        let mut buffer = LoopBuffer::default();
        let mut storage = [[0.0; 2]; 16];
        buffer.set_length(16, 8);
        for _ in 0..5 {
            buffer.play(&storage);
            buffer.record(&mut storage, [0.5; 2], 1.0);
        }
        buffer.resize_preserving_phase(16, 1);
        assert_eq!(buffer.length(), 1);
        assert!(buffer.read_pos() < 1);
        assert!(buffer.write_pos() < 1);
        buffer.resize_preserving_phase(16, 16);
        assert_eq!(buffer.length(), 16);
        assert!(buffer.read_pos() < 16);
        assert!(buffer.write_pos() < 16);
    }

    #[test]
    fn determinism_same_sequence_produces_same_storage() {
        let run = || {
            let mut buffer = LoopBuffer::default();
            let mut storage = [[0.0; 2]; 8];
            buffer.set_length(8, 8);
            for i in 0..10 {
                buffer.record(&mut storage, [i as f32 * 0.5, -i as f32 * 0.25], 0.75);
                buffer.play(&storage);
            }
            storage
        };
        let a = run();
        let b = run();
        assert_eq!(a, b);
    }

    #[test]
    fn play_advances_read_head_and_wraps() {
        let mut buffer = LoopBuffer::default();
        let storage = [[0.0; 2]; 4];
        buffer.set_length(4, 4);
        for _ in 0..4 {
            buffer.play(&storage);
        }
        assert_eq!(buffer.read_pos(), 0);
        buffer.play(&storage);
        assert_eq!(buffer.read_pos(), 1);
    }
}
