// SPDX-License-Identifier: BSD-3-Clause
//! Clean-room `#![no_std]` Evgeny Murzin ANS Photosynth engine (inspired by
//! the 1957 Soviet optical synthesizer and Coil's *ANS*).
//!
//! Synthesizes 72 microtonal pure-sine optical disk tracks (including authentic
//! 72-EDO 16.67-cent spacing) via coupled-form quadrature oscillators read
//! through dual stereo photocell slits scanning a black-mastic glass plate
//! scratched with up to 24 luminous strokes, with sluggish CdS photoresistor
//! inertia and live `ByteBus` (`Field Bus`) optical-zone illumination.

use crate::bessel_membrane::sin_cos_turns;
use crate::fast_tanh;

pub const ANS_PARTIALS: usize = 72;
pub const ANS_COLS: usize = 64;
pub const ANS_PIXELS: usize = ANS_COLS * ANS_PARTIALS;
pub const MAX_ANS_STROKES: usize = 24;
const ANS_CONTROL_INTERVAL: u32 = 64;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AnsDiskScale {
    /// Authentic Murzin ANS 72-EDO (72 microtonal partials across 1 octave = 16.67 cents/track).
    #[default]
    Edo72,
    /// 36-EDO across 2 octaves (third-tone clusters, Solaris / Stalker glass clouds).
    Edo36,
    /// 24-EDO across 3 octaves (quarter-tone microtonal choir).
    Edo24,
    /// 12-EDO across 6 full octaves (chromatic spectral glass score).
    Edo12,
    /// Natural harmonic overtone series (partials 1..72 gently rolled off).
    Harmonic,
}

impl AnsDiskScale {
    pub const ALL: [Self; 5] = [
        Self::Edo72,
        Self::Edo36,
        Self::Edo24,
        Self::Edo12,
        Self::Harmonic,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Edo72 => "72-EDO (1 Oct ANS)",
            Self::Edo36 => "36-EDO (2 Oct)",
            Self::Edo24 => "24-EDO (3 Oct)",
            Self::Edo12 => "12-EDO (6 Oct)",
            Self::Harmonic => "Harmonic 1..72",
        }
    }

    pub const fn short_tag(self) -> &'static str {
        match self {
            Self::Edo72 => "72EDO",
            Self::Edo36 => "36EDO",
            Self::Edo24 => "24EDO",
            Self::Edo12 => "12EDO",
            Self::Harmonic => "HARM",
        }
    }

    pub const fn index(self) -> u8 {
        match self {
            Self::Edo72 => 0,
            Self::Edo36 => 1,
            Self::Edo24 => 2,
            Self::Edo12 => 3,
            Self::Harmonic => 4,
        }
    }

    pub const fn from_index(idx: usize) -> Self {
        Self::ALL[idx % Self::ALL.len()]
    }
}

/// Compact optical slit stroke scratched onto (or erased from) the black-mastic glass plate.
/// Coordinates are normalized `0..=255` (`x`: time across plate, `y`: partial `0..71` low->high).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AnsStroke {
    pub x0: u8,
    pub y0: u8,
    pub x1: u8,
    pub y1: u8,
    /// Brush width in `1..=24` pixels (narrow razor scratch to broad microtonal band).
    pub width: u8,
    /// Optical transmittance `0..=255` (`0` = black mastic eraser, `255` = full lamp slit).
    pub intensity: u8,
}

impl AnsStroke {
    pub const fn new(x0: u8, y0: u8, x1: u8, y1: u8, width: u8, intensity: u8) -> Self {
        Self {
            x0,
            y0,
            x1,
            y1,
            width,
            intensity,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AnsPreset {
    #[default]
    CoilAnsDrone,
    SolarisOcean,
    StalkerGlass,
    CathedralArc,
    OpticalChladniMask,
}

impl AnsPreset {
    pub const ALL: [Self; 5] = [
        Self::CoilAnsDrone,
        Self::SolarisOcean,
        Self::StalkerGlass,
        Self::CathedralArc,
        Self::OpticalChladniMask,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::CoilAnsDrone => "Coil 72-EDO Drone",
            Self::SolarisOcean => "Solaris Ocean",
            Self::StalkerGlass => "Stalker Zone Glass",
            Self::CathedralArc => "Cathedral Arc",
            Self::OpticalChladniMask => "Optical Mask Plate",
        }
    }

    pub fn params(self) -> AnsParams {
        let mut strokes = [AnsStroke::default(); MAX_ANS_STROKES];
        let (scale, base_hz, scan_speed, stereo_slit, cell_slew, lamp_drive, field_mask_mix, mirror_y, count) =
            match self {
                Self::CoilAnsDrone => {
                    // Interweaving microtonal 72-EDO filaments across the mastic plate
                    let s = [
                        AnsStroke::new(4, 34, 250, 42, 6, 235),
                        AnsStroke::new(8, 92, 246, 78, 5, 220),
                        AnsStroke::new(16, 148, 240, 166, 4, 210),
                        AnsStroke::new(0, 206, 255, 194, 4, 190),
                        AnsStroke::new(40, 118, 170, 132, 8, 175),
                        AnsStroke::new(110, 56, 220, 106, 3, 240),
                        AnsStroke::new(28, 176, 130, 142, 3, 215),
                        AnsStroke::new(150, 164, 248, 114, 5, 200),
                    ];
                    strokes[..s.len()].copy_from_slice(&s);
                    (AnsDiskScale::Edo72, 110.0, 0.14, 0.28, 0.58, 0.65, 0.45, false, s.len() as u8)
                }
                Self::SolarisOcean => {
                    // Sweeping 36-EDO swells + deep fundamental ribbon
                    let s = [
                        AnsStroke::new(0, 22, 255, 26, 10, 245),
                        AnsStroke::new(10, 62, 130, 128, 7, 210),
                        AnsStroke::new(130, 128, 248, 70, 7, 210),
                        AnsStroke::new(24, 164, 155, 212, 5, 195),
                        AnsStroke::new(120, 192, 242, 148, 5, 185),
                        AnsStroke::new(60, 96, 196, 96, 12, 145),
                    ];
                    strokes[..s.len()].copy_from_slice(&s);
                    (AnsDiskScale::Edo36, 73.42, 0.11, 0.36, 0.72, 0.60, 0.35, true, s.len() as u8)
                }
                Self::StalkerGlass => {
                    // Fractured 24-EDO shards and high shimmering scratches
                    let s = [
                        AnsStroke::new(0, 40, 86, 48, 5, 240),
                        AnsStroke::new(4, 112, 128, 102, 4, 250),
                        AnsStroke::new(98, 190, 164, 218, 3, 235),
                        AnsStroke::new(148, 74, 218, 86, 5, 225),
                        AnsStroke::new(188, 150, 250, 136, 3, 245),
                        AnsStroke::new(26, 224, 96, 208, 2, 230),
                        AnsStroke::new(120, 28, 210, 34, 6, 200),
                    ];
                    strokes[..s.len()].copy_from_slice(&s);
                    (AnsDiskScale::Edo24, 82.41, 0.22, 0.42, 0.42, 0.72, 0.55, false, s.len() as u8)
                }
                Self::CathedralArc => {
                    // 6-octave chromatic gothic spectral arch
                    let s = [
                        AnsStroke::new(4, 28, 252, 28, 8, 235),
                        AnsStroke::new(12, 72, 128, 152, 6, 220),
                        AnsStroke::new(128, 152, 244, 72, 6, 220),
                        AnsStroke::new(36, 118, 220, 118, 5, 190),
                        AnsStroke::new(68, 184, 188, 218, 4, 185),
                        AnsStroke::new(92, 218, 164, 184, 4, 185),
                    ];
                    strokes[..s.len()].copy_from_slice(&s);
                    (AnsDiskScale::Edo12, 55.0, 0.09, 0.25, 0.68, 0.58, 0.30, false, s.len() as u8)
                }
                Self::OpticalChladniMask => {
                    // Broad open optical strips designed for live GPU / Chladni ByteBus shuttering
                    let s = [
                        AnsStroke::new(0, 30, 255, 36, 14, 215),
                        AnsStroke::new(0, 88, 255, 96, 14, 205),
                        AnsStroke::new(0, 146, 255, 156, 12, 195),
                        AnsStroke::new(0, 204, 255, 214, 12, 185),
                    ];
                    strokes[..s.len()].copy_from_slice(&s);
                    (AnsDiskScale::Edo72, 98.0, 0.16, 0.32, 0.35, 0.70, 0.85, true, s.len() as u8)
                }
            };

        AnsParams {
            base_hz,
            scale,
            scan_speed,
            scan_pos: 0.0,
            stereo_slit,
            cell_slew,
            lamp_drive,
            output_gain: 1.0,
            field_mask_mix,
            mirror_y,
            stroke_count: count,
            strokes,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnsParams {
    pub base_hz: f32,
    pub scale: AnsDiskScale,
    /// Plate transport speed in `-1.0 ..= 1.0` (`0.0` = frozen glass plate).
    pub scan_speed: f32,
    /// Static/offset scan position in `0.0 ..= 1.0`.
    pub scan_pos: f32,
    /// Stereo photocell slit separation in `0.0 ..= 1.0`.
    pub stereo_slit: f32,
    /// Soviet CdS photoresistor inertia in `0.0 ..= 1.0`.
    pub cell_slew: f32,
    /// Optical lamp gain & warm tube saturation in `0.0 ..= 1.0`.
    pub lamp_drive: f32,
    /// Linear gain of all three audio outputs, after lamp saturation.
    pub output_gain: f32,
    /// External `Field Bus` (`ByteBus` / GPU optical probe) zone illumination mix in `0.0 ..= 1.0`.
    pub field_mask_mix: f32,
    /// Vertical Rorschach mirror symmetry across the glass plate.
    pub mirror_y: bool,
    pub stroke_count: u8,
    pub strokes: [AnsStroke; MAX_ANS_STROKES],
}

impl Default for AnsParams {
    fn default() -> Self {
        AnsPreset::CoilAnsDrone.params()
    }
}

impl AnsParams {
    pub fn is_valid(&self) -> bool {
        let range = |x: f32, lo: f32, hi: f32| x.is_finite() && (lo..=hi).contains(&x);
        let unit = |x: f32| range(x, 0.0, 1.0);
        range(self.base_hz, 32.0, 520.0)
            && range(self.scan_speed, -1.0, 1.0)
            && unit(self.scan_pos)
            && unit(self.stereo_slit)
            && unit(self.cell_slew)
            && unit(self.lamp_drive)
            && range(self.output_gain, 0.0, 2.0)
            && unit(self.field_mask_mix)
            && usize::from(self.stroke_count) <= MAX_ANS_STROKES
    }

    pub fn sanitized(mut self) -> Self {
        let clamp_or = |v: f32, lo: f32, hi: f32, d: f32| {
            if v.is_finite() { v.clamp(lo, hi) } else { d }
        };
        let d = Self::default();
        self.base_hz = clamp_or(self.base_hz, 32.0, 520.0, d.base_hz);
        self.scan_speed = clamp_or(self.scan_speed, -1.0, 1.0, d.scan_speed);
        self.scan_pos = clamp_or(self.scan_pos, 0.0, 1.0, d.scan_pos);
        self.stereo_slit = clamp_or(self.stereo_slit, 0.0, 1.0, d.stereo_slit);
        self.cell_slew = clamp_or(self.cell_slew, 0.0, 1.0, d.cell_slew);
        self.lamp_drive = clamp_or(self.lamp_drive, 0.0, 1.0, d.lamp_drive);
        self.output_gain = clamp_or(self.output_gain, 0.0, 2.0, d.output_gain);
        self.field_mask_mix = clamp_or(self.field_mask_mix, 0.0, 1.0, d.field_mask_mix);
        self.stroke_count = self.stroke_count.min(MAX_ANS_STROKES as u8);
        self
    }

    /// Appends a drawn scratch stroke; if at capacity, drops the oldest stroke to keep drawing fluid.
    pub fn push_stroke(&mut self, stroke: AnsStroke) {
        let count = usize::from(self.stroke_count).min(MAX_ANS_STROKES);
        if count < MAX_ANS_STROKES {
            self.strokes[count] = stroke;
            self.stroke_count = (count + 1) as u8;
        } else {
            self.strokes.copy_within(1..MAX_ANS_STROKES, 0);
            self.strokes[MAX_ANS_STROKES - 1] = stroke;
        }
    }

    pub fn pop_stroke(&mut self) -> bool {
        if self.stroke_count > 0 {
            self.stroke_count -= 1;
            true
        } else {
            false
        }
    }

    pub fn clear_plate(&mut self) {
        self.stroke_count = 0;
    }

    /// Cheap fingerprint used by the DSP engine to detect stroke/mirror edits without comparing every cell.
    fn plate_hash(&self) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325_u64 ^ u64::from(self.stroke_count) ^ (u64::from(self.mirror_y) << 8);
        let n = usize::from(self.stroke_count).min(MAX_ANS_STROKES);
        for s in &self.strokes[..n] {
            let packed = u64::from(s.x0)
                | (u64::from(s.y0) << 8)
                | (u64::from(s.x1) << 16)
                | (u64::from(s.y1) << 24)
                | (u64::from(s.width) << 32)
                | (u64::from(s.intensity) << 40);
            h ^= packed;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        h
    }
}

/// Rasterizes the drawn mastic glass plate (`ANS_COLS x ANS_PARTIALS`) into a `0..=255` transmittance grid.
/// Shared by both the real-time DSP engine and the interactive UI OLED so visual and audio match 1:1.
pub fn rasterize_ans_plate(params: &AnsParams, out: &mut [u8; ANS_PIXELS]) {
    out.fill(0);
    let count = usize::from(params.stroke_count).min(MAX_ANS_STROKES);
    for stroke in &params.strokes[..count] {
        paint_stroke(out, *stroke, false);
        if params.mirror_y {
            paint_stroke(out, *stroke, true);
        }
    }
}

fn paint_stroke(grid: &mut [u8; ANS_PIXELS], s: AnsStroke, flip_y: bool) {
    let x0 = f32::from(s.x0) / 255.0 * (ANS_COLS - 1) as f32;
    let x1 = f32::from(s.x1) / 255.0 * (ANS_COLS - 1) as f32;
    let mut y0 = f32::from(s.y0) / 255.0 * (ANS_PARTIALS - 1) as f32;
    let mut y1 = f32::from(s.y1) / 255.0 * (ANS_PARTIALS - 1) as f32;
    if flip_y {
        y0 = (ANS_PARTIALS - 1) as f32 - y0;
        y1 = (ANS_PARTIALS - 1) as f32 - y1;
    }

    let rad = (f32::from(s.width.clamp(1, 24)) * 0.28).max(0.65);
    let rad_sq = rad * rad;
    let dx = x1 - x0;
    let dy = y1 - y0;
    let len_sq = dx * dx + dy * dy;

    let min_x = ((x0.min(x1) - rad - 1.0).max(0.0)) as usize;
    let max_x = ((x0.max(x1) + rad + 1.0).min((ANS_COLS - 1) as f32)) as usize;
    let min_y = ((y0.min(y1) - rad - 1.0).max(0.0)) as usize;
    let max_y = ((y0.max(y1) + rad + 1.0).min((ANS_PARTIALS - 1) as f32)) as usize;

    let is_erase = s.intensity == 0;
    let gain = f32::from(s.intensity) / 255.0;

    for py in min_y..=max_y {
        let fy = py as f32;
        let row_off = py * ANS_COLS;
        for px in min_x..=max_x {
            let fx = px as f32;
            let t = if len_sq > 1e-5 {
                (((fx - x0) * dx + (fy - y0) * dy) / len_sq).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let cx = x0 + dx * t;
            let cy = y0 + dy * t;
            let dist_sq = (fx - cx) * (fx - cx) + (fy - cy) * (fy - cy);
            if dist_sq <= rad_sq {
                let falloff = 1.0 - (dist_sq / rad_sq);
                let idx = row_off + px;
                if is_erase {
                    let keep = (1.0 - falloff).clamp(0.0, 1.0);
                    grid[idx] = (f32::from(grid[idx]) * keep) as u8;
                } else {
                    let val = (falloff * gain * 255.0).clamp(0.0, 255.0) as u8;
                    if val > grid[idx] {
                        grid[idx] = val;
                    }
                }
            }
        }
    }
}

#[inline]
fn exp2_approx(x: f32) -> f32 {
    let clamped = x.clamp(-10.0, 10.0);
    let i = if clamped >= 0.0 {
        clamped as i32
    } else {
        (clamped as i32) - 1
    };
    let f = clamped - i as f32;
    let p = 1.0 + f * (0.6931472 + f * (0.2402265 + f * 0.0555041));
    let bits = (((i + 127).clamp(1, 254)) as u32) << 23;
    p * f32::from_bits(bits)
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

/// Computes partial frequency (Hz) for optical disk track `idx` (`0..ANS_PARTIALS`).
#[inline]
pub fn partial_freq_hz(base_hz: f32, scale: AnsDiskScale, idx: usize) -> f32 {
    let k = idx as f32;
    match scale {
        AnsDiskScale::Edo72 => base_hz * exp2_approx(k / 72.0),
        AnsDiskScale::Edo36 => base_hz * exp2_approx(k / 36.0),
        AnsDiskScale::Edo24 => base_hz * exp2_approx(k / 24.0),
        AnsDiskScale::Edo12 => base_hz * exp2_approx(k / 12.0),
        AnsDiskScale::Harmonic => base_hz * (1.0 + k * 0.5),
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct AnsInputs {
    pub lamp_audio: f32,
    pub lamp_patched: bool,
    pub voct: f32,
    pub scan_cv: f32,
    pub scan_cv_patched: bool,
    pub speed_cv: f32,
    pub slew_cv: f32,
    pub field_bus_word: u8,
    pub field_bus_patched: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct AnsOutputs {
    pub out_l: f32,
    pub out_r: f32,
    pub low_mono: f32,
    pub high_mono: f32,
    pub spec_word: u8,
}

/// Zero-allocation real-time 72-partial Murzin ANS Photosynth voice.
#[derive(Clone)]
pub struct MurzinAnsVoice {
    /// Coupled-form quadrature sine/cosine states for all 72 optical tracks.
    osc_s: [f32; ANS_PARTIALS],
    osc_c: [f32; ANS_PARTIALS],
    step_s: [f32; ANS_PARTIALS],
    step_c: [f32; ANS_PARTIALS],
    /// Smoothed CdS photocell envelopes for Left and Right optical slits.
    amp_l: [f32; ANS_PARTIALS],
    amp_r: [f32; ANS_PARTIALS],
    /// Rasterized `64 x 72` mastic glass plate transmittance (`0..255`).
    plate: [u8; ANS_PIXELS],
    plate_hash: u64,
    last_base_hz: f32,
    last_scale: AnsDiskScale,
    last_sr: f32,
    playhead: f32,
    ctrl_tick: u32,
    spec_word: u8,
    lamp_env: f32,
}

impl Default for MurzinAnsVoice {
    fn default() -> Self {
        Self::new()
    }
}

impl MurzinAnsVoice {
    pub fn new() -> Self {
        // Initialize each optical disk track at a deterministic spread phase so
        // 72 partials never constructively click at t = 0.
        let mut osc_s = [0.0_f32; ANS_PARTIALS];
        let mut osc_c = [1.0_f32; ANS_PARTIALS];
        for i in 0..ANS_PARTIALS {
            let init_turn = wrap_unit(i as f32 * 0.618_034);
            let (s, c) = sin_cos_turns(init_turn);
            osc_s[i] = s;
            osc_c[i] = c;
        }
        Self {
            osc_s,
            osc_c,
            step_s: [0.0; ANS_PARTIALS],
            step_c: [1.0; ANS_PARTIALS],
            amp_l: [0.0; ANS_PARTIALS],
            amp_r: [0.0; ANS_PARTIALS],
            plate: [0; ANS_PIXELS],
            plate_hash: 0,
            last_base_hz: -1.0,
            last_scale: AnsDiskScale::Edo72,
            last_sr: 0.0,
            playhead: 0.0,
            ctrl_tick: ANS_CONTROL_INTERVAL,
            spec_word: 0,
            lamp_env: 1.0,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Restart only the glass transport, retaining oscillator phase, raster and photocell memory.
    pub fn trigger_scan(&mut self) {
        self.playhead = 0.0;
        self.ctrl_tick = ANS_CONTROL_INTERVAL;
    }

    fn update_osc_increments(&mut self, eff_base_hz: f32, scale: AnsDiskScale, sr: f32) {
        let nyquist = sr * 0.44;
        for i in 0..ANS_PARTIALS {
            let hz = partial_freq_hz(eff_base_hz, scale, i);
            if hz < nyquist {
                let turns_per_sample = hz / sr;
                let (s, c) = sin_cos_turns(turns_per_sample);
                self.step_s[i] = s;
                self.step_c[i] = c;
            } else {
                self.step_s[i] = 0.0;
                self.step_c[i] = 1.0;
            }
        }
        self.last_base_hz = eff_base_hz;
        self.last_scale = scale;
        self.last_sr = sr;
    }

    /// Reads one vertical photocell column at normalized `pos` (`0..1`) with linear interpolation.
    #[inline]
    fn sample_column(&self, pos: f32, partial: usize) -> f32 {
        let u = wrap_unit(pos) * (ANS_COLS as f32);
        let c0 = (u as usize) % ANS_COLS;
        let c1 = (c0 + 1) % ANS_COLS;
        let frac = u - (u as usize) as f32;
        let row = partial * ANS_COLS;
        let a = f32::from(self.plate[row + c0]) / 255.0;
        let b = f32::from(self.plate[row + c1]) / 255.0;
        a + (b - a) * frac
    }

    pub fn process(&mut self, sample_rate_hz: f32, params: &AnsParams, inputs: AnsInputs) -> AnsOutputs {
        let sr = if sample_rate_hz.is_finite() && sample_rate_hz > 1_000.0 {
            sample_rate_hz
        } else {
            48_000.0
        };
        let p = params.sanitized();

        // Re-rasterize glass plate only when strokes or mirror flag change
        let hash = p.plate_hash();
        if hash != self.plate_hash {
            rasterize_ans_plate(&p, &mut self.plate);
            self.plate_hash = hash;
        }

        // Control-rate update (every 64 samples ~750 Hz): pitch tuning, CdS photocell envelopes, playhead, Spec Byte
        self.ctrl_tick = self.ctrl_tick.wrapping_add(1);
        if self.ctrl_tick >= ANS_CONTROL_INTERVAL {
            self.ctrl_tick = 0;

            let voct = if inputs.voct.is_finite() {
                inputs.voct.clamp(-4.0, 4.0)
            } else {
                0.0
            };
            let eff_base = (p.base_hz * exp2_approx(voct)).clamp(16.0, 2_000.0);
            if (eff_base - self.last_base_hz).abs() > 0.05
                || p.scale != self.last_scale
                || (sr - self.last_sr).abs() > 1.0
            {
                self.update_osc_increments(eff_base, p.scale, sr);
            }

            // Advance optical plate transport (0.04..0.85 plates/sec, forward or reverse)
            let speed_cv = if inputs.speed_cv.is_finite() {
                inputs.speed_cv
            } else {
                0.0
            };
            let speed_eff = (p.scan_speed + speed_cv * 0.15).clamp(-1.5, 1.5);
            let dt = (ANS_CONTROL_INTERVAL as f32) / sr;
            if inputs.scan_cv_patched && inputs.scan_cv.is_finite() {
                // External Scan CV scrubs directly across the glass plate!
                self.playhead = wrap_unit(p.scan_pos + inputs.scan_cv * 0.1);
            } else {
                self.playhead = wrap_unit(self.playhead + speed_eff * 0.42 * dt);
            }

            let pos_l = wrap_unit(self.playhead + p.scan_pos);
            let pos_r = wrap_unit(pos_l + p.stereo_slit * 0.18);

            // CdS photoresistor inertia (~12ms crisp to ~550ms dreamy Solaris bloom)
            let slew_cv = if inputs.slew_cv.is_finite() {
                inputs.slew_cv
            } else {
                0.0
            };
            let slew_eff = (p.cell_slew + slew_cv * 0.1).clamp(0.0, 1.0);
            let tau_s = 0.012 + slew_eff * slew_eff * 0.54;
            let alpha = (dt / (tau_s + dt)).clamp(0.002, 0.45);

            // External Field Bus (GPU FIELD / AVOSC) illuminates/shutters 8 spectral octave zones
            let mask_mix = if inputs.field_bus_patched {
                p.field_mask_mix
            } else {
                0.0
            };

            let mut zone_energy = [0.0_f32; 8];
            let nyquist = sr * 0.44;
            for i in 0..ANS_PARTIALS {
                let hz = partial_freq_hz(eff_base, p.scale, i);
                if hz >= nyquist {
                    self.amp_l[i] = 0.0;
                    self.amp_r[i] = 0.0;
                    continue;
                }
                // Gentle spectral tilt so high partials sound crystalline, not piercing
                let tilt = 1.0 / (1.0 + (i as f32) * 0.028);
                let zone = (i * 8) / ANS_PARTIALS;
                let bus_bit = ((inputs.field_bus_word >> zone) & 1) != 0;
                let zone_gain = if mask_mix > 0.0 {
                    let optical_shutter = if bus_bit { 1.35 } else { 0.12 };
                    1.0 - mask_mix + mask_mix * optical_shutter
                } else {
                    1.0
                };

                let tl = self.sample_column(pos_l, i) * tilt * zone_gain;
                let tr = self.sample_column(pos_r, i) * tilt * zone_gain;
                self.amp_l[i] += (tl - self.amp_l[i]) * alpha;
                self.amp_r[i] += (tr - self.amp_r[i]) * alpha;
                zone_energy[zone] += 0.5 * (self.amp_l[i] + self.amp_r[i]);

                // Gentle coupled-form amplitude renormalization once per control frame
                let mag2 = self.osc_s[i] * self.osc_s[i] + self.osc_c[i] * self.osc_c[i];
                if mag2 > 0.01 {
                    let inv = 0.5 * (3.0 - mag2);
                    self.osc_s[i] *= inv;
                    self.osc_c[i] *= inv;
                } else {
                    self.osc_s[i] = 0.0;
                    self.osc_c[i] = 1.0;
                }
            }

            // Encode 8 spectral energy zones into latching `Spec Byte`
            let mut word = 0u8;
            for (z, &e) in zone_energy.iter().enumerate() {
                if e > 0.32 {
                    word |= 1 << z;
                }
            }
            self.spec_word = word;
        }

        // Optical lamp audio shuttering (`Lamp In` modulates overall photocell lamp brightness!)
        let lamp_mod = if inputs.lamp_patched && inputs.lamp_audio.is_finite() {
            let target = (0.55 + inputs.lamp_audio.clamp(-1.5, 1.5) * 0.65).clamp(0.05, 1.6);
            self.lamp_env += (target - self.lamp_env) * 0.04;
            self.lamp_env
        } else {
            1.0
        };

        // 72-partial coupled-form additive optical disk summation (zero trig calls per sample!)
        let mut sum_l_lo = 0.0_f32;
        let mut sum_r_lo = 0.0_f32;
        let mut sum_l_hi = 0.0_f32;
        let mut sum_r_hi = 0.0_f32;

        for i in 0..36 {
            let s = self.osc_s[i];
            let c = self.osc_c[i];
            let ks = self.step_s[i];
            let kc = self.step_c[i];
            let ns = s * kc + c * ks;
            let nc = c * kc - s * ks;
            self.osc_s[i] = ns;
            self.osc_c[i] = nc;
            sum_l_lo += ns * self.amp_l[i];
            sum_r_lo += ns * self.amp_r[i];
        }
        for i in 36..ANS_PARTIALS {
            let s = self.osc_s[i];
            let c = self.osc_c[i];
            let ks = self.step_s[i];
            let kc = self.step_c[i];
            let ns = s * kc + c * ks;
            let nc = c * kc - s * ks;
            self.osc_s[i] = ns;
            self.osc_c[i] = nc;
            sum_l_hi += ns * self.amp_l[i];
            sum_r_hi += ns * self.amp_r[i];
        }

        let drive = p.lamp_drive;
        let lamp_gain = drive * (1.12 - 0.28 * drive) * lamp_mod;
        let output = |signal| fast_tanh(signal * lamp_gain) * p.output_gain;
        AnsOutputs {
            out_l: output(sum_l_lo + sum_l_hi),
            out_r: output(sum_r_lo + sum_r_hi),
            low_mono: output(0.5 * (sum_l_lo + sum_r_lo) * 1.35),
            high_mono: output(0.5 * (sum_l_hi + sum_r_hi) * 1.65),
            spec_word: self.spec_word,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_lamp_and_zero_output_gain_mute_all_audio() {
        let render = |lamp_drive, output_gain| {
            let params = AnsParams { lamp_drive, output_gain, ..AnsParams::default() };
            let mut voice = MurzinAnsVoice::default();
            let mut peaks = [0.0_f32; 4];
            for _ in 0..4096 {
                let out = voice.process(48_000.0, &params, AnsInputs::default());
                for (peak, sample) in peaks.iter_mut().zip([out.out_l, out.out_r, out.low_mono, out.high_mono]) {
                    *peak = peak.max(sample.abs());
                }
            }
            peaks
        };
        assert_eq!(render(0.0, 1.0), [0.0; 4]);
        assert_eq!(render(0.9, 0.0), [0.0; 4]);
        let lit = render(0.9, 1.0);
        assert!(lit[0] > 0.01);
        assert_eq!(render(0.9, 0.5), lit.map(|peak| peak * 0.5));
        assert!(render(0.1, 1.0)[0] < lit[0]);
    }

    #[test]
    fn all_ans_presets_are_valid_and_produce_bounded_stereo_drones() {
        for preset in AnsPreset::ALL {
            let params = preset.params();
            assert!(params.is_valid(), "{preset:?} invalid");
            let mut voice = MurzinAnsVoice::new();
            let mut energy_l = 0.0_f32;
            let mut energy_r = 0.0_f32;
            let mut max_abs = 0.0_f32;
            for _ in 0..8_192 {
                let out = voice.process(48_000.0, &params, AnsInputs::default());
                assert!(out.out_l.is_finite() && out.out_r.is_finite());
                assert!(out.low_mono.is_finite() && out.high_mono.is_finite());
                energy_l += out.out_l * out.out_l;
                energy_r += out.out_r * out.out_r;
                max_abs = max_abs.max(out.out_l.abs()).max(out.out_r.abs());
            }
            assert!(energy_l > 5.0 && energy_r > 5.0, "{preset:?} too quiet");
            assert!(max_abs <= 1.05, "{preset:?} exceeded safe bounds: {max_abs}");
        }
    }

    #[test]
    fn blank_mastic_plate_is_silent_and_scratching_stroke_produces_sound() {
        let mut p = AnsParams::default();
        p.clear_plate();
        let mut silent = MurzinAnsVoice::new();
        let mut energy_blank = 0.0_f32;
        for _ in 0..2_048 {
            let out = silent.process(48_000.0, &p, AnsInputs::default());
            energy_blank += out.out_l * out.out_l;
        }
        assert!(energy_blank < 1e-6, "Blank mastic plate must be silent: {energy_blank}");

        p.push_stroke(AnsStroke::new(0, 128, 255, 128, 10, 255));
        let mut energy_scratched = 0.0_f32;
        for _ in 0..4_096 {
            let out = silent.process(48_000.0, &p, AnsInputs::default());
            energy_scratched += out.out_l * out.out_l;
        }
        assert!(energy_scratched > 1.0, "Scratched stroke must sound: {energy_scratched}");
    }

    #[test]
    fn field_bus_optical_shutter_modulates_ans_output() {
        let params = AnsPreset::OpticalChladniMask.params();
        let mut v_dark = MurzinAnsVoice::new();
        let mut v_lit = MurzinAnsVoice::new();
        let mut e_dark = 0.0_f32;
        let mut e_lit = 0.0_f32;
        for _ in 0..6_000 {
            let d = v_dark.process(
                48_000.0,
                &params,
                AnsInputs {
                    field_bus_word: 0x00,
                    field_bus_patched: true,
                    ..Default::default()
                },
            );
            let l = v_lit.process(
                48_000.0,
                &params,
                AnsInputs {
                    field_bus_word: 0xFF,
                    field_bus_patched: true,
                    ..Default::default()
                },
            );
            e_dark += d.out_l * d.out_l;
            e_lit += l.out_l * l.out_l;
        }
        assert!(e_lit > e_dark * 4.0, "Lit Field Bus ({e_lit}) should strongly illuminate ANS vs dark ({e_dark})");
    }

    #[test]
    fn stroke_new_stores_fields() {
        let s = AnsStroke::new(1, 2, 3, 4, 10, 200);
        assert_eq!((s.x0, s.y0, s.x1, s.y1, s.width, s.intensity), (1, 2, 3, 4, 10, 200));
    }

    #[test]
    fn disk_scale_index_round_trip_and_label() {
        for (i, scale) in AnsDiskScale::ALL.iter().enumerate() {
            assert_eq!(scale.index(), i as u8);
            assert_eq!(AnsDiskScale::from_index(i), *scale);
            assert!(!scale.label().is_empty());
            assert!(!scale.short_tag().is_empty());
        }
        assert_eq!(AnsDiskScale::from_index(5), AnsDiskScale::ALL[0]);
        assert_eq!(AnsDiskScale::from_index(100), AnsDiskScale::ALL[100 % 5]);
    }

    #[test]
    fn preset_params_are_valid() {
        for preset in AnsPreset::ALL {
            let p = preset.params();
            assert!(p.is_valid(), "{preset:?} invalid");
        }
    }

    #[test]
    fn push_stroke_keeps_at_most_max_and_clear_plate_empties() {
        let mut p = AnsPreset::CoilAnsDrone.params();
        for _ in 0..(MAX_ANS_STROKES + 5) {
            p.push_stroke(AnsStroke::new(0, 0, 255, 71, 4, 128));
        }
        assert!(usize::from(p.stroke_count) <= MAX_ANS_STROKES);
        p.clear_plate();
        assert_eq!(p.stroke_count, 0);
    }

    #[test]
    fn process_is_deterministic_for_same_inputs() {
        let params = AnsPreset::CathedralArc.params();
        let mut a = MurzinAnsVoice::new();
        let mut b = MurzinAnsVoice::new();
        for _ in 0..4_096 {
            let oa = a.process(48_000.0, &params, AnsInputs::default());
            let ob = b.process(48_000.0, &params, AnsInputs::default());
            assert_eq!(oa.out_l, ob.out_l);
            assert_eq!(oa.out_r, ob.out_r);
            assert_eq!(oa.low_mono, ob.low_mono);
            assert_eq!(oa.high_mono, ob.high_mono);
            assert_eq!(oa.spec_word, ob.spec_word);
        }
    }

    #[test]
    fn process_output_is_finite_and_bounded() {
        let params = AnsPreset::StalkerGlass.params();
        let mut v = MurzinAnsVoice::new();
        for sr in [8_000.0_f32, 48_000.0, 192_000.0] {
            for _ in 0..2_048 {
                let out = v.process(sr, &params, AnsInputs {
                    lamp_audio: 0.5,
                    lamp_patched: true,
                    voct: 1.0,
                    scan_cv: 0.5,
                    scan_cv_patched: true,
                    speed_cv: 0.5,
                    slew_cv: 0.5,
                    field_bus_word: 0xAA,
                    field_bus_patched: true,
                });
                for x in [out.out_l, out.out_r, out.low_mono, out.high_mono] {
                    assert!(x.is_finite(), "non-finite output at {sr}: {x}");
                    assert!(x.abs() <= 1.05, "output out of range: {x}");
                }
            }
        }
    }

    #[test]
    fn reset_restores_initial_state_output() {
        let params = AnsPreset::SolarisOcean.params();
        let mut v = MurzinAnsVoice::new();
        for _ in 0..2_000 {
            v.process(48_000.0, &params, AnsInputs::default());
        }
        v.reset();
        let mut fresh = MurzinAnsVoice::new();
        let o1 = v.process(48_000.0, &params, AnsInputs::default());
        let o2 = fresh.process(48_000.0, &params, AnsInputs::default());
        assert_eq!(o1.out_l, o2.out_l);
        assert_eq!(o1.out_r, o2.out_r);
        assert_eq!(o1.spec_word, o2.spec_word);
    }

    #[test]
    fn nan_inputs_are_handled_without_non_finite_output() {
        let params = AnsPreset::OpticalChladniMask.params();
        let mut v = MurzinAnsVoice::new();
        let out = v.process(48_000.0, &params, AnsInputs {
            lamp_audio: f32::NAN,
            lamp_patched: true,
            voct: f32::NAN,
            scan_cv: f32::NAN,
            scan_cv_patched: true,
            speed_cv: f32::NAN,
            slew_cv: f32::NAN,
            field_bus_word: 0x00,
            field_bus_patched: false,
        });
        assert!(out.out_l.is_finite());
        assert!(out.out_r.is_finite());
    }
}
