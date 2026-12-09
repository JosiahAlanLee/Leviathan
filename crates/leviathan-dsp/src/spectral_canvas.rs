// SPDX-License-Identifier: BSD-3-Clause
//! Rolling time-frequency magnitude canvas for the Séance spectral editor.
//!
//! Storage is caller-owned (`&mut [f32]`, column-major: each column is
//! `bins` contiguous magnitudes). The struct keeps only dimensions and a ring
//! head, so a new column is one `O(bins)` write per frame. See
//! `docs/SPECTRAL_CANVAS.md`.

use crate::seance::{floor_f32, log2_f32};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PaintMode {
    #[default]
    Set,
    Add,
    Multiply,
}

#[derive(Clone, Debug)]
pub struct SpectralCanvas {
    bins: usize,
    cols: usize,
    /// Physical index of the next column to write; `(head + cols - 1) % cols`
    /// is the newest column.
    head: usize,
}

/// Immutable, beat-tied painted image read by the `Canvas` Séance expander.
///
/// The storage is caller-owned and borrowed (the host keeps it in an `Arc`),
/// so the audio thread allocates nothing and never frees the painting. Bands
/// are log-spaced from `f_min_hz` to `f_max_hz`; columns advance with the
/// transport beat so a painting loops with the song.
#[derive(Clone, Copy, Debug)]
pub struct SpectralCanvasImage<'a> {
    bands: usize,
    cols: usize,
    cols_per_beat: u16,
    f_min_hz: f32,
    f_max_hz: f32,
    data: &'a [f32],
}

impl<'a> SpectralCanvasImage<'a> {
    /// Build a borrowed view over `data` (column-major, `bands * cols` cells
    /// in `0..=1`). Returns `None` when the geometry or slice is invalid.
    pub fn new(
        bands: usize,
        cols: usize,
        cols_per_beat: u16,
        f_min_hz: f32,
        f_max_hz: f32,
        data: &'a [f32],
    ) -> Option<Self> {
        if bands == 0 || cols == 0 || cols_per_beat == 0 {
            return None;
        }
        if data.len() < bands * cols {
            return None;
        }
        if f_min_hz <= 0.0 || f_max_hz <= f_min_hz || !f_min_hz.is_finite() || !f_max_hz.is_finite() {
            return None;
        }
        Some(Self { bands, cols, cols_per_beat, f_min_hz, f_max_hz, data })
    }

    pub fn bands(&self) -> usize {
        self.bands
    }

    pub fn cols(&self) -> usize {
        self.cols
    }

    pub fn cols_per_beat(&self) -> u16 {
        self.cols_per_beat
    }

    /// The magnitude cell for a band/column pair. Out-of-range reads are
    /// unity (pass-through in multiply mode) so a short or mis-sized caller
    /// can never silence the audio path unexpectedly.
    #[inline]
    pub fn cell(&self, band: usize, column: usize) -> f32 {
        if band >= self.bands || column >= self.cols {
            return 1.0;
        }
        let value = self.data[column * self.bands + band];
        if value.is_finite() {
            value.clamp(0.0, 1.0)
        } else {
            1.0
        }
    }

    /// The full painted column, `bands` cells. Out-of-range returns an empty
    /// slice.
    #[inline]
    pub fn column(&self, column: usize) -> &'a [f32] {
        if column >= self.cols {
            return &[];
        }
        let start = column * self.bands;
        &self.data[start..start + self.bands]
    }

    /// The playback column for a transport beat position. Columns advance by
    /// `cols_per_beat` each beat and wrap over `cols`, so the full loop is
    /// `cols / cols_per_beat` beats long.
    #[inline]
    pub fn playback_column(&self, beat: f32) -> usize {
        let beat = if beat.is_finite() && beat > 0.0 { beat } else { 0.0 };
        let column = floor_f32(beat * self.cols_per_beat as f32) as isize;
        column.rem_euclid(self.cols as isize) as usize
    }

    /// Log-spaced band index for a frequency in Hz. Frequencies below
    /// `f_min_hz` map to band 0; those above `f_max_hz` map to the top band.
    #[inline]
    pub fn band_index_for_hz(&self, hz: f32) -> usize {
        let span = log2_f32(self.f_max_hz / self.f_min_hz);
        if span <= 0.0 {
            return 0;
        }
        let hz = if hz.is_finite() {
            hz.clamp(self.f_min_hz, self.f_max_hz)
        } else {
            self.f_min_hz
        };
        let pos = log2_f32(hz / self.f_min_hz) / span;
        let band = floor_f32(pos * self.bands as f32) as isize;
        band.clamp(0, self.bands as isize - 1) as usize
    }
}

/// Raw Hann-windowed FFT magnitude of a full-scale sine at `fft_size`
/// (`0.5` coherent gain, one-sided bins): `n / 4`. This is the scale the
/// canvas normalizes against.
#[inline]
pub fn canvas_mag_full(fft_size: usize) -> f32 {
    0.25 * fft_size.max(2) as f32
}

/// Raw FFT magnitude -> canvas magnitude (`0..=1`).
#[inline]
pub fn to_canvas_scale(mag: f32, fft_size: usize) -> f32 {
    if !mag.is_finite() || mag <= 0.0 {
        return 0.0;
    }
    (mag / canvas_mag_full(fft_size)).clamp(0.0, 1.0)
}

/// Canvas magnitude (`0..=1`) -> raw FFT magnitude at full scale.
#[inline]
pub fn from_canvas_scale(painted: f32, fft_size: usize) -> f32 {
    if !painted.is_finite() || painted <= 0.0 {
        return 0.0;
    }
    painted.clamp(0.0, 1.0) * canvas_mag_full(fft_size)
}

/// Host-owned storage of painted canvas images, indexed by Séance slot.
///
/// The audio thread receives this through `CaptureSamples` and borrows a
/// `SpectralCanvasImage` view per frame; it never frees the host's storage.
pub trait SpectralCanvasHost {
    fn image(&self, slot: usize) -> Option<SpectralCanvasImage<'_>>;
}

impl SpectralCanvas {
    pub fn new(bins: usize, cols: usize) -> Self {
        Self { bins, cols: cols.max(1), head: 0 }
    }

    pub fn bins(&self) -> usize {
        self.bins
    }

    pub fn cols(&self) -> usize {
        self.cols
    }

    pub fn len(&self) -> usize {
        self.bins * self.cols
    }

    pub fn is_empty(&self) -> bool {
        self.bins == 0 || self.cols == 0
    }

    #[inline]
    fn physical(&self, logical: usize) -> usize {
        (self.head + logical) % self.cols
    }

    /// Write one new spectral frame as the newest column and advance the ring.
    pub fn write_frame(&mut self, storage: &mut [f32], mag: &[f32]) {
        let column = self.head;
        for bin in 0..self.bins {
            let value = mag.get(bin).copied().unwrap_or(0.0);
            storage[column * self.bins + bin] = if value.is_finite() { value.clamp(0.0, 1.0) } else { 0.0 };
        }
        self.head = (self.head + 1) % self.cols;
    }

    /// Advance one column without writing live audio (scrolls in silence).
    pub fn advance(&mut self, storage: &mut [f32]) {
        self.write_frame(storage, &[]);
    }

    /// The logical column `logical` (`0` = oldest, `cols - 1` = newest).
    pub fn column<'a>(&self, storage: &'a [f32], logical: usize) -> &'a [f32] {
        let physical = self.physical(logical.min(self.cols.saturating_sub(1)));
        &storage[physical * self.bins..physical * self.bins + self.bins]
    }

    pub fn current<'a>(&self, storage: &'a [f32]) -> &'a [f32] {
        self.column(storage, self.cols - 1)
    }

    /// Paint one cell of a logical column.
    pub fn paint(&self, storage: &mut [f32], bin: usize, logical: usize, level: f32, mode: PaintMode) {
        if bin >= self.bins || logical >= self.cols {
            return;
        }
        let index = self.physical(logical) * self.bins + bin;
        let level = if level.is_finite() { level.clamp(0.0, 1.0) } else { 0.0 };
        storage[index] = match mode {
            PaintMode::Set => level,
            PaintMode::Add => (storage[index] + level).clamp(0.0, 1.0),
            PaintMode::Multiply => storage[index] * level,
        };
    }

    /// Write the newest column into a Séance magnitude frame.
    pub fn apply_to(&self, storage: &[f32], held_mag: &mut [f32]) {
        let column = self.current(storage);
        for (out, &value) in held_mag.iter_mut().zip(column) {
            *out = value;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_and_read_round_trip() {
        let mut canvas = SpectralCanvas::new(4, 3);
        let mut storage = vec![0.0_f32; canvas.len()];
        canvas.write_frame(&mut storage, &[0.1, 0.2, 0.3, 0.4]);
        assert_eq!(canvas.current(&storage), &[0.1, 0.2, 0.3, 0.4]);
    }

    #[test]
    fn columns_scroll_in_ring_order() {
        let mut canvas = SpectralCanvas::new(2, 3);
        let mut storage = vec![0.0_f32; canvas.len()];
        canvas.write_frame(&mut storage, &[0.2, 0.2]);
        canvas.write_frame(&mut storage, &[0.4, 0.4]);
        canvas.write_frame(&mut storage, &[0.6, 0.6]);
        // Oldest (logical 0) is the first-written, newest is the last.
        assert_eq!(canvas.column(&storage, 0), &[0.2, 0.2]);
        assert_eq!(canvas.column(&storage, 1), &[0.4, 0.4]);
        assert_eq!(canvas.current(&storage), &[0.6, 0.6]);
        // A fourth frame overwrites the oldest.
        canvas.write_frame(&mut storage, &[0.8, 0.8]);
        assert_eq!(canvas.column(&storage, 0), &[0.4, 0.4]);
        assert_eq!(canvas.current(&storage), &[0.8, 0.8]);
    }

    #[test]
    fn paint_modes_are_bounded() {
        let mut canvas = SpectralCanvas::new(2, 2);
        let mut storage = vec![0.0_f32; canvas.len()];
        canvas.write_frame(&mut storage, &[0.5, 0.5]);
        canvas.write_frame(&mut storage, &[0.5, 0.5]);
        canvas.paint(&mut storage, 0, 1, 0.8, PaintMode::Set);
        assert_eq!(canvas.current(&storage)[0], 0.8);
        canvas.paint(&mut storage, 0, 1, 0.8, PaintMode::Add);
        assert_eq!(canvas.current(&storage)[0], 1.0); // clamped
        canvas.paint(&mut storage, 0, 1, 0.5, PaintMode::Multiply);
        assert_eq!(canvas.current(&storage)[0], 0.5);
    }

    #[test]
    fn apply_to_writes_current_column() {
        let mut canvas = SpectralCanvas::new(3, 2);
        let mut storage = vec![0.0_f32; canvas.len()];
        canvas.write_frame(&mut storage, &[0.2, 0.4, 0.6]);
        canvas.write_frame(&mut storage, &[0.9, 0.8, 0.7]);
        let mut held = [0.0_f32; 3];
        canvas.apply_to(&storage, &mut held);
        assert_eq!(held, [0.9, 0.8, 0.7]);
    }

    #[test]
    fn out_of_range_paint_is_a_no_op() {
        let canvas = SpectralCanvas::new(2, 2);
        let mut storage = vec![0.5_f32; canvas.len()];
        canvas.paint(&mut storage, 99, 0, 0.0, PaintMode::Set);
        canvas.paint(&mut storage, 0, 99, 0.0, PaintMode::Set);
        assert!(storage.iter().all(|&v| v == 0.5));
    }

    fn image<'a>(data: &'a [f32]) -> SpectralCanvasImage<'a> {
        SpectralCanvasImage::new(4, 8, 2, 20.0, 20_000.0, data).expect("valid image")
    }

    #[test]
    fn image_playback_advances_per_beat_and_wraps() {
        // 4 bands x 8 columns, 2 columns per beat => 4-beat loop.
        let data = vec![0.0_f32; 4 * 8];
        let image = image(&data);
        assert_eq!(image.playback_column(0.0), 0);
        assert_eq!(image.playback_column(0.25), 0);
        assert_eq!(image.playback_column(0.5), 1);
        assert_eq!(image.playback_column(1.0), 2);
        assert_eq!(image.playback_column(3.5), 7);
        assert_eq!(image.playback_column(4.0), 0);
        // Negative or non-finite beats clamp to the start.
        assert_eq!(image.playback_column(-1.0), 0);
        assert_eq!(image.playback_column(f32::NAN), 0);
    }

    #[test]
    fn image_band_index_is_log_spaced() {
        let data = vec![1.0_f32; 4 * 8];
        let image = image(&data);
        assert_eq!(image.band_index_for_hz(20.0), 0);
        assert_eq!(image.band_index_for_hz(20_000.0), 3);
        // Four bands over three decades put 200 Hz in band 1 and 2 kHz in band 2.
        assert_eq!(image.band_index_for_hz(200.0), 1);
        assert_eq!(image.band_index_for_hz(2_000.0), 2);
        assert_eq!(image.band_index_for_hz(10.0), 0);
        assert_eq!(image.band_index_for_hz(40_000.0), 3);
    }

    #[test]
    fn image_band_index_spans_a_sub_octave_range() {
        let data = [0.0; 48];
        let image = SpectralCanvasImage::new(48, 1, 4, 100.0, 150.0, &data).unwrap();
        assert_eq!(image.band_index_for_hz(100.0), 0);
        assert_eq!(image.band_index_for_hz(150.0), 47);
        assert_eq!(image.band_index_for_hz(151.0), 47);
    }

    #[test]
    fn image_band_index_preserves_the_full_range_mapping() {
        let data = [0.0; 48];
        let image = SpectralCanvasImage::new(48, 1, 4, 20.0, 20_000.0, &data).unwrap();
        let legacy_span = log2_f32(20_000.0 / 20.0).max(1.0);
        for bin in 0..=1024 {
            let hz = bin as f32 * 48_000.0 / 2048.0;
            let legacy_pos = log2_f32(hz.max(20.0) / 20.0) / legacy_span;
            let legacy_band = (floor_f32(legacy_pos * 48.0) as usize).min(47);
            assert_eq!(image.band_index_for_hz(hz), legacy_band, "{hz} Hz");
        }
    }

    #[test]
    fn image_cell_is_column_major_and_bounded() {
        let mut data = vec![0.0_f32; 4 * 8];
        data[4 + 2] = 0.7; // column 1, band 2
        data[3 * 4] = 2.0; // column 3, band 0 (clamped)
        let image = image(&data);
        assert_eq!(image.cell(2, 1), 0.7);
        assert_eq!(image.cell(0, 3), 1.0); // 2.0 clamps to 1.0
        assert_eq!(image.cell(2, 1), image.column(1)[2]);
        assert_eq!(image.cell(99, 0), 1.0);
        assert!(image.column(99).is_empty());
    }

    #[test]
    fn canvas_scale_round_trips_full_scale_sine() {
        let n = 2048;
        let full = canvas_mag_full(n);
        assert_eq!(full, 512.0);
        assert_eq!(from_canvas_scale(to_canvas_scale(full, n), n), full);
        assert_eq!(to_canvas_scale(full / 2.0, n), 0.5);
        assert_eq!(to_canvas_scale(-1.0, n), 0.0);
        assert_eq!(from_canvas_scale(0.25, n), 128.0);
    }
}
