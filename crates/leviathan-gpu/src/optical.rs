// SPDX-License-Identifier: BSD-3-Clause
// Original clean-room RGBA8 visual-to-audio optical slit & contour X/Y extractor.
//
// Pure first-principles Rust implementation:
//   - Variable-density optical slit: bilinear Rec.709 vertical luminance scan
//     along stereo left/right columns with DC removal and raised-cosine loop taper.
//   - Iso-luminance contour X/Y beam: 64x36 grid-edge threshold crossing detector
//     with greedy nearest-neighbor path ordering and uniform 128-point resampling.
//
// Zero code copied or translated from any AGPL/GPL codebase; see CLEANROOM.md.

/// Number of stereo waveform/beam samples emitted per visual frame (`128`).
pub const OPTICAL_SCAN_SAMPLES: usize = 128;

/// Maximum downsampled preview points returned for viewport overlay drawing.
pub const OPTICAL_OVERLAY_POINTS: usize = 48;

const GRID_W: usize = 64;
const GRID_H: usize = 36;
const MAX_RAW_CONTOUR_POINTS: usize = 256;

/// Mode selector matching `leviathan_dsp::optical_reader::OpticalMode`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OpticalScanMode {
    #[default]
    Slit,
    ContourXY,
    Hybrid,
}

/// Parameters controlling RGBA8 -> stereo optical waveform extraction.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OpticalScanConfig {
    pub mode: OpticalScanMode,
    pub slit_x: f32,
    pub slit_spread: f32,
    pub threshold: f32,
}

impl Default for OpticalScanConfig {
    fn default() -> Self {
        Self {
            mode: OpticalScanMode::Slit,
            slit_x: 0.5,
            slit_spread: 0.08,
            threshold: 0.42,
        }
    }
}

/// Extracted stereo optical waveform plus normalized `[0, 1]` UV contour preview points.
#[derive(Clone, Copy, Debug)]
pub struct OpticalScanResult {
    pub left: [f32; OPTICAL_SCAN_SAMPLES],
    pub right: [f32; OPTICAL_SCAN_SAMPLES],
    pub energy: f32,
    pub contour_points: u16,
    pub overlay_xy: [[f32; 2]; OPTICAL_OVERLAY_POINTS],
    pub overlay_len: u8,
}

impl Default for OpticalScanResult {
    fn default() -> Self {
        Self {
            left: [0.0; OPTICAL_SCAN_SAMPLES],
            right: [0.0; OPTICAL_SCAN_SAMPLES],
            energy: 0.0,
            contour_points: 0,
            overlay_xy: [[0.5, 0.5]; OPTICAL_OVERLAY_POINTS],
            overlay_len: 0,
        }
    }
}

#[inline]
fn rgba_luma(rgba: &[u8], width: usize, x: usize, y: usize) -> f32 {
    let idx = (y * width + x) * 4;
    let r = rgba[idx] as f32 / 255.0;
    let g = rgba[idx + 1] as f32 / 255.0;
    let b = rgba[idx + 2] as f32 / 255.0;
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

#[inline]
fn sample_luma_bilinear(rgba: &[u8], width: usize, height: usize, u: f32, v: f32) -> f32 {
    let fx = u.clamp(0.0, 1.0) * (width - 1) as f32;
    let fy = v.clamp(0.0, 1.0) * (height - 1) as f32;
    let x0 = (fx.floor() as usize).min(width - 1);
    let y0 = (fy.floor() as usize).min(height - 1);
    let x1 = (x0 + 1).min(width - 1);
    let y1 = (y0 + 1).min(height - 1);
    let tx = fx - x0 as f32;
    let ty = fy - y0 as f32;

    let l00 = rgba_luma(rgba, width, x0, y0);
    let l10 = rgba_luma(rgba, width, x1, y0);
    let l01 = rgba_luma(rgba, width, x0, y1);
    let l11 = rgba_luma(rgba, width, x1, y1);

    let top = l00 + (l10 - l00) * tx;
    let bot = l01 + (l11 - l01) * tx;
    top + (bot - top) * ty
}

#[inline]
fn boundary_taper(index: usize, len: usize) -> f32 {
    const EDGE: usize = 6;
    if index < EDGE {
        let t = index as f32 / EDGE as f32;
        0.5 - 0.5 * (core::f32::consts::PI * t).cos()
    } else if index + EDGE >= len {
        let t = (len - 1 - index) as f32 / EDGE as f32;
        0.5 - 0.5 * (core::f32::consts::PI * t).cos()
    } else {
        1.0
    }
}

fn normalize_slit_channel(buf: &mut [f32; OPTICAL_SCAN_SAMPLES]) -> f32 {
    let mean = buf.iter().copied().sum::<f32>() / OPTICAL_SCAN_SAMPLES as f32;
    let mut peak = 0.0_f32;
    let mut sum_sq = 0.0_f32;
    for (i, sample) in buf.iter_mut().enumerate() {
        let centered = (*sample - mean) * boundary_taper(i, OPTICAL_SCAN_SAMPLES);
        *sample = centered;
        peak = peak.max(centered.abs());
        sum_sq += centered * centered;
    }
    let rms = (sum_sq / OPTICAL_SCAN_SAMPLES as f32).sqrt();
    // Preserve dark-frame silence instead of boosting quantisation floor.
    if peak < 0.012 {
        buf.fill(0.0);
        return 0.0;
    }
    let scale = (0.85 / peak.max(0.18)).min(3.5);
    for sample in buf.iter_mut() {
        *sample = (*sample * scale).clamp(-1.0, 1.0);
    }
    (rms * 3.2).clamp(0.0, 1.0)
}

/// Scans two vertical optical slits (`slit_x - spread`, `slit_x + spread`) into stereo audio.
pub fn scan_vertical_slit(
    rgba: &[u8],
    width: usize,
    height: usize,
    slit_x: f32,
    slit_spread: f32,
) -> OpticalScanResult {
    let mut out = OpticalScanResult::default();
    if width < 2 || height < 2 || rgba.len() < width * height * 4 {
        return out;
    }
    let cx = if slit_x.is_finite() {
        slit_x.clamp(0.0, 1.0)
    } else {
        0.5
    };
    let spread = if slit_spread.is_finite() {
        slit_spread.clamp(0.0, 0.45)
    } else {
        0.08
    };
    let u_l = (cx - spread).clamp(0.0, 1.0);
    let u_r = (cx + spread).clamp(0.0, 1.0);

    for i in 0..OPTICAL_SCAN_SAMPLES {
        let v = i as f32 / (OPTICAL_SCAN_SAMPLES - 1) as f32;
        out.left[i] = sample_luma_bilinear(rgba, width, height, u_l, v);
        out.right[i] = sample_luma_bilinear(rgba, width, height, u_r, v);
    }
    let e_l = normalize_slit_channel(&mut out.left);
    let e_r = normalize_slit_channel(&mut out.right);
    out.energy = 0.5 * (e_l + e_r);
    out
}

/// Traces iso-luminance threshold crossings on a `64x36` grid and orders them into a stereo X/Y beam.
pub fn scan_contour_xy(
    rgba: &[u8],
    width: usize,
    height: usize,
    threshold: f32,
) -> OpticalScanResult {
    let mut out = OpticalScanResult::default();
    if width < 2 || height < 2 || rgba.len() < width * height * 4 {
        return out;
    }
    let th = if threshold.is_finite() {
        threshold.clamp(0.05, 0.95)
    } else {
        0.42
    };

    // Sample strided 64x36 luminance grid on the stack (no heap allocations).
    let mut grid = [[0.0_f32; GRID_W]; GRID_H];
    for gy in 0..GRID_H {
        let y = (gy * (height - 1)) / (GRID_H - 1);
        for gx in 0..GRID_W {
            let x = (gx * (width - 1)) / (GRID_W - 1);
            grid[gy][gx] = rgba_luma(rgba, width, x, y);
        }
    }

    // Collect linearly interpolated horizontal and vertical iso-threshold edge crossings.
    let mut raw = [[0.0_f32; 2]; MAX_RAW_CONTOUR_POINTS];
    let mut raw_len = 0usize;
    let inv_w = 1.0 / (GRID_W - 1) as f32;
    let inv_h = 1.0 / (GRID_H - 1) as f32;

    'scan: for gy in 0..GRID_H {
        for gx in 0..GRID_W {
            let a = grid[gy][gx] - th;
            if gx + 1 < GRID_W {
                let b = grid[gy][gx + 1] - th;
                if (a < 0.0) != (b < 0.0) {
                    let denom = a - b;
                    let frac = if denom.abs() > 1e-6 {
                        (a / denom).clamp(0.0, 1.0)
                    } else {
                        0.5
                    };
                    let u = (gx as f32 + frac) * inv_w;
                    let v = gy as f32 * inv_h;
                    raw[raw_len] = [u, v];
                    raw_len += 1;
                    if raw_len >= MAX_RAW_CONTOUR_POINTS {
                        break 'scan;
                    }
                }
            }
            if gy + 1 < GRID_H {
                let c = grid[gy + 1][gx] - th;
                if (a < 0.0) != (c < 0.0) {
                    let denom = a - c;
                    let frac = if denom.abs() > 1e-6 {
                        (a / denom).clamp(0.0, 1.0)
                    } else {
                        0.5
                    };
                    let u = gx as f32 * inv_w;
                    let v = (gy as f32 + frac) * inv_h;
                    raw[raw_len] = [u, v];
                    raw_len += 1;
                    if raw_len >= MAX_RAW_CONTOUR_POINTS {
                        break 'scan;
                    }
                }
            }
        }
    }

    out.contour_points = raw_len as u16;
    if raw_len < 3 {
        return out;
    }

    // Deterministic greedy nearest-neighbor ordering walks smoothly around iso-contours.
    let mut used = [false; MAX_RAW_CONTOUR_POINTS];
    let mut ordered = [[0.0_f32; 2]; MAX_RAW_CONTOUR_POINTS];
    let mut cur = 0usize;
    used[0] = true;
    ordered[0] = raw[0];
    for step in 1..raw_len {
        let [px, py] = ordered[step - 1];
        let mut best_idx = cur;
        let mut best_d2 = f32::MAX;
        for cand in 0..raw_len {
            if used[cand] {
                continue;
            }
            let dx = raw[cand][0] - px;
            let dy = raw[cand][1] - py;
            let d2 = dx * dx + dy * dy;
            if d2 < best_d2 {
                best_d2 = d2;
                best_idx = cand;
            }
        }
        used[best_idx] = true;
        ordered[step] = raw[best_idx];
        cur = best_idx;
    }

    // Uniformly resample the ordered contour loop to 128 X/Y stereo beam samples in [-1, +1].
    let mut tmp_l = [0.0_f32; OPTICAL_SCAN_SAMPLES];
    let mut tmp_r = [0.0_f32; OPTICAL_SCAN_SAMPLES];
    for i in 0..OPTICAL_SCAN_SAMPLES {
        let pos = (i as f32 / OPTICAL_SCAN_SAMPLES as f32) * raw_len as f32;
        let i0 = (pos.floor() as usize) % raw_len;
        let i1 = (i0 + 1) % raw_len;
        let frac = pos - pos.floor();
        let u = ordered[i0][0] + (ordered[i1][0] - ordered[i0][0]) * frac;
        let v = ordered[i0][1] + (ordered[i1][1] - ordered[i0][1]) * frac;
        // Map top-left UV [0, 1] -> oscilloscope X/Y [-1, +1] (Y inverted so up = +1).
        tmp_l[i] = (u * 2.0 - 1.0).clamp(-1.0, 1.0);
        tmp_r[i] = (1.0 - v * 2.0).clamp(-1.0, 1.0);
    }

    // Gentle 3-tap cyclic spatial smoothing tames jumps across disconnected contour islands.
    let presence = ((raw_len as f32) / 36.0).clamp(0.15, 1.0);
    for i in 0..OPTICAL_SCAN_SAMPLES {
        let prev = (i + OPTICAL_SCAN_SAMPLES - 1) & (OPTICAL_SCAN_SAMPLES - 1);
        let next = (i + 1) & (OPTICAL_SCAN_SAMPLES - 1);
        out.left[i] = (0.25 * tmp_l[prev] + 0.5 * tmp_l[i] + 0.25 * tmp_l[next]) * presence;
        out.right[i] = (0.25 * tmp_r[prev] + 0.5 * tmp_r[i] + 0.25 * tmp_r[next]) * presence;
    }
    out.energy = presence;

    // Pack up to OPTICAL_OVERLAY_POINTS normalized UV coordinates for live viewport drawing.
    let ov_count = raw_len.min(OPTICAL_OVERLAY_POINTS);
    for i in 0..ov_count {
        let src = (i * raw_len) / ov_count;
        out.overlay_xy[i] = ordered[src];
    }
    out.overlay_len = ov_count as u8;
    out
}

/// Extracts stereo optical waveform/beam audio according to `config`.
pub fn extract_optical_scan(
    rgba: &[u8],
    width: usize,
    height: usize,
    config: OpticalScanConfig,
) -> OpticalScanResult {
    match config.mode {
        OpticalScanMode::Slit => {
            scan_vertical_slit(rgba, width, height, config.slit_x, config.slit_spread)
        }
        OpticalScanMode::ContourXY => scan_contour_xy(rgba, width, height, config.threshold),
        OpticalScanMode::Hybrid => {
            let slit = scan_vertical_slit(rgba, width, height, config.slit_x, config.slit_spread);
            let contour = scan_contour_xy(rgba, width, height, config.threshold);
            let mut out = contour;
            for i in 0..OPTICAL_SCAN_SAMPLES {
                out.left[i] = (slit.left[i] * 0.55 + contour.left[i] * 0.45).clamp(-1.0, 1.0);
                out.right[i] = (slit.right[i] * 0.55 + contour.right[i] * 0.45).clamp(-1.0, 1.0);
            }
            out.energy = (slit.energy * 0.55 + contour.energy * 0.45).clamp(0.0, 1.0);
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_ring_rgba(w: usize, h: usize) -> Vec<u8> {
        let mut buf = vec![0u8; w * h * 4];
        for y in 0..h {
            let ny = (y as f32 / (h - 1) as f32) * 2.0 - 1.0;
            for x in 0..w {
                let nx = (x as f32 / (w - 1) as f32) * 2.0 - 1.0;
                let r = (nx * nx + ny * ny).sqrt();
                let ring = (1.0 - ((r - 0.52).abs() / 0.14)).clamp(0.0, 1.0);
                let val = (ring * 240.0).round() as u8;
                let i = (y * w + x) * 4;
                buf[i] = val;
                buf[i + 1] = val;
                buf[i + 2] = val;
                buf[i + 3] = 255;
            }
        }
        buf
    }

    #[test]
    fn dark_frame_stays_silent_for_both_slit_and_contour() {
        let dark = vec![0u8; 64 * 36 * 4];
        let slit = scan_vertical_slit(&dark, 64, 36, 0.5, 0.1);
        assert_eq!(slit.energy, 0.0);
        assert!(slit.left.iter().all(|&s| s == 0.0));
        let contour = scan_contour_xy(&dark, 64, 36, 0.4);
        assert_eq!(contour.contour_points, 0);
        assert_eq!(contour.energy, 0.0);
    }

    #[test]
    fn vertical_slit_reads_stereo_luminance_gradient_with_zero_dc() {
        let (w, h) = (128, 72);
        let mut rgba = vec![0u8; w * h * 4];
        for y in 0..h {
            let phase = (y as f32 / h as f32) * core::f32::consts::TAU * 3.0;
            for x in 0..w {
                // Phase-shifted horizontal stripes so left and right slits differ cleanly.
                let shift = (x as f32 / w as f32) * core::f32::consts::PI;
                let v = ((0.5 + 0.45 * (phase + shift).sin()) * 255.0).round() as u8;
                let i = (y * w + x) * 4;
                rgba[i] = v;
                rgba[i + 1] = v;
                rgba[i + 2] = v;
                rgba[i + 3] = 255;
            }
        }
        let scan = scan_vertical_slit(&rgba, w, h, 0.5, 0.2);
        assert!(scan.energy > 0.35, "energy={}", scan.energy);
        let diff: f32 = scan
            .left
            .iter()
            .zip(scan.right.iter())
            .map(|(a, b)| (a - b).abs())
            .sum::<f32>()
            / OPTICAL_SCAN_SAMPLES as f32;
        assert!(diff > 0.15, "left/right slits should capture stereo phase diff={diff}");
    }

    #[test]
    fn contour_xy_traces_circular_ring_into_balanced_xy_beam() {
        let rgba = make_ring_rgba(160, 90);
        let scan = scan_contour_xy(&rgba, 160, 90, 0.45);
        assert!(scan.contour_points >= 40, "points={}", scan.contour_points);
        assert!(scan.overlay_len >= 24, "overlay_len={}", scan.overlay_len);
        assert!(scan.energy > 0.5, "energy={}", scan.energy);

        let max_x = scan.left.iter().fold(0.0_f32, |m, &v| m.max(v.abs()));
        let max_y = scan.right.iter().fold(0.0_f32, |m, &v| m.max(v.abs()));
        assert!(max_x > 0.35 && max_y > 0.35, "max_x={max_x}, max_y={max_y}");
    }

    #[test]
    fn hybrid_combines_slit_and_contour_within_unit_bounds() {
        let rgba = make_ring_rgba(160, 90);
        let scan = extract_optical_scan(
            &rgba,
            160,
            90,
            OpticalScanConfig {
                mode: OpticalScanMode::Hybrid,
                slit_x: 0.5,
                slit_spread: 0.12,
                threshold: 0.45,
            },
        );
        assert!(scan.energy > 0.3);
        assert!(scan.left.iter().all(|v| v.is_finite() && (-1.0..=1.0).contains(v)));
        assert!(scan.right.iter().all(|v| v.is_finite() && (-1.0..=1.0).contains(v)));
    }

    fn make_solid_rgba(w: usize, h: usize, value: u8) -> Vec<u8> {
        let mut buf = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 4;
                buf[i] = value;
                buf[i + 1] = value;
                buf[i + 2] = value;
                buf[i + 3] = 255;
            }
        }
        buf
    }

    #[test]
    fn default_config_selects_slit_mode() {
        let config = OpticalScanConfig::default();
        assert_eq!(config.mode, OpticalScanMode::Slit);
        assert_eq!(config.slit_x, 0.5);
        assert_eq!(config.slit_spread, 0.08);
        assert_eq!(config.threshold, 0.42);
    }

    #[test]
    fn default_result_is_silent() {
        let out = OpticalScanResult::default();
        assert!(out.left.iter().all(|&s| s == 0.0));
        assert!(out.right.iter().all(|&s| s == 0.0));
        assert_eq!(out.energy, 0.0);
        assert_eq!(out.contour_points, 0);
        assert_eq!(out.overlay_len, 0);
        assert!(out.overlay_xy.iter().all(|p| p[0] == 0.5 && p[1] == 0.5));
    }

    #[test]
    fn slit_rejects_too_small_or_undersized_input() {
        let rgba = make_solid_rgba(8, 8, 128);
        for (w, h, data) in [
            (1usize, 8usize, rgba.as_slice()),
            (8usize, 1usize, rgba.as_slice()),
            (8usize, 8usize, &rgba[..rgba.len() - 4]),
        ] {
            let out = scan_vertical_slit(data, w, h, 0.5, 0.1);
            assert_eq!(out.energy, 0.0);
            assert!(out.left.iter().all(|&s| s == 0.0));
            assert_eq!(out.overlay_len, 0);
        }
    }

    #[test]
    fn contour_rejects_too_small_or_undersized_input() {
        let rgba = make_solid_rgba(8, 8, 128);
        for (w, h, data) in [
            (1usize, 8usize, rgba.as_slice()),
            (8usize, 1usize, rgba.as_slice()),
            (8usize, 8usize, &rgba[..rgba.len() - 4]),
        ] {
            let out = scan_contour_xy(data, w, h, 0.42);
            assert_eq!(out.contour_points, 0);
            assert_eq!(out.overlay_len, 0);
            assert_eq!(out.energy, 0.0);
        }
    }

    #[test]
    fn slit_solid_frame_stays_silent() {
        // No luminance variation -> DC removal wipes the signal, peak < floor.
        let rgba = make_solid_rgba(32, 24, 200);
        let out = scan_vertical_slit(&rgba, 32, 24, 0.5, 0.1);
        assert_eq!(out.energy, 0.0);
        assert!(out.left.iter().all(|&s| s == 0.0));
        assert!(out.right.iter().all(|&s| s == 0.0));
    }

    #[test]
    fn slit_clamps_out_of_range_x_and_spread() {
        let rgba = make_ring_rgba(128, 72);
        assert_eq!(
            scan_vertical_slit(&rgba, 128, 72, -1.0, 0.1).energy,
            scan_vertical_slit(&rgba, 128, 72, 0.0, 0.1).energy
        );
        assert_eq!(
            scan_vertical_slit(&rgba, 128, 72, 2.0, 0.1).energy,
            scan_vertical_slit(&rgba, 128, 72, 1.0, 0.1).energy
        );
        assert_eq!(
            scan_vertical_slit(&rgba, 128, 72, 0.5, 2.0).energy,
            scan_vertical_slit(&rgba, 128, 72, 0.5, 0.45).energy
        );
        assert_eq!(
            scan_vertical_slit(&rgba, 128, 72, 0.5, -1.0).energy,
            scan_vertical_slit(&rgba, 128, 72, 0.5, 0.0).energy
        );
    }

    #[test]
    fn slit_non_finite_inputs_fall_back_to_defaults() {
        let rgba = make_ring_rgba(128, 72);
        let out = scan_vertical_slit(&rgba, 128, 72, f32::NAN, f32::NAN);
        let expected = scan_vertical_slit(&rgba, 128, 72, 0.5, 0.08);
        assert_eq!(out.energy, expected.energy);
        assert_eq!(out.left, expected.left);
        assert_eq!(out.right, expected.right);
    }

    #[test]
    fn slit_zero_spread_makes_left_right_identical() {
        let rgba = make_ring_rgba(128, 72);
        let out = scan_vertical_slit(&rgba, 128, 72, 0.5, 0.0);
        assert_eq!(out.left, out.right);
    }

    #[test]
    fn slit_outputs_are_finite_and_bounded() {
        let rgba = make_ring_rgba(128, 72);
        for x in [0.0_f32, 0.25, 0.5, 0.75, 1.0] {
            let out = scan_vertical_slit(&rgba, 128, 72, x, 0.2);
            assert!(out.left.iter().all(|v| v.is_finite() && (-1.0..=1.0).contains(v)));
            assert!(out.right.iter().all(|v| v.is_finite() && (-1.0..=1.0).contains(v)));
            assert!(out.energy.is_finite() && (0.0..=1.0).contains(&out.energy));
        }
    }

    #[test]
    fn slit_is_deterministic() {
        let rgba = make_ring_rgba(128, 72);
        let a = scan_vertical_slit(&rgba, 128, 72, 0.37, 0.13);
        let b = scan_vertical_slit(&rgba, 128, 72, 0.37, 0.13);
        assert_eq!(a.left, b.left);
        assert_eq!(a.right, b.right);
        assert_eq!(a.energy, b.energy);
    }

    #[test]
    fn contour_uniform_frame_has_no_crossings() {
        let rgba = make_solid_rgba(64, 36, 128);
        let out = scan_contour_xy(&rgba, 64, 36, 0.42);
        assert_eq!(out.contour_points, 0);
        assert_eq!(out.overlay_len, 0);
        assert_eq!(out.energy, 0.0);
        assert!(out.left.iter().all(|&s| s == 0.0));
        assert!(out.right.iter().all(|&s| s == 0.0));
    }

    #[test]
    fn contour_clamps_threshold_into_supported_range() {
        let rgba = make_ring_rgba(128, 72);
        assert_eq!(
            scan_contour_xy(&rgba, 128, 72, 0.0).contour_points,
            scan_contour_xy(&rgba, 128, 72, 0.05).contour_points
        );
        assert_eq!(
            scan_contour_xy(&rgba, 128, 72, 1.0).contour_points,
            scan_contour_xy(&rgba, 128, 72, 0.95).contour_points
        );
    }

    #[test]
    fn contour_non_finite_threshold_falls_back_to_default() {
        let rgba = make_ring_rgba(128, 72);
        let out = scan_contour_xy(&rgba, 128, 72, f32::NAN);
        let expected = scan_contour_xy(&rgba, 128, 72, 0.42);
        assert_eq!(out.contour_points, expected.contour_points);
        assert_eq!(out.energy, expected.energy);
        assert_eq!(out.left, expected.left);
        assert_eq!(out.right, expected.right);
    }

    #[test]
    fn contour_outputs_are_finite_bounded_and_overlay_in_unit_square() {
        let rgba = make_ring_rgba(160, 90);
        let out = scan_contour_xy(&rgba, 160, 90, 0.45);
        assert!(out.left.iter().all(|v| v.is_finite() && (-1.0..=1.0).contains(v)));
        assert!(out.right.iter().all(|v| v.is_finite() && (-1.0..=1.0).contains(v)));
        assert!(out.energy.is_finite() && (0.0..=1.0).contains(&out.energy));
        assert!((out.overlay_len as usize) <= OPTICAL_OVERLAY_POINTS);
        for i in 0..out.overlay_len as usize {
            let [u, v] = out.overlay_xy[i];
            assert!((0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v));
        }
        // Overlay length is min(points, cap) whenever points >= 3.
        if out.contour_points >= 3 {
            assert_eq!(
                out.overlay_len as usize,
                (out.contour_points as usize).min(OPTICAL_OVERLAY_POINTS)
            );
        }
    }

    #[test]
    fn contour_is_deterministic() {
        let rgba = make_ring_rgba(128, 72);
        let a = scan_contour_xy(&rgba, 128, 72, 0.4);
        let b = scan_contour_xy(&rgba, 128, 72, 0.4);
        assert_eq!(a.left, b.left);
        assert_eq!(a.right, b.right);
        assert_eq!(a.energy, b.energy);
        assert_eq!(a.contour_points, b.contour_points);
        assert_eq!(a.overlay_len, b.overlay_len);
    }

    #[test]
    fn extract_dispatches_slit_and_contour_modes() {
        let rgba = make_ring_rgba(128, 72);
        let slit = extract_optical_scan(
            &rgba,
            128,
            72,
            OpticalScanConfig {
                mode: OpticalScanMode::Slit,
                slit_x: 0.4,
                slit_spread: 0.11,
                threshold: 0.42,
            },
        );
        let expected_slit = scan_vertical_slit(&rgba, 128, 72, 0.4, 0.11);
        assert_eq!(slit.left, expected_slit.left);
        assert_eq!(slit.right, expected_slit.right);
        assert_eq!(slit.energy, expected_slit.energy);

        let contour = extract_optical_scan(
            &rgba,
            128,
            72,
            OpticalScanConfig {
                mode: OpticalScanMode::ContourXY,
                slit_x: 0.0,
                slit_spread: 0.0,
                threshold: 0.5,
            },
        );
        let expected_contour = scan_contour_xy(&rgba, 128, 72, 0.5);
        assert_eq!(contour.left, expected_contour.left);
        assert_eq!(contour.right, expected_contour.right);
        assert_eq!(contour.energy, expected_contour.energy);
        assert_eq!(contour.contour_points, expected_contour.contour_points);
    }

    #[test]
    fn hybrid_is_finite_bounded_and_deterministic() {
        let rgba = make_ring_rgba(128, 72);
        let config = OpticalScanConfig {
            mode: OpticalScanMode::Hybrid,
            slit_x: 0.5,
            slit_spread: 0.12,
            threshold: 0.45,
        };
        let a = extract_optical_scan(&rgba, 128, 72, config);
        let b = extract_optical_scan(&rgba, 128, 72, config);
        assert_eq!(a.left, b.left);
        assert_eq!(a.right, b.right);
        assert_eq!(a.energy, b.energy);
        assert!(a.left.iter().all(|v| v.is_finite() && (-1.0..=1.0).contains(v)));
        assert!(a.right.iter().all(|v| v.is_finite() && (-1.0..=1.0).contains(v)));
        assert!(a.energy.is_finite() && (0.0..=1.0).contains(&a.energy));
        // Hybrid inherits contour overlay metadata.
        assert_eq!(a.contour_points, b.contour_points);
    }

    #[test]
    fn extract_with_degenerate_input_returns_silent_default() {
        let out = extract_optical_scan(&[], 0, 0, OpticalScanConfig::default());
        assert_eq!(out.energy, 0.0);
        assert_eq!(out.contour_points, 0);
        assert_eq!(out.overlay_len, 0);
        assert!(out.left.iter().all(|&s| s == 0.0));
    }
}
