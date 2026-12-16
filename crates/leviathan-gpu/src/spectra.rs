//! `audio_spectra`: the `@group(1) @binding(2)` texture holding the latest spectrum, a
//! triggered waveform and a spectrogram history, as `Rgba16Float`, `SPECTRA_WIDTH` texels
//! wide and `SPECTRA_HEIGHT` rows tall.
//!
//! - Row 0, the spectrum: left, right and mid levels and mid's slowly falling peak, in R, G,
//!   B and A. Each runs 0..1 for -100..0 dBFS. Band `b` covers 20 Hz x 1000^(b/512) up to
//!   20 Hz x 1000^((b+1)/512), so texel x = 0..1 spans 20 Hz to 20 kHz logarithmically.
//! - Row 1, the trace: 512 points of the latest 1024 samples, left, right and mid in R, G and
//!   B with 1.0 at full scale. It starts at a rising zero crossing of mid when one exists, so
//!   a steady tone holds still. A holds `head`, a whole number from 0 to 255.
//! - Rows 2 to 257, the history: a ring of row 0 from the last 256 visual frames. The frame
//!   `k` frames ago is in row `2 + (head + 256 - k) % 256`, so this frame is in `2 + head`.
//!
//! Only the rows that change are uploaded each frame: rows 0 and 1 and the newest history row.
//! The existing `256x2` `audio_tex` at binding 0 is unchanged.
use crate::AudioScopeSnapshot;

pub const SPECTRUM_BANDS: usize = 512;
pub const SPECTRA_WIDTH: u32 = SPECTRUM_BANDS as u32;
pub const SPECTRA_HISTORY: u32 = 256;
pub const SPECTRA_HEIGHT: u32 = 2 + SPECTRA_HISTORY;
pub const SPECTRUM_LOW_HZ: f32 = 20.0;
pub const SPECTRUM_HIGH_HZ: f32 = 20_000.0;
/// The level that maps to 0. Full scale maps to 1.
pub const SPECTRUM_FLOOR_DB: f32 = -100.0;
/// Trace samples are stored at this many steps per unit.
pub const TRACE_SCALE: f32 = 16_384.0;

const ROW: usize = SPECTRUM_BANDS * 4;

/// The nearest IEEE half-precision value, saturating at +-65504. Non-finite input is 0.
pub fn f16_bits(value: f32) -> u16 {
    let v = if value.is_finite() { value.clamp(-65_504.0, 65_504.0) } else { 0.0 };
    let bits = v.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exponent = ((bits >> 23) & 0xff) as i32 - 127 + 15;
    let mantissa = bits & 0x7f_ffff;
    if exponent <= 0 {
        if exponent < -10 {
            return sign;
        }
        let m = (mantissa | 0x80_0000) >> (1 - exponent) as u32;
        return sign | ((m + 0x1000) >> 13) as u16;
    }
    // A rounding carry moves into the exponent, which the clamp keeps below infinity.
    sign | (((exponent as u32) << 10) + ((mantissa + 0x1000) >> 13)) as u16
}

/// The texture's contents on the CPU, kept between frames for the history rows.
pub struct SpectraImage {
    texels: Vec<u16>,
    /// The history row, 0..SPECTRA_HISTORY, holding this frame.
    head: usize,
    /// Upload every row next time, after a clear.
    whole: bool,
}

impl Default for SpectraImage {
    fn default() -> Self {
        let mut image = Self { texels: vec![0; ROW * SPECTRA_HEIGHT as usize], head: 0, whole: true };
        image.clear();
        image
    }
}

impl SpectraImage {
    /// Write this frame's spectrum and trace, and its spectrum into the next history row.
    pub fn push(&mut self, scope: &AudioScopeSnapshot) {
        self.head = (self.head + 1) % SPECTRA_HISTORY as usize;
        let head = f16_bits(self.head as f32);
        for (b, levels) in scope.spectrum.iter().enumerate() {
            for c in 0..4 {
                self.texels[b * 4 + c] = f16_bits(f32::from(levels[c]) / 65_535.0);
            }
            let [l, r] = scope.trace[b].map(|v| f32::from(v) / TRACE_SCALE);
            let t = ROW + b * 4;
            self.texels[t..t + 4].copy_from_slice(&[f16_bits(l), f16_bits(r), f16_bits(0.5 * (l + r)), head]);
        }
        self.texels.copy_within(0..ROW, (2 + self.head) * ROW);
    }

    /// Silence: no level, a flat trace and an empty history.
    pub fn clear(&mut self) {
        self.texels.fill(0);
        // The first push writes history row 0.
        self.head = SPECTRA_HISTORY as usize - 1;
        let head = f16_bits(self.head as f32);
        for b in 0..SPECTRUM_BANDS {
            self.texels[ROW + b * 4 + 3] = head;
        }
        self.whole = true;
    }

    /// Hand `write(first_row, rows, bytes)` what changed since the last call: every row after
    /// a clear, otherwise rows 0 and 1 and the newest history row.
    pub fn upload(&mut self, mut write: impl FnMut(u32, u32, &[u8])) {
        let bytes: &[u8] = bytemuck::cast_slice(&self.texels);
        let row = ROW * 2;
        if std::mem::take(&mut self.whole) {
            write(0, SPECTRA_HEIGHT, bytes);
        } else {
            write(0, 2, &bytes[..2 * row]);
            let newest = 2 + self.head;
            write(newest as u32, 1, &bytes[newest * row..(newest + 1) * row]);
        }
    }

    #[cfg(test)]
    fn texel(&self, x: usize, y: usize) -> [u16; 4] {
        let i = (y * SPECTRUM_BANDS + x) * 4;
        self.texels[i..i + 4].try_into().unwrap()
    }
}

/// The centre frequency of band `b`.
pub fn band_centre_hz(b: usize) -> f32 {
    SPECTRUM_LOW_HZ * (SPECTRUM_HIGH_HZ / SPECTRUM_LOW_HZ).powf((b as f32 + 0.5) / SPECTRUM_BANDS as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_floats_round_to_nearest_and_saturate() {
        for (value, bits) in [
            (0.0, 0x0000),
            (-0.0, 0x8000),
            (1.0, 0x3c00),
            (0.5, 0x3800),
            (-2.0, 0xc000),
            (0.333_333_34, 0x3555),
            (65_504.0, 0x7bff),
            (1.0e9, 0x7bff),
            (-1.0e9, 0xfbff),
            (f32::NAN, 0x0000),
            (f32::INFINITY, 0x0000),
            (6.0e-8, 0x0001),
            (1.0e-9, 0x0000),
            (6.103_515_6e-5, 0x0400),
        ] {
            assert_eq!(f16_bits(value), bits, "{value}");
        }
        // Every value in 0..1 at 1/65535 steps decodes within half a half-float step.
        for n in (0..=65_535u32).step_by(97) {
            let v = n as f32 / 65_535.0;
            let h = f16_bits(v);
            let e = i32::from((h >> 10) & 0x1f);
            let m = f32::from(h & 0x3ff);
            let back = if e == 0 { m * 2f32.powi(-24) } else { (1.0 + m / 1024.0) * 2f32.powi(e - 15) };
            assert!((back - v).abs() <= v.max(6.1e-5) / 2048.0 + 1e-9, "{v} -> {back}");
        }
    }

    fn uploads(image: &mut SpectraImage) -> Vec<(u32, u32, usize)> {
        let mut seen = Vec::new();
        image.upload(|first, rows, bytes| seen.push((first, rows, bytes.len())));
        seen
    }

    #[test]
    fn rows_hold_spectrum_trace_and_a_ring_of_history() {
        let row = SPECTRA_WIDTH as usize * 8;
        let mut image = SpectraImage::default();
        assert_eq!(uploads(&mut image), [(0, SPECTRA_HEIGHT, SPECTRA_HEIGHT as usize * row)]);
        assert_eq!(image.texel(7, 1), [0, 0, 0, f16_bits(255.0)]);
        let mut scope = AudioScopeSnapshot::default();
        scope.trace[5] = [TRACE_SCALE as i16, -(TRACE_SCALE as i16) / 2];
        // Frame n puts n in band 10's peak. Run past the end of the ring.
        for frame in 1..=300u16 {
            scope.spectrum[10] = [65_535, 0, 32_768, frame * 100];
            image.push(&scope);
            let head = image.head as u32;
            assert_eq!(uploads(&mut image), [(0, 2, 2 * row), (2 + head, 1, row)]);
        }
        let head = image.head;
        assert_eq!(head, 299 % 256);
        assert_eq!(image.texel(10, 0)[..3], [0x3c00, 0, 0x3800]);
        assert_eq!(image.texel(5, 1), [0x3c00, 0xb800, f16_bits(0.25), f16_bits(head as f32)]);
        // The frame k frames ago is in row 2 + (head + 256 - k) % 256.
        for k in [0, 1, 2, 43, 44, 255] {
            let row = 2 + (head + 256 - k) % 256;
            assert_eq!(image.texel(10, row)[3], f16_bits((300 - k) as f32 * 100.0 / 65_535.0), "{k} frames ago");
        }
        image.clear();
        assert_eq!(image.texel(10, 2 + head), [0; 4]);
        assert_eq!(image.texel(5, 1), [0, 0, 0, f16_bits(255.0)]);
        assert_eq!(uploads(&mut image)[0].1, SPECTRA_HEIGHT);
        image.push(&scope);
        assert_eq!(image.head, 0);
    }

    #[test]
    fn bands_span_twenty_hertz_to_twenty_kilohertz() {
        assert!((band_centre_hz(0) - 20.1).abs() < 0.1);
        assert!((band_centre_hz(SPECTRUM_BANDS - 1) - 19_870.0).abs() < 20.0);
        assert!((band_centre_hz(SPECTRUM_BANDS / 2) - 637.0).abs() < 2.0);
    }
}
