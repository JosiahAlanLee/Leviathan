// SPDX-License-Identifier: BSD-3-Clause
//! Clean-room `#![no_std]` Fischinger / HydraPy / Chladni Dual A/V Oscillator
//! with a real 2D persistent optical feedback plate inside the audio loop.
//!
//! Two coupled audio/spatial oscillators (A and B) drive a 2D standing-wave
//! Chladni/Hydra optical plate (`16x16` zero-allocation ping-pong feedback grid
//! blended with sample-accurate analytic interference). Two stereo optical
//! pickup slits scan across the plate along a Lissajous orbit around
//! `(probe_x, probe_y)`, and their instantaneous luminance / nodal-line
//! readings feed directly back into Osc A/B phase modulation and plate warp.
//!
//! An external `Field Bus` (`ByteBus`, e.g. from the 60 Hz WGSL `GPU FIELD`
//! optical probe) and `Excite In` audio input perturb the plate directly,
//! closing the audio <-> visual Chladni feedback loop.

use crate::bessel_membrane::sin_cos_turns;
use crate::fast_tanh;

pub const PLATE_DIM: usize = 16;
pub const PLATE_CELLS: usize = PLATE_DIM * PLATE_DIM;
const PLATE_UPDATE_INTERVAL: u32 = 128;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OscShape {
    Sine,
    Triangle,
    Saw,
    #[default]
    Ornament,
}

impl OscShape {
    pub const ALL: [Self; 4] = [Self::Sine, Self::Triangle, Self::Saw, Self::Ornament];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Sine => "Sine",
            Self::Triangle => "Tri",
            Self::Saw => "Saw",
            Self::Ornament => "Ornament",
        }
    }

    pub const fn from_index(idx: usize) -> Self {
        Self::ALL[idx % Self::ALL.len()]
    }

    pub const fn index(self) -> u8 {
        match self {
            Self::Sine => 0,
            Self::Triangle => 1,
            Self::Saw => 2,
            Self::Ornament => 3,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlateMode {
    #[default]
    ChladniSquare,
    ChladniRing,
    HydraGrating,
    FischingerSlit,
}

impl PlateMode {
    pub const ALL: [Self; 4] = [
        Self::ChladniSquare,
        Self::ChladniRing,
        Self::HydraGrating,
        Self::FischingerSlit,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::ChladniSquare => "Chladni Square",
            Self::ChladniRing => "Polar Cymatics",
            Self::HydraGrating => "Hydra Grating",
            Self::FischingerSlit => "Fischinger Slit",
        }
    }

    pub const fn short_tag(self) -> &'static str {
        match self {
            Self::ChladniSquare => "CHLD",
            Self::ChladniRing => "RING",
            Self::HydraGrating => "HYDR",
            Self::FischingerSlit => "SLIT",
        }
    }

    pub const fn from_index(idx: usize) -> Self {
        Self::ALL[idx % Self::ALL.len()]
    }

    pub const fn index(self) -> u8 {
        match self {
            Self::ChladniSquare => 0,
            Self::ChladniRing => 1,
            Self::HydraGrating => 2,
            Self::FischingerSlit => 3,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DualAvOscPreset {
    #[default]
    ChladniSandLoop,
    FischingerOrnament,
    HydraKaleidWarp,
    PolarCymatics,
    SelfOscOpticalChaos,
}

impl DualAvOscPreset {
    pub const ALL: [Self; 5] = [
        Self::ChladniSandLoop,
        Self::FischingerOrnament,
        Self::HydraKaleidWarp,
        Self::PolarCymatics,
        Self::SelfOscOpticalChaos,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::ChladniSandLoop => "Chladni Sand Loop",
            Self::FischingerOrnament => "Fischinger Ornament",
            Self::HydraKaleidWarp => "Hydra Kaleid Warp",
            Self::PolarCymatics => "Polar Cymatics",
            Self::SelfOscOpticalChaos => "Optical Chaos",
        }
    }

    pub const fn params(self) -> DualAvOscParams {
        match self {
            Self::ChladniSandLoop => DualAvOscParams {
                base_hz: 110.0,
                ratio_b: 1.5,
                shape_a: OscShape::Ornament,
                shape_b: OscShape::Sine,
                plate_mode: PlateMode::ChladniSquare,
                spatial_m: 3.0,
                spatial_n: 5.0,
                cross_mod: 0.30,
                optic_fb: 0.58,
                plate_persist: 0.80,
                fb_warp: 0.22,
                kaleid: 4,
                probe_x: 0.28,
                probe_y: -0.18,
                scan_orbit: 0.42,
                plate_mix: 0.74,
            },
            Self::FischingerOrnament => DualAvOscParams {
                base_hz: 146.83,
                ratio_b: 2.0,
                shape_a: OscShape::Ornament,
                shape_b: OscShape::Triangle,
                plate_mode: PlateMode::FischingerSlit,
                spatial_m: 4.0,
                spatial_n: 7.0,
                cross_mod: 0.24,
                optic_fb: 0.44,
                plate_persist: 0.62,
                fb_warp: -0.14,
                kaleid: 2,
                probe_x: 0.12,
                probe_y: 0.24,
                scan_orbit: 0.56,
                plate_mix: 0.68,
            },
            Self::HydraKaleidWarp => DualAvOscParams {
                base_hz: 82.41,
                ratio_b: 1.618,
                shape_a: OscShape::Saw,
                shape_b: OscShape::Ornament,
                plate_mode: PlateMode::HydraGrating,
                spatial_m: 5.0,
                spatial_n: 8.0,
                cross_mod: 0.46,
                optic_fb: 0.66,
                plate_persist: 0.86,
                fb_warp: 0.48,
                kaleid: 6,
                probe_x: -0.22,
                probe_y: 0.30,
                scan_orbit: 0.52,
                plate_mix: 0.82,
            },
            Self::PolarCymatics => DualAvOscParams {
                base_hz: 98.0,
                ratio_b: 1.333,
                shape_a: OscShape::Sine,
                shape_b: OscShape::Triangle,
                plate_mode: PlateMode::ChladniRing,
                spatial_m: 4.0,
                spatial_n: 6.0,
                cross_mod: 0.28,
                optic_fb: 0.52,
                plate_persist: 0.84,
                fb_warp: 0.18,
                kaleid: 5,
                probe_x: 0.34,
                probe_y: 0.12,
                scan_orbit: 0.38,
                plate_mix: 0.78,
            },
            Self::SelfOscOpticalChaos => DualAvOscParams {
                base_hz: 65.41,
                ratio_b: 2.718,
                shape_a: OscShape::Ornament,
                shape_b: OscShape::Saw,
                plate_mode: PlateMode::ChladniSquare,
                spatial_m: 6.0,
                spatial_n: 9.0,
                cross_mod: 0.62,
                optic_fb: 0.92,
                plate_persist: 0.93,
                fb_warp: -0.65,
                kaleid: 7,
                probe_x: -0.15,
                probe_y: -0.32,
                scan_orbit: 0.68,
                plate_mix: 0.90,
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DualAvOscParams {
    pub base_hz: f32,
    pub ratio_b: f32,
    pub shape_a: OscShape,
    pub shape_b: OscShape,
    pub plate_mode: PlateMode,
    pub spatial_m: f32,
    pub spatial_n: f32,
    pub cross_mod: f32,
    pub optic_fb: f32,
    pub plate_persist: f32,
    pub fb_warp: f32,
    pub kaleid: u8,
    pub probe_x: f32,
    pub probe_y: f32,
    pub scan_orbit: f32,
    pub plate_mix: f32,
}

impl Default for DualAvOscParams {
    fn default() -> Self {
        DualAvOscPreset::ChladniSandLoop.params()
    }
}

impl DualAvOscParams {
    pub fn is_valid(&self) -> bool {
        let range = |x: f32, lo: f32, hi: f32| x.is_finite() && (lo..=hi).contains(&x);
        let unit = |x: f32| range(x, 0.0, 1.0);
        range(self.base_hz, 20.0, 2000.0)
            && range(self.ratio_b, 0.125, 8.0)
            && range(self.spatial_m, 1.0, 12.0)
            && range(self.spatial_n, 1.0, 12.0)
            && unit(self.cross_mod)
            && unit(self.optic_fb)
            && range(self.plate_persist, 0.0, 0.96)
            && range(self.fb_warp, -1.0, 1.0)
            && (1..=8).contains(&self.kaleid)
            && range(self.probe_x, -0.95, 0.95)
            && range(self.probe_y, -0.95, 0.95)
            && unit(self.scan_orbit)
            && unit(self.plate_mix)
    }

    pub fn sanitized(mut self) -> Self {
        let clamp_or = |v: f32, lo: f32, hi: f32, d: f32| {
            if v.is_finite() { v.clamp(lo, hi) } else { d }
        };
        let d = Self::default();
        self.base_hz = clamp_or(self.base_hz, 20.0, 2000.0, d.base_hz);
        self.ratio_b = clamp_or(self.ratio_b, 0.125, 8.0, d.ratio_b);
        self.spatial_m = clamp_or(self.spatial_m, 1.0, 12.0, d.spatial_m);
        self.spatial_n = clamp_or(self.spatial_n, 1.0, 12.0, d.spatial_n);
        self.cross_mod = clamp_or(self.cross_mod, 0.0, 1.0, d.cross_mod);
        self.optic_fb = clamp_or(self.optic_fb, 0.0, 1.0, d.optic_fb);
        self.plate_persist = clamp_or(self.plate_persist, 0.0, 0.96, d.plate_persist);
        self.fb_warp = clamp_or(self.fb_warp, -1.0, 1.0, d.fb_warp);
        self.kaleid = self.kaleid.clamp(1, 8);
        self.probe_x = clamp_or(self.probe_x, -0.95, 0.95, d.probe_x);
        self.probe_y = clamp_or(self.probe_y, -0.95, 0.95, d.probe_y);
        self.scan_orbit = clamp_or(self.scan_orbit, 0.0, 1.0, d.scan_orbit);
        self.plate_mix = clamp_or(self.plate_mix, 0.0, 1.0, d.plate_mix);
        self
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct DualAvOscInputs {
    pub voct_a: f32,
    pub voct_b: f32,
    pub voct_b_patched: bool,
    pub mode_cv: f32,
    pub optic_fb_cv: f32,
    pub excite_audio: f32,
    pub field_bus_word: u8,
    pub field_bus_patched: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct DualAvOscOutputs {
    pub chladni_l: f32,
    pub chladni_r: f32,
    pub osc_a: f32,
    pub osc_b: f32,
    pub nodal_cv: f32,
    pub optic_word: u8,
}

#[inline]
fn wrap_unit(mut t: f32) -> f32 {
    if !t.is_finite() {
        return 0.0;
    }
    t -= (t as i32) as f32;
    if t < 0.0 {
        t += 1.0;
    }
    t
}

/// Fast `#![no_std]` `2^x` approximation accurate across audio pitch CV ranges.
#[inline]
fn exp2_approx(x: f32) -> f32 {
    let clamped = x.clamp(-10.0, 10.0);
    let i = if clamped >= 0.0 {
        clamped as i32
    } else {
        (clamped as i32) - 1
    };
    let f = clamped - i as f32;
    // Minimax cubic for 2^f on [0, 1]
    let p = 1.0 + f * (0.6931472 + f * (0.2402265 + f * 0.0555041));
    let bits = (((i + 127).clamp(1, 254)) as u32) << 23;
    p * f32::from_bits(bits)
}

/// Fast `#![no_std]` square root (3 Newton-Raphson iterations from bit estimate).
#[inline]
fn fast_sqrt(x: f32) -> f32 {
    if !(x > 0.0) || !x.is_finite() {
        return 0.0;
    }
    let mut y = f32::from_bits((x.to_bits() >> 1) + 0x1fc0_0000);
    y = 0.5 * (y + x / y);
    y = 0.5 * (y + x / y);
    0.5 * (y + x / y)
}

/// Fast `#![no_std]` `atan2(y, x)` returning turns in `[0.0, 1.0)`.
#[inline]
fn atan2_turns(y: f32, x: f32) -> f32 {
    let ax = x.abs();
    let ay = y.abs();
    if ax < 1e-7 && ay < 1e-7 {
        return 0.0;
    }
    let (min_v, max_v) = if ax < ay { (ax, ay) } else { (ay, ax) };
    let z = min_v / max_v;
    let z2 = z * z;
    // atan(z) / (2*pi) on [0, 1]
    let mut t = z * (0.15915494 - z2 * (0.0528828 - z2 * 0.02186));
    if ay > ax {
        t = 0.25 - t;
    }
    if x < 0.0 {
        t = 0.5 - t;
    }
    if y < 0.0 {
        t = 1.0 - t;
    }
    wrap_unit(t)
}

/// Evaluates a single Fischinger/Hydra oscillator waveform from phase in turns `[0, 1)`.
#[inline]
pub fn eval_osc_shape(shape: OscShape, turns: f32) -> f32 {
    let t = wrap_unit(turns);
    match shape {
        OscShape::Sine => sin_cos_turns(t).0,
        OscShape::Triangle => {
            if t < 0.25 {
                4.0 * t
            } else if t < 0.75 {
                2.0 - 4.0 * t
            } else {
                4.0 * t - 4.0
            }
        }
        OscShape::Saw => 2.0 * t - 1.0,
        // Oskar Fischinger optical-slit ornamental shape: pinched scalloped wave
        // with crisp zero-crossing shoulders that evoke painted optical film tracks.
        OscShape::Ornament => {
            let (s1, c1) = sin_cos_turns(t);
            let (s3, _) = sin_cos_turns(wrap_unit(t * 3.0));
            let pinch = 1.0 - 0.45 * c1 * c1;
            fast_tanh((s1 * pinch + 0.34 * s3) * 1.35)
        }
    }
}

/// Evaluates the 2D Chladni / Hydra / Fischinger spatial field at `(x, y)` in `[-1, 1]^2`.
///
/// Returns `(standing_wave, nodal_sand_brightness)` where `standing_wave` is in `[-1, 1]`
/// and `nodal_sand_brightness` is in `[0, 1]` (peaking sharply on Chladni nodal lines!).
#[inline]
pub fn eval_plate_sample(
    params: &DualAvOscParams,
    phase_a_turns: f32,
    phase_b_turns: f32,
    m_eff: f32,
    n_eff: f32,
    x: f32,
    y: f32,
) -> (f32, f32) {
    let mut px = x;
    let mut py = y;

    // HydraPy kaleidoscope mirror fold when kaleid > 1
    if params.kaleid > 1 {
        let r = fast_sqrt(px * px + py * py);
        let theta_t = atan2_turns(py, px);
        let seg = 1.0 / f32::from(params.kaleid);
        let mut local = theta_t - ((theta_t / seg) as i32) as f32 * seg;
        if local > 0.5 * seg {
            local = seg - local;
        }
        let (st, ct) = sin_cos_turns(local * f32::from(params.kaleid) * 0.5);
        px = r * ct;
        py = r * st;
    }

    let wave = match params.plate_mode {
        PlateMode::ChladniSquare => {
            // Classic Chladni square plate eigenmode:
            // cos(m*pi*x + phiA)*cos(n*pi*y + phiB) - cos(n*pi*x + phiB)*cos(m*pi*y + phiA)
            let (_, cmx) = sin_cos_turns(wrap_unit(0.5 * m_eff * px + phase_a_turns));
            let (_, cny) = sin_cos_turns(wrap_unit(0.5 * n_eff * py + phase_b_turns));
            let (_, cnx) = sin_cos_turns(wrap_unit(0.5 * n_eff * px + phase_b_turns));
            let (_, cmy) = sin_cos_turns(wrap_unit(0.5 * m_eff * py + phase_a_turns));
            0.5 * (cmx * cny - cnx * cmy)
        }
        PlateMode::ChladniRing => {
            let r = fast_sqrt(px * px + py * py);
            let th = atan2_turns(py, px);
            let (_, cmr) = sin_cos_turns(wrap_unit(0.5 * m_eff * r + phase_a_turns));
            let (_, cnth) = sin_cos_turns(wrap_unit(n_eff * th + phase_b_turns));
            let (_, cnr) = sin_cos_turns(wrap_unit(0.5 * n_eff * r - phase_b_turns));
            let (_, cmth) = sin_cos_turns(wrap_unit(m_eff * th + phase_a_turns));
            0.5 * (cmr * cnth + cnr * cmth)
        }
        PlateMode::HydraGrating => {
            // Dual rotated HydraPy spatial gratings multiplied & folded
            let (sa, ca) = sin_cos_turns(wrap_unit(0.25 * params.fb_warp + phase_a_turns * 0.25));
            let rx = px * ca - py * sa;
            let ry = px * sa + py * ca;
            let g1 = sin_cos_turns(wrap_unit(0.5 * m_eff * rx + phase_a_turns)).0;
            let g2 = sin_cos_turns(wrap_unit(0.5 * n_eff * ry + phase_b_turns)).0;
            fast_tanh((g1 + g2 + 0.85 * g1 * g2) * 0.72)
        }
        PlateMode::FischingerSlit => {
            // Ornamental optical-track bands with crisp geometric slit modulation
            let band_x = eval_osc_shape(
                OscShape::Ornament,
                wrap_unit(0.5 * m_eff * px + phase_a_turns),
            );
            let band_y = eval_osc_shape(
                OscShape::Ornament,
                wrap_unit(0.5 * n_eff * py + phase_b_turns),
            );
            let diamond = (px.abs() + py.abs()).clamp(0.0, 2.0);
            let (sd, _) = sin_cos_turns(wrap_unit(0.5 * (m_eff + n_eff) * 0.5 * diamond - phase_a_turns));
            fast_tanh((band_x * band_y + 0.45 * sd) * 1.15)
        }
    };

    // Chladni sand accumulates along nodal zero-crossings (`wave ≈ 0`), so
    // `1 / (1 + k * wave^2)` yields a bright, narrow nodal ridge without `expf`.
    let w2 = wave * wave;
    let nodal = 1.0 / (1.0 + 18.0 * w2);
    (wave.clamp(-1.0, 1.0), nodal.clamp(0.0, 1.0))
}

/// Zero-allocation real-time Dual A/V Oscillator with persistent 2D Chladni plate.
#[derive(Clone)]
pub struct DualAvOsc {
    phase_a: f32,
    phase_b: f32,
    spatial_phase_a: f32,
    spatial_phase_b: f32,
    field_curr: [f32; PLATE_CELLS],
    field_prev: [f32; PLATE_CELLS],
    plate_tick: u32,
    optic_l: f32,
    optic_r: f32,
    dc_l_in: f32,
    dc_l_out: f32,
    dc_r_in: f32,
    dc_r_out: f32,
    nodal_env: f32,
    optic_word: u8,
    excite_acc: f32,
}

impl Default for DualAvOsc {
    fn default() -> Self {
        Self::new()
    }
}

impl DualAvOsc {
    pub fn new() -> Self {
        Self {
            phase_a: 0.0,
            phase_b: 0.25,
            spatial_phase_a: 0.0,
            spatial_phase_b: 0.0,
            field_curr: [0.0; PLATE_CELLS],
            field_prev: [0.0; PLATE_CELLS],
            plate_tick: 0,
            optic_l: 0.0,
            optic_r: 0.0,
            dc_l_in: 0.0,
            dc_l_out: 0.0,
            dc_r_in: 0.0,
            dc_r_out: 0.0,
            nodal_env: 0.0,
            optic_word: 0,
            excite_acc: 0.0,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    pub fn optic_word(&self) -> u8 {
        self.optic_word
    }

    /// Bilinear lookup into the persistent `16x16` optical plate for `(x, y)` in `[-1, 1]^2`.
    #[inline]
    fn sample_grid(grid: &[f32; PLATE_CELLS], x: f32, y: f32) -> f32 {
        let u = ((x * 0.5 + 0.5).clamp(0.0, 0.9999)) * (PLATE_DIM - 1) as f32;
        let v = ((y * 0.5 + 0.5).clamp(0.0, 0.9999)) * (PLATE_DIM - 1) as f32;
        let x0 = (u as usize).min(PLATE_DIM - 2);
        let y0 = (v as usize).min(PLATE_DIM - 2);
        let fx = u - x0 as f32;
        let fy = v - y0 as f32;
        let row0 = y0 * PLATE_DIM;
        let row1 = (y0 + 1) * PLATE_DIM;
        let a = grid[row0 + x0];
        let b = grid[row0 + x0 + 1];
        let c = grid[row1 + x0];
        let d = grid[row1 + x0 + 1];
        let top = a + (b - a) * fx;
        let bot = c + (d - c) * fx;
        top + (bot - top) * fy
    }

    /// Advances the persistent 2D optical feedback plate (`field_prev -> field_curr`)
    /// with rotation/zoom advection, Laplacian sand diffusion, and Chladni excitation.
    fn step_optical_plate(
        &mut self,
        params: &DualAvOscParams,
        m_eff: f32,
        n_eff: f32,
        bus_bias: f32,
        excite_drive: f32,
    ) {
        self.field_prev = self.field_curr;

        // Warp angle & zoom respond to fb_warp + live optical feedback energy + ByteBus
        let rot_turns = (params.fb_warp * 0.045 + self.optic_l * params.optic_fb * 0.03 + bus_bias * 0.05)
            .clamp(-0.18, 0.18);
        let (sr, cr) = sin_cos_turns(wrap_unit(rot_turns));
        let zoom = (0.985 - 0.045 * params.fb_warp.abs() - 0.025 * self.nodal_env).clamp(0.90, 1.04);
        let persist = params.plate_persist.clamp(0.0, 0.96);

        for gy in 0..PLATE_DIM {
            let y = (gy as f32 / (PLATE_DIM - 1) as f32) * 2.0 - 1.0;
            let row = gy * PLATE_DIM;
            for gx in 0..PLATE_DIM {
                let x = (gx as f32 / (PLATE_DIM - 1) as f32) * 2.0 - 1.0;

                // Advect previous optical field (TouchDesigner Feedback TOP step)
                let wx = (x * cr - y * sr) * zoom;
                let wy = (x * sr + y * cr) * zoom;
                let prev = Self::sample_grid(&self.field_prev, wx, wy);

                // Subtle 4-neighbor optical diffusion so sand lines bloom smoothly
                let left = self.field_prev[row + gx.saturating_sub(1)];
                let right = self.field_prev[row + (gx + 1).min(PLATE_DIM - 1)];
                let up = self.field_prev[gy.saturating_sub(1) * PLATE_DIM + gx];
                let down = self.field_prev[(gy + 1).min(PLATE_DIM - 1) * PLATE_DIM + gx];
                let diffused = prev * 0.76 + (left + right + up + down) * 0.06;

                let (wave, nodal) = eval_plate_sample(
                    params,
                    self.spatial_phase_a,
                    self.spatial_phase_b,
                    m_eff,
                    n_eff,
                    x,
                    y,
                );
                // Signed Chladni field combining wave amplitude and nodal sand brightness
                let drive = fast_tanh(wave * 1.15 + (nodal - 0.28) * 0.95 + excite_drive * 0.55);
                let next = diffused * persist + drive * (1.0 - persist);
                self.field_curr[row + gx] = if next.is_finite() {
                    next.clamp(-1.0, 1.0)
                } else {
                    0.0
                };
            }
        }

        // Quantize 8 optical probe points on a ring around the plate into `Optic Byte`
        let mut word = 0u8;
        for bit in 0..8 {
            let angle = bit as f32 * 0.125 + self.spatial_phase_a * 0.5;
            let (s, c) = sin_cos_turns(wrap_unit(angle));
            let val = Self::sample_grid(&self.field_curr, c * 0.62, s * 0.62);
            if val > 0.08 {
                word |= 1 << bit;
            }
        }
        self.optic_word = word;
    }

    pub fn process(
        &mut self,
        sample_rate_hz: f32,
        params: &DualAvOscParams,
        inputs: DualAvOscInputs,
    ) -> DualAvOscOutputs {
        let sr = if sample_rate_hz.is_finite() && sample_rate_hz > 1_000.0 {
            sample_rate_hz
        } else {
            48_000.0
        };
        let p = params.sanitized();

        // External GPU / ByteBus optical return perturbs mode indices and warp
        let bus_norm = if inputs.field_bus_patched {
            f32::from(inputs.field_bus_word) / 255.0
        } else {
            0.0
        };
        let bus_signed = if inputs.field_bus_patched {
            bus_norm * 2.0 - 1.0
        } else {
            0.0
        };

        let mode_mod = (inputs.mode_cv * 0.6).clamp(-4.0, 4.0) + bus_signed * 1.75;
        let m_eff = (p.spatial_m + mode_mod).clamp(1.0, 14.0);
        let n_eff = (p.spatial_n - mode_mod * 0.7 + bus_norm * 1.25).clamp(1.0, 14.0);
        let optic_fb_eff = (p.optic_fb + inputs.optic_fb_cv * 0.12).clamp(0.0, 1.0);
        let excite = if inputs.excite_audio.is_finite() {
            inputs.excite_audio.clamp(-2.0, 2.0)
        } else {
            0.0
        };
        self.excite_acc = self.excite_acc * 0.96 + excite * 0.04;

        // Pitch calculation (1 V/Oct)
        let voct_a = if inputs.voct_a.is_finite() {
            inputs.voct_a.clamp(-5.0, 5.0)
        } else {
            0.0
        };
        let voct_b = if inputs.voct_b_patched && inputs.voct_b.is_finite() {
            inputs.voct_b.clamp(-5.0, 5.0)
        } else {
            voct_a
        };

        // Closed-loop optical FM: the visual plate pickup directly frequency-modulates A & B!
        let optic_fm_a = self.optic_l * optic_fb_eff * 1.45;
        let optic_fm_b = self.optic_r * optic_fb_eff * 1.45;

        let freq_a = (p.base_hz * exp2_approx(voct_a) * (1.0 + optic_fm_a * 0.65))
            .clamp(12.0, sr * 0.42);
        let freq_b = (p.base_hz * p.ratio_b * exp2_approx(voct_b) * (1.0 + optic_fm_b * 0.65))
            .clamp(12.0, sr * 0.42);

        // Advance oscillator phases
        self.phase_a = wrap_unit(self.phase_a + freq_a / sr);
        self.phase_b = wrap_unit(self.phase_b + freq_b / sr);

        // Slow spatial drift phase (HydraPy sync) + external ByteBus nudge
        let spatial_rate_a = (0.18 + 0.002 * freq_a + 0.35 * optic_fb_eff) / sr;
        let spatial_rate_b = (0.13 + 0.0017 * freq_b + 0.28 * p.cross_mod) / sr;
        self.spatial_phase_a = wrap_unit(self.spatial_phase_a + spatial_rate_a);
        self.spatial_phase_b = wrap_unit(self.spatial_phase_b + spatial_rate_b);

        // Through-zero cross-phase modulation between Osc A & Osc B
        let raw_a = eval_osc_shape(p.shape_a, self.phase_a);
        let raw_b = eval_osc_shape(p.shape_b, self.phase_b);
        let pm_depth = p.cross_mod * 0.38;
        let osc_a = eval_osc_shape(
            p.shape_a,
            wrap_unit(self.phase_a + raw_b * pm_depth + self.optic_l * optic_fb_eff * 0.22),
        );
        let osc_b = eval_osc_shape(
            p.shape_b,
            wrap_unit(self.phase_b + raw_a * pm_depth + self.optic_r * optic_fb_eff * 0.22),
        );

        // Sub-rate persistent 2D optical plate update (~375 Hz at 48 kHz)
        self.plate_tick = self.plate_tick.wrapping_add(1);
        if self.plate_tick >= PLATE_UPDATE_INTERVAL {
            self.plate_tick = 0;
            self.step_optical_plate(&p, m_eff, n_eff, bus_signed, self.excite_acc);
        }

        // Stereo optical pickup slits orbit on a Lissajous path driven by Osc A & B!
        let orbit = p.scan_orbit * 0.58;
        let px_l = (p.probe_x + osc_a * orbit).clamp(-0.98, 0.98);
        let py_l = (p.probe_y + osc_b * orbit).clamp(-0.98, 0.98);
        // Right optical pickup is slightly offset across the Chladni plate for stereo width
        let px_r = (p.probe_x - osc_b * orbit * 0.85 + 0.14).clamp(-0.98, 0.98);
        let py_r = (p.probe_y + osc_a * orbit * 0.85 - 0.10).clamp(-0.98, 0.98);

        // Sample BOTH instantaneous analytic Chladni interference (audio-rate crispness)
        // AND the persistent 2D optical feedback trail grid (visual memory in the loop!)
        let (inst_l, nodal_l) = eval_plate_sample(
            &p,
            self.phase_a * 0.5 + self.spatial_phase_a,
            self.phase_b * 0.5 + self.spatial_phase_b,
            m_eff,
            n_eff,
            px_l,
            py_l,
        );
        let (inst_r, nodal_r) = eval_plate_sample(
            &p,
            self.phase_a * 0.5 + self.spatial_phase_a,
            self.phase_b * 0.5 + self.spatial_phase_b,
            m_eff,
            n_eff,
            px_r,
            py_r,
        );
        let grid_l = Self::sample_grid(&self.field_curr, px_l, py_l);
        let grid_r = Self::sample_grid(&self.field_curr, px_r, py_r);

        let persist_blend = p.plate_persist * 0.55;
        let pick_l_raw =
            inst_l * (1.0 - persist_blend) + grid_l * persist_blend + excite * 0.25;
        let pick_r_raw =
            inst_r * (1.0 - persist_blend) + grid_r * persist_blend + excite * 0.25;

        // Gentle DC blocker on optical pickups so closed-loop feedback never pegs rails
        let dc_r = 0.996;
        let pick_l = pick_l_raw - self.dc_l_in + dc_r * self.dc_l_out;
        self.dc_l_in = pick_l_raw;
        self.dc_l_out = pick_l.clamp(-2.0, 2.0);

        let pick_r = pick_r_raw - self.dc_r_in + dc_r * self.dc_r_out;
        self.dc_r_in = pick_r_raw;
        self.dc_r_out = pick_r.clamp(-2.0, 2.0);

        // Emphasize Fischinger/Chladni nodal-line edge transitions in the optical return
        let shaped_l = fast_tanh(pick_l * (1.1 + 0.9 * nodal_l));
        let shaped_r = fast_tanh(pick_r * (1.1 + 0.9 * nodal_r));

        // Latch optical feedback for next sample (real closed-loop stability)
        self.optic_l = self.optic_l * 0.35 + shaped_l * 0.65;
        self.optic_r = self.optic_r * 0.35 + shaped_r * 0.65;

        // Smooth nodal energy envelope for `Nodal CV` output (0..10V)
        let nodal_target = 0.5 * (nodal_l + nodal_r);
        self.nodal_env += (nodal_target - self.nodal_env) * 0.008;

        let mix = p.plate_mix;
        let out_l = fast_tanh(osc_a * (1.0 - mix) + shaped_l * mix);
        let out_r = fast_tanh(osc_b * (1.0 - mix) + shaped_r * mix);

        DualAvOscOutputs {
            chladni_l: out_l,
            chladni_r: out_r,
            osc_a,
            osc_b,
            nodal_cv: (self.nodal_env * 10.0).clamp(0.0, 10.0),
            optic_word: self.optic_word,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_presets_are_valid_and_produce_bounded_stereo_audio() {
        for preset in DualAvOscPreset::ALL {
            let params = preset.params();
            assert!(params.is_valid(), "{preset:?} params invalid");
            let mut osc = DualAvOsc::new();
            let mut energy_l = 0.0f32;
            let mut energy_r = 0.0f32;
            let mut max_abs = 0.0f32;
            for _ in 0..4_800 {
                let out = osc.process(48_000.0, &params, DualAvOscInputs::default());
                assert!(out.chladni_l.is_finite() && out.chladni_r.is_finite());
                assert!(out.osc_a.is_finite() && out.osc_b.is_finite());
                assert!(out.nodal_cv.is_finite() && (0.0..=10.0).contains(&out.nodal_cv));
                energy_l += out.chladni_l * out.chladni_l;
                energy_r += out.chladni_r * out.chladni_r;
                max_abs = max_abs.max(out.chladni_l.abs()).max(out.chladni_r.abs());
            }
            assert!(energy_l > 1.0 && energy_r > 1.0, "{preset:?} silent");
            assert!(max_abs <= 1.05, "{preset:?} exceeded safe bounds: {max_abs}");
        }
    }

    #[test]
    fn optical_feedback_and_field_bus_visibly_alter_output_trajectory() {
        let mut base = DualAvOscParams::default();
        base.optic_fb = 0.0;
        let mut with_fb = base;
        with_fb.optic_fb = 0.85;

        let mut osc_dry = DualAvOsc::new();
        let mut osc_fb = DualAvOsc::new();
        let mut osc_bus = DualAvOsc::new();
        let mut diff_fb = 0.0f32;
        let mut diff_bus = 0.0f32;

        for i in 0..2_400 {
            let a = osc_dry.process(48_000.0, &base, DualAvOscInputs::default());
            let b = osc_fb.process(48_000.0, &with_fb, DualAvOscInputs::default());
            let c = osc_bus.process(
                48_000.0,
                &with_fb,
                DualAvOscInputs {
                    field_bus_word: if i > 600 { 0xD5 } else { 0x2A },
                    field_bus_patched: true,
                    ..Default::default()
                },
            );
            diff_fb += (a.chladni_l - b.chladni_l).abs();
            diff_bus += (b.chladni_l - c.chladni_l).abs();
        }
        assert!(diff_fb > 10.0, "Optical feedback must modulate audio: {diff_fb}");
        assert!(diff_bus > 10.0, "External Field Bus must perturb Chladni loop: {diff_bus}");
    }

    #[test]
    fn probe_coordinates_change_chladni_pickup_timbre() {
        let mut p1 = DualAvOscParams::default();
        p1.probe_x = -0.6;
        p1.probe_y = -0.5;
        let mut p2 = p1;
        p2.probe_x = 0.65;
        p2.probe_y = 0.45;

        let mut o1 = DualAvOsc::new();
        let mut o2 = DualAvOsc::new();
        let mut delta = 0.0f32;
        for _ in 0..1_200 {
            let a = o1.process(48_000.0, &p1, DualAvOscInputs::default());
            let b = o2.process(48_000.0, &p2, DualAvOscInputs::default());
            delta += (a.chladni_l - b.chladni_l).abs();
        }
        assert!(delta > 5.0, "Moving probe on Chladni plate should alter pickup timbre: {delta}");
    }

    #[test]
    fn osc_shapes_are_bounded_and_wrap_unit_turns() {
        for shape in OscShape::ALL {
            for k in 0..64 {
                let t = k as f32 / 64.0;
                let v = eval_osc_shape(shape, t);
                assert!(v.is_finite(), "{shape:?} at {t} not finite: {v}");
                assert!((-1.0..=1.0).contains(&v), "{shape:?} at {t} out of range: {v}");
                let wrapped = eval_osc_shape(shape, t + 1.0);
                assert!((wrapped - v).abs() < 1e-5, "{shape:?} wrap mismatch at {t}");
            }
        }
    }

    #[test]
    fn osc_shape_from_index_wraps_and_round_trips() {
        for idx in 0..12 {
            let shape = OscShape::from_index(idx);
            assert_eq!(shape.index(), idx as u8 % 4);
        }
        assert_eq!(OscShape::from_index(0), OscShape::Sine);
        assert_eq!(OscShape::from_index(3), OscShape::Ornament);
    }

    #[test]
    fn sanitized_clamps_out_of_range_and_non_finite_values() {
        let mut p = DualAvOscParams::default();
        p.base_hz = 1.0; // below 20
        p.ratio_b = 100.0; // above 8
        p.spatial_m = 99.0;
        p.spatial_n = 0.5;
        p.cross_mod = f32::NAN;
        p.plate_persist = f32::INFINITY;
        let s = p.sanitized();
        assert!(s.is_valid(), "sanitized params must be valid: {s:?}");
        assert!((s.base_hz - 20.0).abs() < 1e-6);
        assert!((s.ratio_b - 8.0).abs() < 1e-6);
        assert!((s.spatial_m - 12.0).abs() < 1e-6);
        assert!((s.spatial_n - 1.0).abs() < 1e-6);
        assert!((s.cross_mod - 0.0).abs() < 1e-6 || s.cross_mod.is_finite());
        assert!(s.plate_persist <= 0.96);
    }

    #[test]
    fn is_valid_rejects_non_finite_and_out_of_range() {
        let mut p = DualAvOscParams::default();
        assert!(p.is_valid());
        p.base_hz = f32::NAN;
        assert!(!p.is_valid());
        let mut p = DualAvOscParams::default();
        p.ratio_b = 0.0;
        assert!(!p.is_valid());
        let mut p = DualAvOscParams::default();
        p.probe_x = 2.0;
        assert!(!p.is_valid());
    }

    #[test]
    fn process_is_deterministic_for_identical_inputs() {
        let params = DualAvOscParams::default();
        let inputs = DualAvOscInputs {
            voct_a: 1.0,
            voct_b: -0.5,
            voct_b_patched: true,
            mode_cv: 0.7,
            optic_fb_cv: 0.4,
            excite_audio: 0.8,
            field_bus_word: 200,
            field_bus_patched: true,
        };
        let mut o1 = DualAvOsc::new();
        let mut o2 = DualAvOsc::new();
        for _ in 0..512 {
            let a = o1.process(48_000.0, &params, inputs);
            let b = o2.process(48_000.0, &params, inputs);
            assert_eq!(a.chladni_l, b.chladni_l);
            assert_eq!(a.chladni_r, b.chladni_r);
            assert_eq!(a.osc_a, b.osc_a);
            assert_eq!(a.osc_b, b.osc_b);
            assert_eq!(a.nodal_cv, b.nodal_cv);
            assert_eq!(a.optic_word, b.optic_word);
        }
    }

    #[test]
    fn process_outputs_stay_finite_and_in_range_with_extreme_inputs() {
        let params = DualAvOscParams::default();
        let inputs = DualAvOscInputs {
            voct_a: f32::NAN,
            voct_b: 99.0,
            voct_b_patched: true,
            mode_cv: f32::INFINITY,
            optic_fb_cv: -99.0,
            excite_audio: f32::NAN,
            field_bus_word: u8::MAX,
            field_bus_patched: true,
        };
        let mut osc = DualAvOsc::new();
        for _ in 0..512 {
            let out = osc.process(48_000.0, &params, inputs);
            assert!(out.chladni_l.is_finite());
            assert!(out.chladni_r.is_finite());
            assert!(out.osc_a.is_finite());
            assert!(out.osc_b.is_finite());
            assert!(out.nodal_cv.is_finite());
            assert!((0.0..=10.0).contains(&out.nodal_cv), "nodal_cv out of range: {}", out.nodal_cv);
            assert!(out.chladni_l.abs() <= 1.5, "chladni_l too large: {}", out.chladni_l);
            assert!(out.chladni_r.abs() <= 1.5, "chladni_r too large: {}", out.chladni_r);
        }
    }

    #[test]
    fn process_falls_back_to_48khz_for_invalid_sample_rate() {
        let params = DualAvOscParams::default();
        let mut o1 = DualAvOsc::new();
        let mut o2 = DualAvOsc::new();
        let mut ok = true;
        for _ in 0..256 {
            let a = o1.process(0.0, &params, DualAvOscInputs::default());
            let b = o2.process(48_000.0, &params, DualAvOscInputs::default());
            assert!(a.chladni_l.is_finite());
            if (a.chladni_l - b.chladni_l).abs() > 1e-6 { ok = false; }
        }
        assert!(ok, "invalid sample rate must behave like 48kHz fallback");
    }

    #[test]
    fn reset_restores_fresh_state() {
        let params = DualAvOscParams::default();
        let mut osc = DualAvOsc::new();
        for _ in 0..256 {
            osc.process(48_000.0, &params, DualAvOscInputs::default());
        }
        osc.reset();
        assert_eq!(osc.optic_word(), 0);
        let mut fresh = DualAvOsc::new();
        for _ in 0..256 {
            let a = osc.process(48_000.0, &params, DualAvOscInputs::default());
            let b = fresh.process(48_000.0, &params, DualAvOscInputs::default());
            assert_eq!(a.chladni_l, b.chladni_l);
            assert_eq!(a.chladni_r, b.chladni_r);
            assert_eq!(a.osc_a, b.osc_a);
            assert_eq!(a.nodal_cv, b.nodal_cv);
            assert_eq!(a.optic_word, b.optic_word);
        }
    }

    #[test]
    fn process_with_patched_bus_differs_from_unpatched() {
        let params = DualAvOscParams::default();
        let mut a = DualAvOsc::new();
        let mut b = DualAvOsc::new();
        let mut diff = 0.0f32;
        for _ in 0..1_000 {
            let out_a = a.process(48_000.0, &params, DualAvOscInputs::default());
            let out_b = b.process(48_000.0, &params, DualAvOscInputs {
                field_bus_word: 220,
                field_bus_patched: true,
                ..DualAvOscInputs::default()
            });
            diff += (out_a.chladni_l - out_b.chladni_l).abs();
        }
        assert!(diff > 0.0, "patched Field Bus must perturb output");
    }
}
