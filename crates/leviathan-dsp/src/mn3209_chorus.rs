// SPDX-License-Identifier: BSD-3-Clause
//! Clean-room `#![no_std]` MN3209-inspired stereo chorus, adapted from the supplied
//! CZ-3000 / CZ-5000 starter. This is an authored fractional-delay model with
//! pre/de-emphasis, filtering, drive, optional noise and modulated delay times.
//!
//! It does not simulate 256 clocked charge-transfer buckets or a compander circuit,
//! and hardware/circuit parity has not been established. Stereo channels enter
//! independent delay/filter paths; the explicit Width control narrows the wet
//! pair. Dry input is never averaged to mono. No proprietary ROM or GPL/AGPL code.

use core::f32::consts::PI;

use crate_math::{fast_tanh, flush_subnormal};

mod crate_math {
    #[inline]
    pub fn flush_subnormal(x: f32) -> f32 {
        if x.abs() < 1.0e-20_f32 {
            0.0_f32
        } else {
            x
        }
    }

    #[inline]
    pub fn fast_tanh(x: f32) -> f32 {
        // This rational form reaches +/-1 at +/-3; beyond that it overshoots.
        let x = if x.is_nan() {
            0.0_f32
        } else {
            x.clamp(-3.0_f32, 3.0_f32)
        };
        let x2 = x * x;
        x * (27.0_f32 + x2) / (27.0_f32 + 9.0_f32 * x2)
    }
}

/// Fixed storage for the authored maximum 4.017 ms delay through 384 kHz.
pub const BBD_BUFFER_LEN: usize = 2048;
const BBD_BUFFER_MASK: usize = BBD_BUFFER_LEN - 1;
pub const MIN_SAMPLE_RATE: f32 = 8_000.0_f32;
pub const MAX_SAMPLE_RATE: f32 = 384_000.0_f32;
const _: () = assert!(BBD_BUFFER_LEN.is_power_of_two());

/// Stage-count assumption used by the starter to choose its nominal delay time.
/// The software buffer is a fractional delay, not a bucket-by-bucket simulation.
pub const MN3209_STAGES: f32 = 256.0_f32;

/// Chorus LFO topology mode.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChorusMode {
    /// Quarter-cycle-separated triangle delay modulation.
    #[default]
    CzQuadrature = 0,
    /// Dual-rate ensemble modulation (primary slow drift + secondary shimmer).
    DualEnsemble = 1,
    /// Complementary push-pull stereo delay modulation with a narrower sweep.
    DimensionSpatial = 2,
}

impl ChorusMode {
    pub const ALL: [Self; 3] = [
        Self::CzQuadrature,
        Self::DualEnsemble,
        Self::DimensionSpatial,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::CzQuadrature => "Quarter-Cycle Stereo",
            Self::DualEnsemble => "Dual-Rate String Ensemble",
            Self::DimensionSpatial => "Spatial Push-Pull BBD",
        }
    }
}

/// Authored clean-room presets for the `MN3209` stereo chorus stage.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChorusPreset {
    #[default]
    CzSliderHalf,
    CzSliderFull,
    WarmStringEnsemble,
    NoisyVintageBbd,
    SubtleSpatialWidener,
}

impl ChorusPreset {
    pub const ALL: [Self; 5] = [
        Self::CzSliderHalf,
        Self::CzSliderFull,
        Self::WarmStringEnsemble,
        Self::NoisyVintageBbd,
        Self::SubtleSpatialWidener,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::CzSliderHalf => "PD Chorus: Moderate",
            Self::CzSliderFull => "PD Chorus: Deep",
            Self::WarmStringEnsemble => "Warm PD String Ensemble",
            Self::NoisyVintageBbd => "Saturated Chorus + Hiss",
            Self::SubtleSpatialWidener => "Subtle Stereo Widener",
        }
    }

    pub const fn params(self) -> Mn3209Params {
        match self {
            Self::CzSliderHalf => Mn3209Params {
                mode: ChorusMode::CzQuadrature,
                depth: 0.50_f32,
                rate_hz: 0.62_f32,
                mix: 0.48_f32,
                bbd_cutoff_hz: 7_400.0_f32,
                drive: 0.18_f32,
                noise_level: 0.0_f32,
                stereo_width: 1.0_f32,
            },
            Self::CzSliderFull => Mn3209Params {
                mode: ChorusMode::CzQuadrature,
                depth: 0.88_f32,
                rate_hz: 0.78_f32,
                mix: 0.62_f32,
                bbd_cutoff_hz: 6_800.0_f32,
                drive: 0.34_f32,
                noise_level: 0.0_f32,
                stereo_width: 1.0_f32,
            },
            Self::WarmStringEnsemble => Mn3209Params {
                mode: ChorusMode::DualEnsemble,
                depth: 0.72_f32,
                rate_hz: 0.54_f32,
                mix: 0.58_f32,
                bbd_cutoff_hz: 6_200.0_f32,
                drive: 0.26_f32,
                noise_level: 0.0_f32,
                stereo_width: 1.0_f32,
            },
            Self::NoisyVintageBbd => Mn3209Params {
                mode: ChorusMode::CzQuadrature,
                depth: 0.95_f32,
                rate_hz: 0.85_f32,
                mix: 0.68_f32,
                bbd_cutoff_hz: 5_800.0_f32,
                drive: 0.52_f32,
                noise_level: 0.001_40_f32,
                stereo_width: 1.0_f32,
            },
            Self::SubtleSpatialWidener => Mn3209Params {
                mode: ChorusMode::DimensionSpatial,
                depth: 0.32_f32,
                rate_hz: 0.38_f32,
                mix: 0.42_f32,
                bbd_cutoff_hz: 8_600.0_f32,
                drive: 0.12_f32,
                noise_level: 0.0_f32,
                stereo_width: 0.90_f32,
            },
        }
    }
}

/// Complete parameter block for the `MN3209` stereo chorus stage.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mn3209Params {
    pub mode: ChorusMode,
    /// Delay modulation depth (`0.0..=1.0`). Zero bypasses and clears wet history.
    pub depth: f32,
    /// Primary LFO frequency in Hz (`0.08..=6.0`).
    pub rate_hz: f32,
    /// Linear wet/dry blend (`0.0..=1.0`); the wet-only tap stays live at zero mix.
    pub mix: f32,
    /// Anti-aliasing / reconstruction 2-pole BBD low-pass cutoff in Hz (`2_500..=12_000`).
    pub bbd_cutoff_hz: f32,
    /// Analog BBD input headroom / charge-transfer drive (`0.0..=1.0`).
    pub drive: f32,
    /// Optional authored white noise floor (`0.0..=0.005`), not a circuit model.
    pub noise_level: f32,
    /// Wet width: 1 preserves independent L/R; 0 averages wet to mono. Dry stays stereo.
    pub stereo_width: f32,
}

impl Default for Mn3209Params {
    fn default() -> Self {
        Self {
            depth: 0.0_f32,
            ..ChorusPreset::CzSliderHalf.params()
        }
    }
}

impl Mn3209Params {
    #[inline]
    pub fn sanitized(self) -> Self {
        let clean = |v: f32, lo: f32, hi: f32, def: f32| {
            if v.is_finite() {
                v.clamp(lo, hi)
            } else {
                def
            }
        };
        let d = Self::default();
        Self {
            mode: self.mode,
            depth: clean(self.depth, 0.0_f32, 1.0_f32, d.depth),
            rate_hz: clean(self.rate_hz, 0.08_f32, 6.0_f32, d.rate_hz),
            mix: clean(self.mix, 0.0_f32, 1.0_f32, d.mix),
            bbd_cutoff_hz: clean(
                self.bbd_cutoff_hz,
                2_500.0_f32,
                12_000.0_f32,
                d.bbd_cutoff_hz,
            ),
            drive: clean(self.drive, 0.0_f32, 1.0_f32, d.drive),
            noise_level: clean(self.noise_level, 0.0_f32, 0.005_f32, d.noise_level),
            stereo_width: clean(self.stereo_width, 0.0_f32, 1.0_f32, d.stereo_width),
        }
    }

    pub fn is_valid(&self) -> bool {
        *self == self.sanitized()
    }
}

#[inline]
fn tri_wave(phase: f32) -> f32 {
    let p = phase - ((phase as u32) as f32);
    if p < 0.25_f32 {
        p * 4.0_f32
    } else if p < 0.75_f32 {
        2.0_f32 - p * 4.0_f32
    } else {
        p * 4.0_f32 - 4.0_f32
    }
}

#[inline]
fn next_white(rng: &mut u32) -> f32 {
    let mut s = if *rng == 0 { 0x3209_1985 } else { *rng };
    s ^= s << 13;
    s ^= s >> 17;
    s ^= s << 5;
    *rng = s;
    ((s >> 8) as i32 as f32) * (1.0_f32 / 8_388_608.0_f32) - 1.0_f32
}

#[derive(Clone, Copy, Debug, Default)]
struct TwoPoleLp {
    z1: f32,
    z2: f32,
}

impl TwoPoleLp {
    #[inline]
    fn step(&mut self, x: f32, g: f32) -> f32 {
        self.z1 = flush_subnormal(self.z1 + g * (x - self.z1));
        self.z2 = flush_subnormal(self.z2 + g * (self.z1 - self.z2));
        self.z2
    }
}

/// Two independent, fixed-capacity fractional delays with BBD-inspired coloration.
#[derive(Clone, Copy, Debug)]
pub struct Mn3209Chorus {
    line_l: [f32; BBD_BUFFER_LEN],
    line_r: [f32; BBD_BUFFER_LEN],
    write_pos: u16,
    // At 384 kHz a slow f32 phase increment rounds differently over each part
    // of the cycle. Accumulate in f64 to preserve the authored LFO rate.
    lfo_phase_slow: f64,
    lfo_phase_fast: f64,
    pre_lp_l: TwoPoleLp,
    pre_lp_r: TwoPoleLp,
    post_lp_l: TwoPoleLp,
    post_lp_r: TwoPoleLp,
    pre_emph_z_l: f32,
    pre_emph_z_r: f32,
    de_emph_z_l: f32,
    de_emph_z_r: f32,
    dc_x_l: f32,
    dc_y_l: f32,
    dc_x_r: f32,
    dc_y_r: f32,
    rng: u32,
    bypassed: bool,
    sample_rate: f32,
    cutoff_hz: f32,
    inv_sr: f32,
    g_aa: f32,
    g_emph: f32,
    r_dc: f32,
}

impl Default for Mn3209Chorus {
    fn default() -> Self {
        Self {
            line_l: [0.0_f32; BBD_BUFFER_LEN],
            line_r: [0.0_f32; BBD_BUFFER_LEN],
            write_pos: 0,
            lfo_phase_slow: 0.0_f64,
            lfo_phase_fast: 0.37_f64,
            pre_lp_l: TwoPoleLp::default(),
            pre_lp_r: TwoPoleLp::default(),
            post_lp_l: TwoPoleLp::default(),
            post_lp_r: TwoPoleLp::default(),
            pre_emph_z_l: 0.0_f32,
            pre_emph_z_r: 0.0_f32,
            de_emph_z_l: 0.0_f32,
            de_emph_z_r: 0.0_f32,
            dc_x_l: 0.0_f32,
            dc_y_l: 0.0_f32,
            dc_x_r: 0.0_f32,
            dc_y_r: 0.0_f32,
            rng: 0xC250_3209,
            bypassed: true,
            sample_rate: 0.0_f32,
            cutoff_hz: 0.0_f32,
            inv_sr: 0.0_f32,
            g_aa: 0.0_f32,
            g_emph: 0.0_f32,
            r_dc: 0.0_f32,
        }
    }
}

impl Mn3209Chorus {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Apply the node's CV conventions without modifying its authored settings.
    /// Depth adds V/10, while rate uses 1 V/octave. Invalid CV is neutral.
    #[inline]
    pub fn step_pair_cv(
        &mut self,
        input: [f32; 2],
        params: &Mn3209Params,
        sample_rate: f32,
        depth_cv: Option<f32>,
        rate_cv: Option<f32>,
    ) -> ([f32; 2], [f32; 2]) {
        let mut p = params.sanitized();
        let depth_v = depth_cv.filter(|v| v.is_finite()).unwrap_or(0.0_f32);
        let rate_v = rate_cv
            .filter(|v| v.is_finite())
            .unwrap_or(0.0_f32)
            .clamp(-10.0_f32, 10.0_f32);
        p.depth = (p.depth + depth_v * 0.1_f32).clamp(0.0_f32, 1.0_f32);
        let ratio = (-rate_v.abs() * core::f32::consts::LN_2).exp_approx();
        p.rate_hz = (p.rate_hz
            * if rate_v >= 0.0_f32 {
                1.0_f32 / ratio
            } else {
                ratio
            })
        .clamp(0.08_f32, 6.0_f32);
        self.step_pair(input, &p, sample_rate)
    }

    #[inline]
    fn read_hermite(buf: &[f32; BBD_BUFFER_LEN], write_idx: usize, delay_samples: f32) -> f32 {
        let max_d = (BBD_BUFFER_LEN - 4) as f32;
        let d = delay_samples.clamp(2.0_f32, max_d);
        let d_int = d as usize;
        let frac = d - (d_int as f32);

        let i0 = (write_idx + BBD_BUFFER_LEN - d_int + 1) & BBD_BUFFER_MASK;
        let i1 = (write_idx + BBD_BUFFER_LEN - d_int) & BBD_BUFFER_MASK;
        let i2 = (write_idx + BBD_BUFFER_LEN - d_int - 1) & BBD_BUFFER_MASK;
        let i3 = (write_idx + BBD_BUFFER_LEN - d_int - 2) & BBD_BUFFER_MASK;

        let y0 = buf[i0];
        let y1 = buf[i1];
        let y2 = buf[i2];
        let y3 = buf[i3];

        // 4-point Catmull-Rom / Hermite fractional BBD interpolation
        let c0 = y1;
        let c1 = 0.5_f32 * (y2 - y0);
        let c2 = y0 - 2.5_f32 * y1 + 2.0_f32 * y2 - 0.5_f32 * y3;
        let c3 = 0.5_f32 * (y3 - y0) + 1.5_f32 * (y1 - y2);
        ((c3 * frac + c2) * frac + c1) * frac + c0
    }

    /// Processes stereo input `[in_l, in_r]` and returns `(stereo_mix, wet_only)`.
    ///
    /// Zero depth returns finite input bit-for-bit, returns a silent wet tap and
    /// clears prior history once. Zero mix also preserves finite dry input exactly,
    /// but keeps the wet tap running. Nonfinite audio becomes zero. Active wet
    /// processing limits input to +/-4; its outputs remain bounded to that range.
    /// Rates outside 8..384 kHz are clamped; invalid rates use 48 kHz. A host-rate
    /// change resets history because stored samples use the previous rate's units.
    #[inline]
    pub fn step_pair(
        &mut self,
        input: [f32; 2],
        params: &Mn3209Params,
        sample_rate: f32,
    ) -> ([f32; 2], [f32; 2]) {
        let p = params.sanitized();
        let dry = input.map(|v| if v.is_finite() { v } else { 0.0_f32 });

        if p.depth == 0.0_f32 {
            if !self.bypassed {
                self.reset();
            }
            return (dry, [0.0_f32; 2]);
        }

        let sr = if sample_rate.is_finite() {
            sample_rate.clamp(MIN_SAMPLE_RATE, MAX_SAMPLE_RATE)
        } else {
            48_000.0_f32
        };
        if self.sample_rate != 0.0_f32 && self.sample_rate != sr {
            self.reset();
        }
        self.bypassed = false;
        if self.sample_rate != sr {
            self.sample_rate = sr;
            self.inv_sr = 1.0_f32 / sr;
            self.g_emph = 1.0_f32 - (-2.0_f32 * PI * 1_800.0_f32 * self.inv_sr).exp_approx();
            self.r_dc = (-2.0_f32 * PI * 18.0_f32 * self.inv_sr).exp_approx();
        }
        let cutoff = p.bbd_cutoff_hz.min(0.42_f32 * sr);
        if self.cutoff_hz != cutoff {
            self.cutoff_hz = cutoff;
            self.g_aa = 1.0_f32 - (-2.0_f32 * PI * cutoff * self.inv_sr).exp_approx();
        }
        let inv_sr = self.inv_sr;
        let in_l = dry[0].clamp(-4.0_f32, 4.0_f32);
        let in_r = dry[1].clamp(-4.0_f32, 4.0_f32);

        // Advance LFOs
        self.lfo_phase_slow += f64::from(p.rate_hz) * f64::from(inv_sr);
        if self.lfo_phase_slow >= 1.0_f64 {
            self.lfo_phase_slow -= 1.0_f64;
        }
        self.lfo_phase_fast += f64::from(p.rate_hz) * 5.35_f64 * f64::from(inv_sr);
        if self.lfo_phase_fast >= 1.0_f64 {
            self.lfo_phase_fast -= 1.0_f64;
        }
        let slow_phase = self.lfo_phase_slow as f32;
        let fast_phase = self.lfo_phase_fast as f32;

        let (mod_l, mod_r) = match p.mode {
            ChorusMode::CzQuadrature => {
                // Quadrature means a quarter-cycle offset, not opposite phase.
                let l = tri_wave(slow_phase);
                let r = tri_wave(slow_phase + 0.25_f32);
                (l, r)
            }
            ChorusMode::DualEnsemble => {
                let slow_l = tri_wave(slow_phase);
                let slow_r = tri_wave(slow_phase + 0.25_f32);
                let fast_l = tri_wave(fast_phase);
                let fast_r = tri_wave(fast_phase + 0.5_f32);
                (
                    0.76_f32 * slow_l + 0.24_f32 * fast_l,
                    0.76_f32 * slow_r + 0.24_f32 * fast_r,
                )
            }
            ChorusMode::DimensionSpatial => {
                // Halving a wrapped phase only traverses the positive half of a
                // triangle. Use a complete bipolar sweep at the authored rate.
                let l = tri_wave(slow_phase);
                let r = -l;
                (0.60_f32 * l, 0.60_f32 * r)
            }
        };

        // Authored delay contour from the supplied model: nominal 2.667 ms,
        // swept by +/-1.35 ms. No hardware clock or charge transfer is simulated.
        let center_sec = MN3209_STAGES / (2.0_f32 * 48_000.0_f32);
        let sweep_sec = 0.001_35_f32 * p.depth;
        let delay_l_samp = (center_sec + sweep_sec * mod_l) * sr;
        let delay_r_samp = (center_sec + sweep_sec * mod_r) * sr;

        // Pre-emphasis + 2-pole anti-aliasing filter before BBD charge injection
        let g_aa = self.g_aa;
        let g_emph = self.g_emph;

        self.pre_emph_z_l =
            flush_subnormal(self.pre_emph_z_l + g_emph * (in_l - self.pre_emph_z_l));
        self.pre_emph_z_r =
            flush_subnormal(self.pre_emph_z_r + g_emph * (in_r - self.pre_emph_z_r));
        let pre_l = in_l + 0.35_f32 * (in_l - self.pre_emph_z_l);
        let pre_r = in_r + 0.35_f32 * (in_r - self.pre_emph_z_r);

        let drive_gain = 1.0_f32 + 1.35_f32 * p.drive;
        let aa_l = self.pre_lp_l.step(pre_l * drive_gain, g_aa);
        let aa_r = self.pre_lp_r.step(pre_r * drive_gain, g_aa);

        // Authored even-harmonic drive asymmetry and bounded soft rail clip.
        let bbd_in_l = fast_tanh(aa_l - 0.055_f32 * p.drive * aa_l * aa_l);
        let bbd_in_r = fast_tanh(aa_r - 0.055_f32 * p.drive * aa_r * aa_r);

        let w = (self.write_pos as usize) & BBD_BUFFER_MASK;
        self.line_l[w] = flush_subnormal(bbd_in_l);
        self.line_r[w] = flush_subnormal(bbd_in_r);

        let raw_wet_l = Self::read_hermite(&self.line_l, w, delay_l_samp) / drive_gain;
        let raw_wet_r = Self::read_hermite(&self.line_r, w, delay_r_samp) / drive_gain;
        self.write_pos = ((w + 1) & BBD_BUFFER_MASK) as u16;

        // Optional white floor + reconstruction filter + de-emphasis.
        let hiss_l = next_white(&mut self.rng) * p.noise_level * (0.35_f32 + 0.65_f32 * p.depth);
        let hiss_r = next_white(&mut self.rng) * p.noise_level * (0.35_f32 + 0.65_f32 * p.depth);

        let rec_l = self.post_lp_l.step(raw_wet_l + hiss_l, g_aa);
        let rec_r = self.post_lp_r.step(raw_wet_r + hiss_r, g_aa);

        self.de_emph_z_l = flush_subnormal(self.de_emph_z_l + g_emph * (rec_l - self.de_emph_z_l));
        self.de_emph_z_r = flush_subnormal(self.de_emph_z_r + g_emph * (rec_r - self.de_emph_z_r));
        let de_l = 0.74_f32 * rec_l + 0.26_f32 * self.de_emph_z_l;
        let de_r = 0.74_f32 * rec_r + 0.26_f32 * self.de_emph_z_r;

        // 18 Hz DC blocker on wet paths (removes subtle x^2 bucket asymmetry offset)
        let r_dc = self.r_dc;
        let wet_dc_l = flush_subnormal(de_l - self.dc_x_l + r_dc * self.dc_y_l);
        self.dc_x_l = de_l;
        self.dc_y_l = wet_dc_l;

        let wet_dc_r = flush_subnormal(de_r - self.dc_x_r + r_dc * self.dc_y_r);
        self.dc_x_r = de_r;
        self.dc_y_r = wet_dc_r;

        let wet = if p.stereo_width == 1.0_f32 {
            [wet_dc_l, wet_dc_r]
        } else {
            let mid = 0.5_f32 * (wet_dc_l + wet_dc_r);
            let side = 0.5_f32 * (wet_dc_l - wet_dc_r) * p.stereo_width;
            [mid + side, mid - side]
        }
        .map(|v| v.clamp(-4.0_f32, 4.0_f32));
        let mixed = if p.mix == 0.0_f32 {
            dry
        } else if p.mix == 1.0_f32 {
            wet
        } else {
            [
                in_l * (1.0_f32 - p.mix) + wet[0] * p.mix,
                in_r * (1.0_f32 - p.mix) + wet[1] * p.mix,
            ]
        };
        (mixed, wet)
    }

    #[inline]
    pub fn step_mono_to_stereo(
        &mut self,
        mono_in: f32,
        params: &Mn3209Params,
        sample_rate: f32,
    ) -> [f32; 2] {
        self.step_pair([mono_in, mono_in], params, sample_rate).0
    }
}

trait ExpApprox {
    fn exp_approx(self) -> f32;
}

impl ExpApprox for f32 {
    #[inline]
    fn exp_approx(self) -> f32 {
        let x = self.clamp(-8.0_f32, 0.0_f32);
        let u = x * 0.25_f32;
        let u2 = u * u;
        let num = 1.0_f32 + 0.5_f32 * u + 0.083_333_336_f32 * u2;
        let den = 1.0_f32 - 0.5_f32 * u + 0.083_333_336_f32 * u2;
        let r1 = num / den;
        let r2 = r1 * r1;
        r2 * r2
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bypass_preserves_finite_pcm_and_mix_zero_keeps_the_wet_tap_live() {
        let mut chorus = Mn3209Chorus::default();
        let off = Mn3209Params::default();
        for frame in [[-0.0, 0.0], [12.5, -17.0], [f32::MAX, -f32::MAX]] {
            let (mixed, wet) = chorus.step_pair(frame, &off, 48_000.0);
            assert_eq!(mixed.map(f32::to_bits), frame.map(f32::to_bits));
            assert_eq!(wet, [0.0; 2]);
        }

        let active = ChorusPreset::CzSliderHalf.params();
        let muted = Mn3209Params { mix: 0.0, ..active };
        let mut reference = Mn3209Chorus::default();
        let mut wet_energy = 0.0_f32;
        for n in 0..4096 {
            let input = [((n as f32) * 0.043).sin() * 0.7, -0.31];
            let (mixed, wet) = chorus.step_pair(input, &muted, 48_000.0);
            let (_, expected_wet) = reference.step_pair(input, &active, 48_000.0);
            assert_eq!(mixed.map(f32::to_bits), input.map(f32::to_bits));
            assert_eq!(wet, expected_wet, "mix controls only the mixed output");
            wet_energy += wet[0].abs();
        }
        assert!(wet_energy > 1.0);
        for frame in [[12.5, -17.0], [f32::MAX, -f32::MAX]] {
            let (mixed, wet) = chorus.step_pair(frame, &muted, 48_000.0);
            assert_eq!(mixed.map(f32::to_bits), frame.map(f32::to_bits));
            assert!(wet.into_iter().all(|v| v.is_finite() && v.abs() <= 4.0));
        }
    }

    #[test]
    fn stereo_sources_remain_independent_until_width_is_explicitly_reduced() {
        for mode in ChorusMode::ALL {
            let mut chorus = Mn3209Chorus::default();
            let mut p = Mn3209Params {
                mode,
                mix: 1.0,
                ..ChorusPreset::CzSliderFull.params()
            };
            let mut energy = 0.0_f32;
            for n in 0..2048 {
                let input = [if n < 128 { 0.7 } else { 0.0 }, 0.0];
                let (mixed, wet) = chorus.step_pair(input, &p, 96_000.0);
                assert_eq!(mixed, wet, "mix one must be fully wet");
                assert_eq!(wet[1], 0.0, "width one must not crossfeed the other input");
                energy += wet[0].abs();
            }
            assert!(energy > 0.1);
            p.stereo_width = 0.0;
            let (_, wet) = chorus.step_pair([0.0; 2], &p, 96_000.0);
            assert_eq!(
                wet[0], wet[1],
                "width zero deliberately folds only wet audio"
            );
        }
    }

    #[test]
    fn authored_delay_times_survive_high_rates_and_spatial_sweeps_are_bipolar() {
        for rate in [
            8_000.0_f32,
            44_100.0,
            48_000.0,
            96_000.0,
            192_000.0,
            384_000.0,
        ] {
            for (mode, phase, sweep) in [
                (ChorusMode::CzQuadrature, 0.25, 1.0),
                (ChorusMode::DualEnsemble, 0.25, 1.0),
                (ChorusMode::DimensionSpatial, 0.25, 0.6),
                (ChorusMode::DimensionSpatial, 0.75, -0.6),
            ] {
                let mut chorus = Mn3209Chorus::default();
                chorus.lfo_phase_slow = phase;
                chorus.lfo_phase_fast = phase;
                let p = Mn3209Params {
                    mode,
                    depth: 1.0,
                    mix: 1.0,
                    rate_hz: 0.08,
                    drive: 0.0,
                    bbd_cutoff_hz: 12_000.0,
                    ..Mn3209Params::default()
                };
                let delay_seconds = 256.0_f32 / 96_000.0 + 0.001_35 * sweep;
                let mut first = None;
                for n in 0..((delay_seconds + 0.001) * rate) as usize {
                    let (_, wet) =
                        chorus.step_pair([if n == 0 { 1.0 } else { 0.0 }, 0.0], &p, rate);
                    if wet[0].abs() > 1.0e-12 && first.is_none() {
                        first = Some(n);
                    }
                }
                let actual = first.expect("the impulse must reach the wet tap") as f32 / rate;
                // Cubic interpolation has a two-sample precursor; the very slow
                // LFO also moves slightly while the impulse traverses the delay.
                let tolerance = 5.0 / rate + 6.0e-6;
                assert!(
                    (actual - delay_seconds).abs() < tolerance,
                    "{mode:?} {rate} Hz phase {phase}: expected {delay_seconds}s, got {actual}s"
                );
            }
        }
    }

    #[test]
    fn depth_bypass_and_reset_discard_stale_audio_and_restart_deterministically() {
        for preset in ChorusPreset::ALL {
            let p = preset.params();
            let mut chorus = Mn3209Chorus::default();
            for _ in 0..1024 {
                chorus.step_pair([0.8, -0.4], &p, 48_000.0);
            }
            let off = Mn3209Params { depth: 0.0, ..p };
            assert_eq!(
                chorus.step_pair([0.0; 2], &off, 48_000.0),
                ([0.0; 2], [0.0; 2])
            );
            let mut fresh = Mn3209Chorus::default();
            for n in 0..1024 {
                let input = [n as f32 * 0.0002, -0.2];
                assert_eq!(
                    chorus.step_pair(input, &p, 48_000.0),
                    fresh.step_pair(input, &p, 48_000.0)
                );
            }
            chorus.reset();
            fresh.reset();
            for n in 0..1024 {
                let input = [0.3, (n as f32 * 0.072).sin() * 0.5];
                assert_eq!(
                    chorus.step_pair(input, &p, 44_100.0),
                    fresh.step_pair(input, &p, 44_100.0)
                );
            }
            let mut at_new_rate = Mn3209Chorus::default();
            for n in 0..512 {
                let input = [(n as f32 * 0.031).sin() * 0.4, -0.1];
                assert_eq!(
                    chorus.step_pair(input, &p, 96_000.0),
                    at_new_rate.step_pair(input, &p, 96_000.0),
                    "host-rate changes must discard history measured at the old rate"
                );
            }
        }
    }

    #[test]
    fn noise_is_opt_in_and_invalid_inputs_cannot_poison_subsequent_audio() {
        assert_eq!(Mn3209Params::default().depth, 0.0);
        assert_eq!(Mn3209Params::default().noise_level, 0.0);
        for preset in ChorusPreset::ALL {
            let mut chorus = Mn3209Chorus::default();
            let p = preset.params();
            assert!(p.is_valid());
            let mut energy = 0.0_f32;
            for _ in 0..1024 {
                let (mixed, wet) = chorus.step_pair([0.0; 2], &p, 48_000.0);
                energy += mixed[0].abs() + wet[1].abs();
            }
            if preset == ChorusPreset::NoisyVintageBbd {
                assert!(energy > 0.0);
            } else {
                assert_eq!(energy, 0.0, "unselected noise must be silent");
            }
        }
        let mut chorus = Mn3209Chorus::default();
        for mode in ChorusMode::ALL {
            for rate in [
                f32::NAN,
                f32::INFINITY,
                -f32::INFINITY,
                -1.0,
                0.0,
                8_000.0,
                48_000.0,
                384_000.0,
                f32::MAX,
            ] {
                let bad = Mn3209Params {
                    mode,
                    depth: 1.0,
                    mix: 0.9,
                    rate_hz: f32::NAN,
                    bbd_cutoff_hz: f32::INFINITY,
                    drive: f32::MAX,
                    noise_level: f32::NEG_INFINITY,
                    stereo_width: f32::NAN,
                };
                assert!(!bad.is_valid());
                assert!(bad.sanitized().is_valid());
                for input in [
                    [f32::NAN, f32::INFINITY],
                    [f32::MAX, -f32::MAX],
                    [0.2, -0.1],
                ] {
                    let (mixed, wet) = chorus.step_pair(input, &bad, rate);
                    for v in mixed.into_iter().chain(wet) {
                        assert!(v.is_finite() && v.abs() <= 4.0);
                    }
                }
            }
        }
        let p = ChorusPreset::CzSliderHalf.params();
        for _ in 0..2048 {
            let (mixed, wet) = chorus.step_pair([0.2, -0.1], &p, 48_000.0);
            assert!(mixed.into_iter().chain(wet).all(f32::is_finite));
        }
    }

    #[test]
    fn node_cv_is_additive_depth_octave_rate_and_nonfinite_neutral() {
        let off = Mn3209Params::default();
        let on = Mn3209Params { depth: 0.5, ..off };
        let mut cv = Mn3209Chorus::default();
        let mut direct = Mn3209Chorus::default();
        for n in 0..2048 {
            let input = [(n as f32 * 0.04).sin() * 0.5, 0.1];
            assert_eq!(
                cv.step_pair_cv(input, &off, 48_000.0, Some(5.0), None),
                direct.step_pair(input, &on, 48_000.0)
            );
        }
        cv.reset();
        direct.reset();
        for n in 0..2048 {
            let input = [n as f32 * 0.0001, -0.2];
            assert_eq!(
                cv.step_pair_cv(input, &on, 48_000.0, Some(f32::NAN), Some(f32::INFINITY)),
                direct.step_pair(input, &on, 48_000.0)
            );
        }
        let p = Mn3209Params { rate_hz: 1.0, ..on };
        for (volts, expected_hz) in [(-1.0, 0.5), (1.0, 2.0), (100.0, 6.0), (-100.0, 0.08)] {
            cv.reset();
            for _ in 0..4000 {
                cv.step_pair_cv([0.0; 2], &p, 48_000.0, None, Some(volts));
            }
            assert!((cv.lfo_phase_slow - expected_hz * (4000.0 / 48_000.0)).abs() < 0.0001);
        }
        assert_eq!(
            off.depth, 0.0,
            "CV must not rewrite the authored parameters"
        );
    }

    #[test]
    fn slow_modulation_rate_is_preserved_at_high_host_rates() {
        let p = Mn3209Params {
            depth: 1.0,
            rate_hz: 0.08,
            ..Mn3209Params::default()
        };
        for rate in [
            8_000.0_f32,
            44_100.0,
            48_000.0,
            96_000.0,
            192_000.0,
            384_000.0,
        ] {
            let mut chorus = Mn3209Chorus::default();
            chorus.lfo_phase_slow = 0.75;
            let samples = (rate / 8.0) as usize;
            for _ in 0..samples {
                chorus.step_pair([0.0; 2], &p, rate);
            }
            let expected = 0.75 + f64::from(p.rate_hz) * samples as f64 / f64::from(rate);
            assert!(
                (chorus.lfo_phase_slow - expected).abs() < 1.0e-7,
                "{rate} Hz: {} instead of {expected}",
                chorus.lfo_phase_slow
            );
        }
    }

    #[test]
    fn mn3209_chorus_creates_wide_stereo_field_from_mono_pd_signal_with_zero_dc() {
        let mut chorus = Mn3209Chorus::default();
        let params = ChorusPreset::CzSliderFull.params();
        assert!(params.is_valid());

        let mut energy_l = 0.0_f32;
        let mut energy_r = 0.0_f32;
        let mut side_diff = 0.0_f32;
        let mut mean_l = 0.0_f32;
        let mut mean_r = 0.0_f32;

        for n in 0..24_000 {
            let ph = ((n as f32) * 220.0_f32 / 48_000.0_f32) % 1.0_f32;
            let mono_saw = 2.0_f32 * ph - 1.0_f32;
            let [l, r] = chorus.step_mono_to_stereo(mono_saw * 0.6_f32, &params, 48_000.0_f32);
            assert!(l.is_finite() && r.is_finite());
            if n >= 1_024 {
                energy_l += l * l;
                energy_r += r * r;
                side_diff += (l - r).abs();
                mean_l += l;
                mean_r += r;
            }
        }

        assert!(energy_l > 50.0_f32 && energy_r > 50.0_f32);
        assert!(
            side_diff > 100.0_f32,
            "quadrature BBD lines must decorrelate L and R: diff={side_diff}"
        );
        assert!((mean_l / 22_976.0_f32).abs() < 0.01_f32);
        assert!((mean_r / 22_976.0_f32).abs() < 0.01_f32);
    }

    #[test]
    fn zero_depth_is_bit_exact_bypass_and_all_presets_stay_finite() {
        let mut chorus = Mn3209Chorus::default();
        let mut p_off = ChorusPreset::CzSliderHalf.params();
        p_off.depth = 0.0_f32;
        let ([l, r], [wl, wr]) = chorus.step_pair([0.42_f32, -0.31_f32], &p_off, 48_000.0_f32);
        assert_eq!([l, r], [0.42_f32, -0.31_f32]);
        assert_eq!([wl, wr], [0.0_f32, 0.0_f32]);

        for preset in ChorusPreset::ALL {
            let mut ch = Mn3209Chorus::default();
            let pp = preset.params();
            for n in 0..2_048 {
                let s = if (n & 64) == 0 { 0.5_f32 } else { -0.5_f32 };
                let ([ol, or], [wl, wr]) = ch.step_pair([s, s], &pp, 48_000.0_f32);
                assert!(ol.is_finite() && or.is_finite() && wl.is_finite() && wr.is_finite());
            }
        }
    }
}
