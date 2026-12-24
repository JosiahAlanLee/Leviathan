// SPDX-License-Identifier: BSD-3-Clause
//! Clean-room `#![no_std]` Bessel-inspired modal percussion with a shell delay network.
//!
//! Circular-membrane Bessel roots guide a selected bank of modal resonators. Cavity
//! tuning, amplitude-dependent pitch glide, contact rattle, shell coupling, and the
//! two pickup blends are authored synthesis approximations, not a calibrated
//! membrane/cavity model or a Berger-law solver. Hardware parity is not claimed.
//! The full voice's output pair is center-left / rim-right, not level-matched stereo.

use core::f32::consts::{PI, TAU};

use leviathan_core::SOUND_PARAMS;

use crate::fast_tanh;

/// Number of circular-membrane Bessel modes `(m, n)` in the full Modular Patch Studio voice.
pub const FULL_MODES: usize = 12;
/// Number of circular-membrane Bessel modes `(m, n)` in the compact `SynthRack` lane voice.
pub const COMPACT_MODES: usize = 8;
/// Delay capacity per direction, including host rates up to 192 kHz at 2x oversampling.
pub const SHELL_WAVEGUIDE_LEN: usize = 2048;
const COMPACT_SHELL_LEN: usize = 64;
const REFERENCE_SAMPLE_RATE: f32 = 48_000.0;
const MAX_SAMPLE_RATE: f32 = 384_000.0;
const QUIET_STATE: f32 = 1.0e-12;

/// Circular-membrane eigenmode descriptor `(m, n)` where `J_m(j_mn) = 0`.
#[derive(Clone, Copy, Debug)]
pub struct BesselModeSpec {
    /// Azimuthal nodal diameter order `m`.
    pub m: u8,
    /// Radial nodal circle count `n` (`1`-indexed root number).
    pub n: u8,
    /// Positive root `j_{m,n}` of `J_m(x) = 0`.
    pub root: f32,
    /// Vacuum frequency ratio `j_{m,n} / j_{0,1}`.
    pub vacuum_ratio: f32,
    /// Authored kettle-like / harmonic target, interpolated by the cavity control.
    pub cavity_ratio: f32,
    /// Authored relative mode weight; not a calibrated radiation coefficient.
    pub norm: f32,
}

/// Twelve selected circular-membrane mode families, ordered by root frequency.
/// Nonaxisymmetric families use one angular component rather than a complete
/// degenerate sine/cosine pair; this is a compact synthesis model.
pub const BESSEL_MODES: [BesselModeSpec; FULL_MODES] = [
    BesselModeSpec { m: 0, n: 1, root: 2.404_825_6, vacuum_ratio: 1.000_000_0, cavity_ratio: 1.000_0, norm: 1.00 },
    BesselModeSpec { m: 1, n: 1, root: 3.831_706_0, vacuum_ratio: 1.593_340_5, cavity_ratio: 1.500_0, norm: 0.88 },
    BesselModeSpec { m: 2, n: 1, root: 5.135_622_3, vacuum_ratio: 2.135_548_8, cavity_ratio: 2.000_0, norm: 0.78 },
    BesselModeSpec { m: 0, n: 2, root: 5.520_078_1, vacuum_ratio: 2.295_417_2, cavity_ratio: 2.240_0, norm: 0.70 },
    BesselModeSpec { m: 3, n: 1, root: 6.380_161_9, vacuum_ratio: 2.653_066_4, cavity_ratio: 2.500_0, norm: 0.66 },
    BesselModeSpec { m: 1, n: 2, root: 7.015_586_7, vacuum_ratio: 2.917_295_4, cavity_ratio: 2.820_0, norm: 0.58 },
    BesselModeSpec { m: 4, n: 1, root: 7.588_342_4, vacuum_ratio: 3.155_464_8, cavity_ratio: 3.000_0, norm: 0.54 },
    BesselModeSpec { m: 2, n: 2, root: 8.417_244_1, vacuum_ratio: 3.500_147_4, cavity_ratio: 3.350_0, norm: 0.48 },
    BesselModeSpec { m: 0, n: 3, root: 8.653_727_9, vacuum_ratio: 3.598_484_6, cavity_ratio: 3.500_0, norm: 0.44 },
    BesselModeSpec { m: 5, n: 1, root: 8.771_483_8, vacuum_ratio: 3.647_451_1, cavity_ratio: 3.500_0, norm: 0.42 },
    BesselModeSpec { m: 3, n: 2, root: 9.761_023_1, vacuum_ratio: 4.058_932_3, cavity_ratio: 3.920_0, norm: 0.36 },
    BesselModeSpec { m: 1, n: 3, root: 10.173_468_1, vacuum_ratio: 4.230_439_2, cavity_ratio: 4.100_0, norm: 0.33 },
];

/// Authored clean-room presets for Coupled Bessel Membrane percussion.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MembranePreset {
    #[default]
    ConcertKettle,
    TightFieldSnare,
    RimshotKinara,
    SlackFloorTom,
    HollowCenterFrame,
    SympatheticResonator,
}

impl MembranePreset {
    pub const ALL: [Self; 6] = [
        Self::ConcertKettle,
        Self::TightFieldSnare,
        Self::RimshotKinara,
        Self::SlackFloorTom,
        Self::HollowCenterFrame,
        Self::SympatheticResonator,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::ConcertKettle => "Concert Kettle",
            Self::TightFieldSnare => "Tight Field Snare",
            Self::RimshotKinara => "Rimshot Kinara",
            Self::SlackFloorTom => "Slack Floor Tom",
            Self::HollowCenterFrame => "Hollow Center Frame",
            Self::SympatheticResonator => "Sympathetic Resonator",
        }
    }

    pub const fn params(self) -> MembraneParams {
        match self {
            Self::ConcertKettle => MembraneParams {
                decay: 0.68,
                strike_radius: 0.56,
                strike_azimuth: 0.12,
                tension_glide: 0.24,
                snare_wire: 0.0,
                shell_mix: 0.42,
                shell_depth: 0.66,
                shell_reflect: 0.62,
                air_cavity: 0.88,
                beater_hardness: 0.44,
                rim_asymmetry: 0.10,
                sympathetic_gain: 0.25,
            },
            Self::TightFieldSnare => MembraneParams {
                decay: 0.34,
                strike_radius: 0.36,
                strike_azimuth: 0.18,
                tension_glide: 0.30,
                snare_wire: 0.78,
                shell_mix: 0.50,
                shell_depth: 0.28,
                shell_reflect: -0.58,
                air_cavity: 0.22,
                beater_hardness: 0.80,
                rim_asymmetry: 0.16,
                sympathetic_gain: 0.35,
            },
            Self::RimshotKinara => MembraneParams {
                decay: 0.46,
                strike_radius: 0.84,
                strike_azimuth: 0.31,
                tension_glide: 0.18,
                snare_wire: 0.08,
                shell_mix: 0.48,
                shell_depth: 0.40,
                shell_reflect: 0.54,
                air_cavity: 0.74,
                beater_hardness: 0.86,
                rim_asymmetry: 0.22,
                sympathetic_gain: 0.20,
            },
            Self::SlackFloorTom => MembraneParams {
                decay: 0.58,
                strike_radius: 0.29,
                strike_azimuth: 0.07,
                tension_glide: 0.76,
                snare_wire: 0.04,
                shell_mix: 0.56,
                shell_depth: 0.74,
                shell_reflect: -0.64,
                air_cavity: 0.30,
                beater_hardness: 0.58,
                rim_asymmetry: 0.34,
                sympathetic_gain: 0.25,
            },
            Self::HollowCenterFrame => MembraneParams {
                decay: 0.62,
                strike_radius: 0.0,
                strike_azimuth: 0.0,
                tension_glide: 0.40,
                snare_wire: 0.0,
                shell_mix: 0.24,
                shell_depth: 0.18,
                shell_reflect: -0.42,
                air_cavity: 0.10,
                beater_hardness: 0.52,
                rim_asymmetry: 0.05,
                sympathetic_gain: 0.30,
            },
            Self::SympatheticResonator => MembraneParams {
                decay: 0.84,
                strike_radius: 0.48,
                strike_azimuth: 0.22,
                tension_glide: 0.22,
                snare_wire: 0.42,
                shell_mix: 0.60,
                shell_depth: 0.52,
                shell_reflect: 0.68,
                air_cavity: 0.55,
                beater_hardness: 0.60,
                rim_asymmetry: 0.26,
                sympathetic_gain: 0.85,
            },
        }
    }
}

/// Complete synthesis parameter set for the Bessel-inspired membrane engine.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MembraneParams {
    pub decay: f32,
    pub strike_radius: f32,
    pub strike_azimuth: f32,
    pub tension_glide: f32,
    pub snare_wire: f32,
    pub shell_mix: f32,
    pub shell_depth: f32,
    pub shell_reflect: f32,
    pub air_cavity: f32,
    pub beater_hardness: f32,
    pub rim_asymmetry: f32,
    pub sympathetic_gain: f32,
}

impl Default for MembraneParams {
    fn default() -> Self {
        MembranePreset::TightFieldSnare.params()
    }
}

impl MembraneParams {
    #[inline]
    pub fn sanitized(self) -> Self {
        let clean = |v: f32, lo: f32, hi: f32, def: f32| {
            if v.is_finite() { v.clamp(lo, hi) } else { def }
        };
        let d = Self::default();
        Self {
            decay: clean(self.decay, 0.0, 1.0, d.decay),
            strike_radius: clean(self.strike_radius, 0.0, 0.95, d.strike_radius),
            strike_azimuth: clean(self.strike_azimuth, 0.0, 1.0, d.strike_azimuth),
            tension_glide: clean(self.tension_glide, 0.0, 1.0, d.tension_glide),
            snare_wire: clean(self.snare_wire, 0.0, 1.0, d.snare_wire),
            shell_mix: clean(self.shell_mix, 0.0, 1.0, d.shell_mix),
            shell_depth: clean(self.shell_depth, 0.0, 1.0, d.shell_depth),
            shell_reflect: clean(self.shell_reflect, -0.92, 0.92, d.shell_reflect),
            air_cavity: clean(self.air_cavity, 0.0, 1.0, d.air_cavity),
            beater_hardness: clean(self.beater_hardness, 0.0, 1.0, d.beater_hardness),
            rim_asymmetry: clean(self.rim_asymmetry, 0.0, 1.0, d.rim_asymmetry),
            sympathetic_gain: clean(self.sympathetic_gain, 0.0, 1.0, d.sympathetic_gain),
        }
    }

    pub fn is_valid(&self) -> bool {
        *self == self.sanitized()
    }

    #[inline]
    pub fn with_tracker_macros(mut self, macros: &[f32; SOUND_PARAMS]) -> Self {
        self.decay = macros[0].clamp(0.0, 1.0);
        self.strike_radius = (macros[1].clamp(0.0, 1.0) * 0.92).min(0.95);
        self.air_cavity = macros[2].clamp(0.0, 1.0);
        self.snare_wire = macros[3].clamp(0.0, 1.0);
        self.rim_asymmetry = macros[4].clamp(0.0, 1.0);
        self.beater_hardness = macros[5].clamp(0.0, 1.0);
        self.shell_mix = macros[6].clamp(0.0, 1.0);
        self.tension_glide = macros[7].clamp(0.0, 1.0);
        self
    }
}

#[inline]
fn flush_subnormal(x: f32) -> f32 {
    if x.abs() < 1.0e-20_f32 { 0.0_f32 } else { x }
}

#[inline]
fn fast_sqrt(x: f32) -> f32 {
    if x <= 1.0e-30_f32 {
        return 0.0_f32;
    }
    let mut y = f32::from_bits((x.to_bits() >> 1) + 0x1fc0_0000);
    y = 0.5_f32 * (y + x / y);
    y = 0.5_f32 * (y + x / y);
    0.5_f32 * (y + x / y)
}

#[inline]
pub fn sin_cos_turns(turns: f32) -> (f32, f32) {
    let t = turns - (turns as i32 as f32);
    let t = if t < 0.0_f32 { t + 1.0_f32 } else { t };
    let oct_f = t * 8.0_f32;
    let oct = (oct_f as u32) & 7;
    let frac = oct_f - (oct as f32);
    let u = if (oct & 1) != 0 { frac - 1.0_f32 } else { frac };
    let x = u * (PI * 0.25_f32);
    let x2 = x * x;
    let s = x * (1.0_f32 - x2 * (0.166_666_67_f32 - x2 * (0.008_333_331_f32 - x2 * 0.000_198_409_f32)));
    let c = 1.0_f32 - x2 * (0.5_f32 - x2 * (0.041_666_664_f32 - x2 * 0.001_388_839_7_f32));
    match oct {
        0 => (s, c),
        1 | 2 => (c, -s),
        3 | 4 => (-s, -c),
        5 | 6 => (-c, s),
        _ => (s, c),
    }
}

#[inline]
pub fn bessel_j(m: u8, x: f32) -> f32 {
    let x = x.clamp(0.0_f32, 12.0_f32);
    if x < 1.0e-7_f32 {
        return if m == 0 { 1.0_f32 } else { 0.0_f32 };
    }
    let half_x = 0.5_f32 * x;
    let mut term = 1.0_f32;
    // A u8 induction variable would wrap forever for the public input m=255.
    for idx in 1..=u16::from(m) {
        term *= half_x / (idx as f32);
    }
    let neg_hx2 = -(half_x * half_x);
    let mut sum = term;
    let mut k = 1u32;
    while k <= 18 {
        term *= neg_hx2 / ((k * (k + u32::from(m))) as f32);
        sum += term;
        if term.abs() < 1.0e-9_f32 {
            break;
        }
        k += 1;
    }
    sum
}

#[inline]
pub(crate) fn exp_neg_small(x: f32) -> f32 {
    let x = x.clamp(0.0_f32, 8.0_f32);
    let u = x * 0.125_f32;
    let u2 = u * u;
    let num = 1.0_f32 - 0.5_f32 * u + 0.083_333_336_f32 * u2;
    let den = 1.0_f32 + 0.5_f32 * u + 0.083_333_336_f32 * u2;
    let r1 = num / den;
    let r2 = r1 * r1;
    let r4 = r2 * r2;
    r4 * r4
}

#[inline]
pub(crate) fn valid_sample_rate(sample_rate: f32) -> f32 {
    if sample_rate.is_finite() {
        sample_rate.clamp(8_000.0, MAX_SAMPLE_RATE)
    } else {
        REFERENCE_SAMPLE_RATE
    }
}

/// Preserve a reference filter's decay in seconds, not in sample counts.
#[inline]
fn wall_coefficient(sr: f32, reference: f32, negative_log_pole: f32) -> f32 {
    if sr == REFERENCE_SAMPLE_RATE {
        reference
    } else {
        1.0 - exp_neg_small(negative_log_pole * (REFERENCE_SAMPLE_RATE / sr))
    }
}

#[inline]
fn next_noise(rng: &mut u32) -> f32 {
    let mut s = if *rng == 0 { 0x9E37_79B9 } else { *rng };
    s ^= s << 13;
    s ^= s >> 17;
    s ^= s << 5;
    *rng = s;
    ((s >> 8) as i32 as f32) * (1.0_f32 / 8_388_608.0_f32) - 1.0_f32
}

/// Rack-compact 8-mode membrane + snare + shell voice (`<= 384` bytes).
/// The shell retains its 48 kHz tuning through rates up to 384 kHz.
#[derive(Clone, Copy, Debug)]
pub struct CompactMembraneVoice {
    u: [f32; COMPACT_MODES],
    v: [f32; COMPACT_MODES],
    strike_weights: [f32; COMPACT_MODES],
    shell_ring: [f32; COMPACT_SHELL_LEN],
    shell_pos: u8,
    active: bool,
    shell_lp: f32,
    contact_phase: f32,
    contact_inc: f32,
    contact_amp: f32,
    snare_env: f32,
    snare_bp1: f32,
    snare_bp2: f32,
}

const _: () = assert!(core::mem::size_of::<CompactMembraneVoice>() <= 384);

impl Default for CompactMembraneVoice {
    fn default() -> Self {
        Self {
            u: [0.0; COMPACT_MODES],
            v: [0.0; COMPACT_MODES],
            strike_weights: [1.0, 0.5, 0.3, 0.25, 0.2, 0.15, 0.12, 0.1],
            shell_ring: [0.0; COMPACT_SHELL_LEN],
            shell_pos: 0,
            active: false,
            shell_lp: 0.0,
            contact_phase: 1.0,
            contact_inc: 0.01,
            contact_amp: 0.0,
            snare_env: 0.0,
            snare_bp1: 0.0,
            snare_bp2: 0.0,
        }
    }
}

impl CompactMembraneVoice {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    #[inline]
    pub fn step(
        &mut self,
        hz: f32,
        sample_rate: f32,
        trigger: Option<f32>,
        params: &MembraneParams,
        rng: &mut u32,
    ) -> f32 {
        if !self.active && trigger.is_none() {
            return 0.0;
        }
        let sr = valid_sample_rate(sample_rate);
        let p = params.sanitized();

        if let Some(vel) = trigger {
            self.active = true;
            let vel = vel.clamp(0.0_f32, 1.5_f32);
            let r = p.strike_radius;
            let theta = p.strike_azimuth;
            let hard_tilt = 0.25_f32 + 0.75_f32 * p.beater_hardness;
            for i in 0..COMPACT_MODES {
                let spec = BESSEL_MODES[i];
                let radial = bessel_j(spec.m, spec.root * r);
                let (_, az_cos) = sin_cos_turns((spec.m as f32) * theta);
                let hf_scale = 1.0_f32 / (1.0_f32 + (i as f32) * (1.15_f32 - hard_tilt));
                self.strike_weights[i] = radial * az_cos * spec.norm * hf_scale;
            }
            let contact_sec = 0.003_8_f32 - 0.003_45_f32 * p.beater_hardness;
            self.contact_phase = 0.0_f32;
            self.contact_inc = (1.0_f32 / (sr * contact_sec).max(2.0_f32)).min(0.5_f32);
            self.contact_amp =
                vel * (1.35_f32 + 0.75_f32 * p.beater_hardness) * (PI * 0.5_f32) * self.contact_inc;
            self.snare_env = vel * p.snare_wire * 0.45_f32;
        }

        let mut exc = 0.0_f32;
        if self.contact_phase < 1.0_f32 {
            let (s_half, _) = sin_cos_turns(0.5_f32 * self.contact_phase);
            let hiss = next_noise(rng) * p.beater_hardness * 0.22_f32;
            exc = self.contact_amp * (s_half + hiss * s_half);
            self.contact_phase += self.contact_inc;
        }

        let mut energy = 0.0_f32;
        for i in 0..COMPACT_MODES {
            energy += self.u[i] * self.u[i] + self.v[i] * self.v[i];
        }
        let tension_mult = 1.0_f32 + p.tension_glide * 0.75_f32 * fast_sqrt(energy).min(1.8_f32);
        let base_hz = hz.clamp(24.0_f32, 1_600.0_f32);
        let base_t60 = 0.045_f32 + 2.40_f32 * p.decay * p.decay;
        let inv_sr = 1.0_f32 / sr;

        let mut center_disp = 0.0_f32;
        let mut rim_vel = 0.0_f32;

        for i in 0..COMPACT_MODES {
            let spec = BESSEL_MODES[i];
            let ratio = spec.vacuum_ratio + p.air_cavity * (spec.cavity_ratio - spec.vacuum_ratio);
            let sign = if (i & 1) == 0 { 1.0_f32 } else { -1.0_f32 };
            let split = 1.0_f32 + sign * (spec.m as f32) * 0.011_f32 * p.rim_asymmetry;
            let mode_hz = (base_hz * ratio * split * tension_mult).min(0.45_f32 * sr);
            let turns = mode_hz * inv_sr;
            let (s, c) = sin_cos_turns(turns);

            let mode_decay_rate = (6.907_755_f32 / base_t60) * (1.0_f32 + 0.36_f32 * (i as f32));
            let damp = exp_neg_small(mode_decay_rate * inv_sr);

            let u_prev = self.u[i];
            let v_prev = self.v[i];
            let u_next = flush_subnormal(damp * (c * u_prev - s * v_prev) + exc * self.strike_weights[i]);
            let v_next = flush_subnormal(damp * (s * u_prev + c * v_prev));
            self.u[i] = u_next;
            self.v[i] = v_next;

            center_disp += u_next * spec.norm;
            rim_vel += v_next * (0.55_f32 + 0.08_f32 * (i as f32));
        }

        let mut snare_out = 0.0_f32;
        // Muting wires removes their excitation; it must not freeze a live
        // envelope/filter that would reappear when the control is raised later.
        self.snare_env = flush_subnormal(
            self.snare_env * exp_neg_small(inv_sr / (0.035_f32 + 0.28_f32 * p.decay)),
        );
        if p.snare_wire > 0.001_f32 {
            let clearance = 0.015_f32 * (1.0_f32 - 0.65_f32 * p.snare_wire);
            let contact_penetration = (-center_disp - clearance).max(0.0_f32);
            self.snare_env = self.snare_env.max(contact_penetration * p.snare_wire * 1.35_f32);
            if self.snare_env > 1.0e-6_f32 {
                let raw_wire = next_noise(rng) * self.snare_env;
                let f_svf = (2.0_f32 * PI * 2_600.0_f32 * inv_sr).min(0.75_f32);
                let hp = raw_wire - self.snare_bp2 - 0.65_f32 * self.snare_bp1;
                self.snare_bp1 = flush_subnormal(self.snare_bp1 + f_svf * hp);
                self.snare_bp2 = flush_subnormal(self.snare_bp2 + f_svf * self.snare_bp1);
                snare_out = (0.72_f32 * self.snare_bp1 + 0.28_f32 * hp) * (1.4_f32 * p.snare_wire);
            } else {
                self.snare_bp1 = 0.0;
                self.snare_bp2 = 0.0;
            }
        } else {
            self.snare_bp1 = 0.0;
            self.snare_bp2 = 0.0;
        }

        let idx = usize::from(self.shell_pos) & (COMPACT_SHELL_LEN - 1);
        // Keep the original seven reference tap choices, then scale their time.
        // A minimum one-sample causal delay applies at very low host rates.
        let reference_span = 1 + ((p.shell_depth * 6.99_f32) as usize).min(6);
        let delay = ((reference_span as f32) * (sr / REFERENCE_SAMPLE_RATE)).max(1.0);
        let span = delay as usize;
        let frac = delay - (span as f32);
        let read_idx = (idx + COMPACT_SHELL_LEN - span) & (COMPACT_SHELL_LEN - 1);
        let older_idx = (read_idx + COMPACT_SHELL_LEN - 1) & (COMPACT_SHELL_LEN - 1);
        let delayed = self.shell_ring[read_idx]
            + frac * (self.shell_ring[older_idx] - self.shell_ring[read_idx]);
        let wall = wall_coefficient(sr, 0.42, 0.544_727_2);
        self.shell_lp = flush_subnormal(self.shell_lp + wall * (delayed - self.shell_lp));
        let shell_fb = self.shell_lp * p.shell_reflect * 0.72_f32;
        self.shell_ring[idx] = flush_subnormal((rim_vel * 0.65_f32 + shell_fb) * 0.995_f32);
        self.shell_pos = ((idx + 1) & (COMPACT_SHELL_LEN - 1)) as u8;

        // Check the finite delay storage only once per ring traversal, after
        // the modes/contact/rattle are already inaudible. Preserve RNG state.
        if self.shell_pos == 0 && energy < 1.0e-18 && self.contact_phase >= 1.0
            && self.snare_env < QUIET_STATE && self.shell_lp.abs() < QUIET_STATE
            && self.snare_bp1.abs() < QUIET_STATE && self.snare_bp2.abs() < QUIET_STATE
            && self.shell_ring.iter().all(|x| x.abs() < QUIET_STATE)
        {
            self.u.fill(0.0);
            self.v.fill(0.0);
            self.shell_ring.fill(0.0);
            self.shell_lp = 0.0;
            self.snare_env = 0.0;
            self.active = false;
        }

        let membrane_sig = 0.62_f32 * center_disp + 0.38_f32 * rim_vel;
        let combined = membrane_sig * (1.0_f32 - 0.35_f32 * p.shell_mix)
            + delayed * (0.85_f32 * p.shell_mix)
            + snare_out;
        fast_tanh(combined * 1.45_f32)
    }
}

/// Full 12-family modal voice with a fractional-delay shell and external excitation.
/// Output 0 is a center-weighted blend; output 1 is a rim-weighted blend. They
/// deliberately differ in level/phase and form the module's center-left/rim-right pair.
/// Delay storage covers the 48 kHz reference shell through 384 kHz processing.
#[derive(Clone, Copy, Debug)]
pub struct MembraneVoice {
    u: [f32; FULL_MODES],
    v: [f32; FULL_MODES],
    strike_weights: [f32; FULL_MODES],
    rim_pickup_weights: [f32; FULL_MODES],
    fwd_line: [f32; SHELL_WAVEGUIDE_LEN],
    rev_line: [f32; SHELL_WAVEGUIDE_LEN],
    wg_write: u16,
    active: bool,
    wall_lp_fwd: f32,
    wall_lp_rev: f32,
    contact_phase: f32,
    contact_inc: f32,
    contact_amp: f32,
    snare_env: f32,
    snare_bp1: f32,
    snare_bp2: f32,
    rng: u32,
}

impl Default for MembraneVoice {
    fn default() -> Self {
        let mut s = Self {
            u: [0.0; FULL_MODES],
            v: [0.0; FULL_MODES],
            strike_weights: [0.0; FULL_MODES],
            rim_pickup_weights: [0.0; FULL_MODES],
            fwd_line: [0.0; SHELL_WAVEGUIDE_LEN],
            rev_line: [0.0; SHELL_WAVEGUIDE_LEN],
            wg_write: 0,
            active: false,
            wall_lp_fwd: 0.0,
            wall_lp_rev: 0.0,
            contact_phase: 1.0,
            contact_inc: 0.01,
            contact_amp: 0.0,
            snare_env: 0.0,
            snare_bp1: 0.0,
            snare_bp2: 0.0,
            rng: 0xB55E_1001,
        };
        s.update_spatial_weights(0.36, 0.18, 0.65);
        s
    }
}

impl MembraneVoice {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    #[inline]
    fn update_spatial_weights(&mut self, r: f32, theta: f32, hardness: f32) {
        let r = r.clamp(0.0_f32, 0.95_f32);
        let hard_tilt = 0.20_f32 + 0.80_f32 * hardness.clamp(0.0_f32, 1.0_f32);
        for i in 0..FULL_MODES {
            let spec = BESSEL_MODES[i];
            let radial_strike = bessel_j(spec.m, spec.root * r);
            let (az_sin, az_cos) = sin_cos_turns((spec.m as f32) * theta);
            let hf_scale = 1.0_f32 / (1.0_f32 + (i as f32) * (1.10_f32 - 0.85_f32 * hard_tilt));
            self.strike_weights[i] = radial_strike * az_cos * spec.norm * hf_scale;
            let radial_rim = bessel_j(spec.m, spec.root * 0.78_f32);
            self.rim_pickup_weights[i] = radial_rim * (0.65_f32 * az_cos + 0.35_f32 * az_sin) * spec.norm;
        }
    }

    #[inline]
    pub fn step_stereo(
        &mut self,
        hz: f32,
        sample_rate: f32,
        trigger: Option<f32>,
        ext_excite: f32,
        params: &MembraneParams,
    ) -> [f32; 2] {
        let sr = valid_sample_rate(sample_rate);
        let inv_sr = 1.0_f32 / sr;
        let p = params.sanitized();
        let symp = if ext_excite.is_finite() {
            ext_excite.clamp(-4.0_f32, 4.0_f32) * p.sympathetic_gain * 0.045_f32
        } else {
            0.0_f32
        };
        if trigger.is_some() || symp != 0.0 {
            self.active = true;
        } else if !self.active {
            return [0.0; 2];
        }

        if let Some(vel) = trigger {
            let vel = vel.clamp(0.0_f32, 1.5_f32);
            self.update_spatial_weights(p.strike_radius, p.strike_azimuth, p.beater_hardness);
            let contact_sec = 0.004_0_f32 - 0.003_65_f32 * p.beater_hardness;
            self.contact_phase = 0.0_f32;
            self.contact_inc = (1.0_f32 / (sr * contact_sec).max(2.0_f32)).min(0.5_f32);
            self.contact_amp =
                vel * (1.45_f32 + 0.80_f32 * p.beater_hardness) * (PI * 0.5_f32) * self.contact_inc;
            self.snare_env = vel * p.snare_wire * 0.48_f32;
        }

        let mut beater_force = 0.0_f32;
        if self.contact_phase < 1.0_f32 {
            let (s_half, _) = sin_cos_turns(0.5_f32 * self.contact_phase);
            let transient_noise = next_noise(&mut self.rng) * p.beater_hardness * 0.24_f32;
            beater_force = self.contact_amp * s_half * (1.0_f32 + transient_noise);
            self.contact_phase += self.contact_inc;
        }

        let delay_samples = ((4.0_f32 + p.shell_depth * 248.0_f32)
            * (sr / REFERENCE_SAMPLE_RATE)).max(1.0);
        let d_int = delay_samples as usize;
        let d_frac = delay_samples - (d_int as f32);
        let w = usize::from(self.wg_write) & (SHELL_WAVEGUIDE_LEN - 1);
        let r0 = (w + SHELL_WAVEGUIDE_LEN - d_int) & (SHELL_WAVEGUIDE_LEN - 1);
        let r1 = (r0 + SHELL_WAVEGUIDE_LEN - 1) & (SHELL_WAVEGUIDE_LEN - 1);

        let fwd_end = self.fwd_line[r0] + d_frac * (self.fwd_line[r1] - self.fwd_line[r0]);
        let rev_top = self.rev_line[r0] + d_frac * (self.rev_line[r1] - self.rev_line[r0]);

        let wall = wall_coefficient(sr, 0.48, 0.653_926_5);
        self.wall_lp_fwd = flush_subnormal(self.wall_lp_fwd + wall * (fwd_end - self.wall_lp_fwd));
        self.wall_lp_rev = flush_subnormal(self.wall_lp_rev + wall * (rev_top - self.wall_lp_rev));

        let shell_back_pressure = self.wall_lp_rev * p.shell_mix * 0.28_f32;

        let mut energy = 0.0_f32;
        for i in 0..FULL_MODES {
            energy += self.u[i] * self.u[i] + self.v[i] * self.v[i];
        }

        let tension_mult = 1.0_f32 + p.tension_glide * 0.80_f32 * fast_sqrt(energy).min(2.0_f32);
        let base_hz = hz.clamp(22.0_f32, 1_800.0_f32);
        let base_t60 = 0.045_f32 + 2.80_f32 * p.decay * p.decay;

        let mut center_sig = 0.0_f32;
        let mut rim_sig = 0.0_f32;
        let mut axi_vel = 0.0_f32;

        for i in 0..FULL_MODES {
            let spec = BESSEL_MODES[i];
            let ratio = spec.vacuum_ratio + p.air_cavity * (spec.cavity_ratio - spec.vacuum_ratio);
            let sign = if (i & 1) == 0 { 1.0_f32 } else { -1.0_f32 };
            let split = 1.0_f32 + sign * (spec.m as f32) * 0.012_f32 * p.rim_asymmetry;
            let mode_hz = (base_hz * ratio * split * tension_mult).min(0.455_f32 * sr);
            let (s, c) = sin_cos_turns(mode_hz * inv_sr);

            let mode_decay = (6.907_755_f32 / base_t60) * (1.0_f32 + 0.30_f32 * (i as f32));
            let damp = exp_neg_small(mode_decay * inv_sr);
            let one_minus_damp = (1.0_f32 - damp).max(1.0e-5_f32);

            let back_couple = if spec.m == 0 {
                shell_back_pressure * one_minus_damp * spec.norm
            } else {
                0.0_f32
            };
            let symp_couple = symp * (18.0_f32 * one_minus_damp) * spec.norm;
            let mode_exc = beater_force * self.strike_weights[i] + symp_couple + back_couple;

            let u_prev = self.u[i];
            let v_prev = self.v[i];
            let u_next = flush_subnormal(damp * (c * u_prev - s * v_prev) + mode_exc);
            let v_next = flush_subnormal(damp * (s * u_prev + c * v_prev));
            self.u[i] = u_next;
            self.v[i] = v_next;

            if spec.m == 0 {
                center_sig += u_next * spec.norm;
                axi_vel += v_next * spec.norm;
            } else {
                center_sig += u_next * 0.35_f32 * spec.norm;
            }
            rim_sig += (0.55_f32 * u_next + 0.45_f32 * v_next) * self.rim_pickup_weights[i];
        }

        let top_junction = (axi_vel * 0.70_f32 + symp * 2.0_f32 - 0.35_f32 * self.wall_lp_rev) * 0.995_f32;
        let bottom_reflected = self.wall_lp_fwd * p.shell_reflect * 0.995_f32;
        self.fwd_line[w] = flush_subnormal(top_junction);
        self.rev_line[w] = flush_subnormal(bottom_reflected);
        self.wg_write = ((w + 1) & (SHELL_WAVEGUIDE_LEN - 1)) as u16;

        let mut snare_l = 0.0_f32;
        let mut snare_r = 0.0_f32;
        self.snare_env = flush_subnormal(
            self.snare_env * exp_neg_small(inv_sr / (0.035_f32 + 0.30_f32 * p.decay)),
        );
        if p.snare_wire > 0.001_f32 {
            let clearance = 0.014_f32 * (1.0_f32 - 0.65_f32 * p.snare_wire);
            let pen = (-center_sig - clearance).max(0.0_f32);
            self.snare_env = self.snare_env.max(pen * p.snare_wire * 1.45_f32);
            if self.snare_env > 1.0e-6_f32 {
                let n1 = next_noise(&mut self.rng) * self.snare_env;
                let n2 = next_noise(&mut self.rng) * self.snare_env;
                let f_svf = (TAU * 2_750.0_f32 * inv_sr).min(0.75_f32);
                let hp = n1 - self.snare_bp2 - 0.62_f32 * self.snare_bp1;
                self.snare_bp1 = flush_subnormal(self.snare_bp1 + f_svf * hp);
                self.snare_bp2 = flush_subnormal(self.snare_bp2 + f_svf * self.snare_bp1);
                let wire = (0.74_f32 * self.snare_bp1 + 0.26_f32 * hp) * (1.45_f32 * p.snare_wire);
                snare_l = wire + 0.14_f32 * n2 * p.snare_wire;
                snare_r = wire - 0.14_f32 * n2 * p.snare_wire;
            } else {
                self.snare_bp1 = 0.0;
                self.snare_bp2 = 0.0;
            }
        } else {
            self.snare_bp1 = 0.0;
            self.snare_bp2 = 0.0;
        }

        if self.wg_write == 0 && energy < 1.0e-18 && self.contact_phase >= 1.0
            && symp == 0.0 && self.snare_env < QUIET_STATE
            && self.wall_lp_fwd.abs() < QUIET_STATE && self.wall_lp_rev.abs() < QUIET_STATE
            && self.snare_bp1.abs() < QUIET_STATE && self.snare_bp2.abs() < QUIET_STATE
            && self.fwd_line.iter().chain(self.rev_line.iter()).all(|x| x.abs() < QUIET_STATE)
        {
            self.u.fill(0.0);
            self.v.fill(0.0);
            self.fwd_line.fill(0.0);
            self.rev_line.fill(0.0);
            self.wall_lp_fwd = 0.0;
            self.wall_lp_rev = 0.0;
            self.snare_env = 0.0;
            self.active = false;
        }

        let shell_rad = 0.65_f32 * fwd_end + 0.35_f32 * rev_top;
        let out_center = fast_tanh(
            (center_sig * (1.0_f32 - 0.32_f32 * p.shell_mix) + shell_rad * p.shell_mix * 0.90_f32 + snare_l)
                * 1.45_f32,
        );
        let out_rim = fast_tanh(
            ((0.45_f32 * center_sig + 0.85_f32 * rim_sig) * (1.0_f32 - 0.25_f32 * p.shell_mix)
                + (0.45_f32 * rev_top - 0.35_f32 * fwd_end) * p.shell_mix * 0.90_f32
                + snare_r)
                * 1.45_f32,
        );
        [out_center, out_rim]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bessel_j_zeros_and_center_nulling_match_circular_membrane_theory() {
        assert!((bessel_j(0, 0.0) - 1.0).abs() < 1e-6);
        for m in 1..=5 {
            assert!(bessel_j(m, 0.0).abs() < 1e-6);
        }
        for spec in BESSEL_MODES {
            let residual = bessel_j(spec.m, spec.root).abs();
            assert!(
                residual < 5.0e-4,
                "mode ({},{}) root {} had residual {}",
                spec.m,
                spec.n,
                spec.root,
                residual
            );
        }
        let nodal_r = BESSEL_MODES[0].root / BESSEL_MODES[3].root;
        assert!(bessel_j(0, BESSEL_MODES[3].root * nodal_r).abs() < 1e-4);
    }

    #[test]
    fn bessel_evaluation_is_bounded_for_every_public_order() {
        for order in 0..=u8::MAX {
            for x in [0.0_f32, 1.0, 12.0] {
                assert!(bessel_j(order, x).is_finite(), "order={order}, x={x}");
            }
        }
        assert_eq!(bessel_j(u8::MAX, 1.0), 0.0); // Below f32 precision, not a loop overflow.
    }

    #[test]
    fn center_vs_rim_strikes_and_sympathetic_excitation_produce_distinct_finite_audio() {
        let mut voice = MembraneVoice::default();
        let mut center_params = MembranePreset::HollowCenterFrame.params();
        center_params.strike_radius = 0.0;
        let mut rim_params = center_params;
        rim_params.strike_radius = 0.86;

        let mut e_center = 0.0_f32;
        let mut diff = 0.0_f32;
        let mut v_center = MembraneVoice::default();
        let mut v_rim = MembraneVoice::default();
        for i in 0..2048 {
            let trig = if i == 0 { Some(1.0) } else { None };
            let c = v_center.step_stereo(110.0, 48_000.0, trig, 0.0, &center_params);
            let r = v_rim.step_stereo(110.0, 48_000.0, trig, 0.0, &rim_params);
            assert!(c[0].is_finite() && c[1].is_finite() && r[0].is_finite() && r[1].is_finite());
            e_center += c[0] * c[0];
            diff += (c[0] - r[0]).abs();
        }
        assert!(e_center > 0.02, "e_center={e_center}");
        assert!(diff > 0.5, "center vs rim strike must yield measurably different modal spectra: diff={diff}");

        voice.reset();
        let symp_params = MembranePreset::SympatheticResonator.params();
        let mut symp_energy = 0.0_f32;
        for n in 0..2048 {
            let (s, _) = sin_cos_turns((n as f32) * 110.0 / 48_000.0);
            let out = voice.step_stereo(110.0, 48_000.0, None, s * 0.8, &symp_params);
            assert!(out[0].is_finite() && out[1].is_finite());
            symp_energy += out[0] * out[0] + out[1] * out[1];
        }
        assert!(symp_energy > 1.0e-4, "sympathetic audio input should excite membrane modes");
    }

    #[test]
    fn presets_keep_reference_voicing_bounded_output_and_low_mean_bias() {
        assert!(core::mem::size_of::<CompactMembraneVoice>() <= 384);
        let mut voice = CompactMembraneVoice::default();
        let mut rng = 0x1234_5678;
        let p = MembranePreset::SlackFloorTom.params();
        let mut energy = 0.0_f32;
        for i in 0..4096 {
            let s = voice.step(82.0, 48_000.0, (i == 0).then_some(1.0), &p, &mut rng);
            assert!(s.is_finite());
            energy += s * s;
        }
        assert!(energy > 0.02, "compact energy={energy}");

        // These are the authored 48 kHz pickup levels, including their deliberate
        // imbalance. RMS is a loudness property, not a proof of network passivity;
        // unforced decay is tested separately below rather than lowering gains to
        // satisfy the original patch's arbitrary RMS < 0.45 assertion.
        let reference_rms = [
            [0.500_047_7_f32, 0.467_831_3],
            [0.517_340_6, 0.507_585_6],
            [0.161_212_4, 0.116_516_6],
            [0.553_517_0, 0.440_683_3],
            [0.693_450_0, 0.558_997_8],
            [0.488_720_2, 0.544_417_9],
        ];
        for (preset, expected) in MembranePreset::ALL.into_iter().zip(reference_rms) {
            let mut v = MembraneVoice::default();
            let pp = preset.params();
            let mut mean = 0.0_f32;
            let mut sq = [0.0_f32; 2];
            for n in 0..96_000 {
                let trig = (n % 12_000 == 0).then_some(1.2);
                let [l, r] = v.step_stereo(65.0, 48_000.0, trig, 0.0, &pp);
                assert!(l.is_finite() && r.is_finite());
                assert!(l.abs() <= 1.000_001 && r.abs() <= 1.000_001);
                mean += 0.5 * (l + r);
                sq[0] += l * l;
                sq[1] += r * r;
            }
            mean /= 96_000.0;
            assert!(mean.abs() < 0.01, "preset {preset:?} drifted in DC: mean={mean}");
            for channel in 0..2 {
                let rms = fast_sqrt(sq[channel] / 96_000.0);
                assert!((rms - expected[channel]).abs() < 0.001,
                    "preset {preset:?} channel {channel} changed level: {rms}");
            }
        }
    }

    #[test]
    fn muted_wires_decay_and_do_not_replay_a_tail_when_reenabled() {
        for wire in [0.0_f32, 0.000_5] {
            let mut p = MembranePreset::TightFieldSnare.params();
            let mut compact = CompactMembraneVoice::default();
            let mut full = MembraneVoice::default();
            let mut rng = 1234;
            compact.step(65.0, 48_000.0, Some(1.0), &p, &mut rng);
            full.step_stereo(65.0, 48_000.0, Some(1.0), 0.0, &p);
            p.snare_wire = wire;
            for _ in 0..384_000 {
                compact.step(65.0, 48_000.0, None, &p, &mut rng);
                full.step_stereo(65.0, 48_000.0, None, 0.0, &p);
            }
            assert!(!compact.active && !full.active, "silent voices must retire");
            p.snare_wire = 0.78;
            for _ in 0..4800 {
                assert_eq!(compact.step(65.0, 48_000.0, None, &p, &mut rng), 0.0);
                assert_eq!(full.step_stereo(65.0, 48_000.0, None, 0.0, &p), [0.0; 2]);
            }
            // Retirement keeps the engine responsive to the next real strike.
            let mut energy = 0.0_f32;
            for n in 0..1024 {
                let trigger = (n == 0).then_some(1.0);
                let c = compact.step(65.0, 48_000.0, trigger, &p, &mut rng);
                let f = full.step_stereo(65.0, 48_000.0, trigger, 0.0, &p);
                energy += c * c + f[0] * f[0] + f[1] * f[1];
            }
            assert!(energy > 0.02);
        }
    }

    #[test]
    fn shells_preserve_travel_time_and_wall_decay_across_processing_rates() {
        for sr in [44_100.0_f32, 48_000.0, 96_000.0, 192_000.0, 384_000.0] {
            let mut p = MembranePreset::ConcertKettle.params();
            p.snare_wire = 0.0;
            p.sympathetic_gain = 0.0;
            p.shell_reflect = 0.0;
            p.shell_mix = 1.0;
            p.shell_depth = 0.5; // Full network: 128 samples at the reference rate.
            let mut full = MembraneVoice::default();
            full.active = true;
            // A travelling pulse just written one frame before the observation.
            full.fwd_line[SHELL_WAVEGUIDE_LEN - 1] = 1.0;
            let mut full_first = None;
            for n in 0..((sr * 0.004) as usize) {
                let y = full.step_stereo(65.0, sr, None, 0.0, &p);
                if y[0].abs() > 0.01 && full_first.is_none() { full_first = Some(n + 1); }
            }
            let full_time = (full_first.expect("full shell pulse") as f32) / sr;
            assert!((full_time - 128.0 / REFERENCE_SAMPLE_RATE).abs() <= 1.1 / sr);

            p.shell_depth = 1.0; // Compact network: seven reference samples.
            let mut compact = CompactMembraneVoice::default();
            compact.active = true;
            compact.shell_ring[COMPACT_SHELL_LEN - 1] = 1.0;
            let mut rng = 1234;
            let mut compact_first = None;
            for n in 0..((sr * 0.001) as usize) {
                let y = compact.step(65.0, sr, None, &p, &mut rng);
                if y.abs() > 0.01 && compact_first.is_none() { compact_first = Some(n + 1); }
            }
            let compact_time = (compact_first.expect("compact shell pulse") as f32) / sr;
            assert!((compact_time - 7.0 / REFERENCE_SAMPLE_RATE).abs() <= 1.1 / sr);

            // Seed the wall filter while all travelling waves and modes are zero.
            // Its continuous-time attenuation after 1 ms should be rate invariant.
            let mut full = MembraneVoice::default();
            full.active = true;
            full.wall_lp_fwd = 1.0;
            let mut compact = CompactMembraneVoice::default();
            compact.active = true;
            compact.shell_lp = 1.0;
            for _ in 0..(sr / 1000.0) as usize {
                full.step_stereo(65.0, sr, None, 0.0, &p);
                compact.step(65.0, sr, None, &p, &mut rng);
            }
            let time = ((sr / 1000.0) as usize as f64) / f64::from(sr);
            let full_expected = 0.52_f64.powf(time * 48_000.0);
            let compact_expected = 0.58_f64.powf(time * 48_000.0);
            assert!((f64::from(full.wall_lp_fwd) / full_expected - 1.0).abs() < 0.002);
            assert!((f64::from(compact.shell_lp) / compact_expected - 1.0).abs() < 0.002);
        }
    }

    #[test]
    fn maximum_decay_and_shell_feedback_drain_after_forcing_stops() {
        fn full_energy(v: &MembraneVoice) -> f32 {
            v.u.iter().chain(v.v.iter()).chain(v.fwd_line.iter()).chain(v.rev_line.iter())
                .map(|x| x * x).sum()
        }
        for sr in [8000.0_f32, 48_000.0] {
            for reflect in [-0.92_f32, 0.92] {
                for hz in [22.0_f32, 65.0, 1800.0] {
                    let p = MembraneParams {
                        decay: 1.0, shell_mix: 1.0, shell_depth: 1.0,
                        shell_reflect: reflect, tension_glide: 1.0,
                        sympathetic_gain: 1.0, snare_wire: 1.0,
                        beater_hardness: 1.0, ..MembraneParams::default()
                    };
                    let mut v = MembraneVoice::default();
                    for n in 0..(sr / 2.0) as usize {
                        let (s, _) = sin_cos_turns((n as f32) * hz / sr);
                        v.step_stereo(hz, sr, (n == 0).then_some(1.5), 4.0 * s, &p);
                    }
                    let driven = full_energy(&v);
                    assert!(driven.is_finite() && driven > 0.0001);
                    let mut late_sq = 0.0_f32;
                    let tail_frames = (12.0 * sr) as usize;
                    let window = (0.25 * sr) as usize;
                    for n in 0..tail_frames {
                        let [l, r] = v.step_stereo(hz, sr, None, 0.0, &p);
                        assert!(l.is_finite() && r.is_finite());
                        assert!(l.abs() <= 1.000_001 && r.abs() <= 1.000_001);
                        if n >= tail_frames - window { late_sq += l * l + r * r; }
                    }
                    let remaining = full_energy(&v);
                    assert!(remaining.is_finite() && remaining < driven * 1.0e-12,
                        "sr={sr}, reflection={reflect}, hz={hz}: {driven} -> {remaining}");
                    assert!(late_sq / ((2 * window) as f32) < 1.0e-12);
                }
            }
        }
    }

    #[test]
    fn fresh_silent_voices_skip_processing_without_advancing_random_or_delay_state() {
        let p = MembraneParams::default();
        let mut full = MembraneVoice::default();
        let mut compact = CompactMembraneVoice::default();
        let mut rng = 1234;
        let full_rng = full.rng;
        for _ in 0..1000 {
            assert_eq!(full.step_stereo(65.0, 384_000.0, None, 0.0, &p), [0.0; 2]);
            assert_eq!(compact.step(65.0, 384_000.0, None, &p, &mut rng), 0.0);
        }
        assert_eq!((full.wg_write, compact.shell_pos, full.rng, rng), (0, 0, full_rng, 1234));
    }

    #[test]
    fn sanitized_clamps_known_fields_and_replaces_non_finite() {
        let p = MembraneParams {
            decay: 5.0,
            strike_radius: -1.0,
            strike_azimuth: f32::NAN,
            tension_glide: f32::INFINITY,
            snare_wire: 2.0,
            shell_mix: f32::NEG_INFINITY,
            shell_depth: 1.0e9,
            shell_reflect: -3.0,
            air_cavity: 0.5,
            beater_hardness: f32::NAN,
            rim_asymmetry: 1.0e30,
            sympathetic_gain: 0.5,
        };
        let s = p.sanitized();
        assert!((0.0_f32..=1.0_f32).contains(&s.decay));
        assert!((0.0_f32..=0.95_f32).contains(&s.strike_radius));
        assert!((0.0_f32..=1.0_f32).contains(&s.strike_azimuth));
        assert!(s.tension_glide.is_finite());
        assert!(s.snare_wire.is_finite());
        assert!(s.shell_mix.is_finite());
        assert!(s.shell_depth.is_finite());
        assert!(s.shell_reflect.is_finite());
        assert!(s.air_cavity.is_finite());
        assert!(s.beater_hardness.is_finite());
        assert!(s.rim_asymmetry.is_finite());
        assert!(s.sympathetic_gain.is_finite());
    }

    #[test]
    fn preset_labels_and_params_are_finite() {
        for preset in MembranePreset::ALL {
            assert!(!preset.label().is_empty());
            let p = preset.params();
            assert!(p.decay.is_finite());
            assert!(p.strike_radius.is_finite());
            assert!(p.strike_azimuth.is_finite());
            assert!(p.tension_glide.is_finite());
            assert!(p.snare_wire.is_finite());
            assert!(p.shell_mix.is_finite());
            assert!(p.shell_depth.is_finite());
            assert!(p.shell_reflect.is_finite());
            assert!(p.air_cavity.is_finite());
            assert!(p.beater_hardness.is_finite());
            assert!(p.rim_asymmetry.is_finite());
            assert!(p.sympathetic_gain.is_finite());
        }
    }

    #[test]
    fn compact_voice_is_silent_when_inactive_and_no_trigger() {
        let mut voice = CompactMembraneVoice::default();
        let mut rng = 7u32;
        let p = MembraneParams::default();
        assert_eq!(voice.step(100.0, 48_000.0, None, &p, &mut rng), 0.0);
        assert!(!voice.active);
    }

    #[test]
    fn compact_voice_trigger_produces_finite_output_and_resets_to_silence() {
        let mut voice = CompactMembraneVoice::default();
        let mut rng = 42u32;
        let p = MembraneParams::default();
        let out = voice.step(100.0, 48_000.0, Some(1.0), &p, &mut rng);
        assert!(out.is_finite());
        for _ in 0..2000 {
            let _ = voice.step(100.0, 48_000.0, None, &p, &mut rng);
        }
        voice.reset();
        assert!(!voice.active);
        assert_eq!(voice.step(100.0, 48_000.0, None, &p, &mut rng), 0.0);
    }

    #[test]
    fn compact_voice_is_deterministic_for_same_inputs() {
        let mut a = CompactMembraneVoice::default();
        let mut b = CompactMembraneVoice::default();
        let mut rng_a = 99u32;
        let mut rng_b = 99u32;
        let p = MembraneParams::default();
        for i in 0..500 {
            let trigger = if i == 0 { Some(0.9) } else { None };
            let oa = a.step(80.0, 48_000.0, trigger, &p, &mut rng_a);
            let ob = b.step(80.0, 48_000.0, trigger, &p, &mut rng_b);
            assert_eq!(oa, ob);
        }
    }

    #[test]
    fn compact_voice_handles_invalid_sample_rates_without_nan() {
        let mut voice = CompactMembraneVoice::default();
        let mut rng = 5u32;
        let p = MembraneParams::default();
        for sr in [0.0_f32, -1.0_f32, f32::NAN, f32::INFINITY, 1.0e12_f32, 1.0_f32] {
            let out = voice.step(100.0, sr, Some(1.0), &p, &mut rng);
            assert!(out.is_finite(), "sample rate {sr} gave non-finite output");
            voice.reset();
        }
    }

    #[test]
    fn full_voice_is_silent_when_inactive_and_no_trigger() {
        let mut voice = MembraneVoice::default();
        let p = MembraneParams::default();
        assert_eq!(voice.step_stereo(100.0, 48_000.0, None, 0.0, &p), [0.0; 2]);
    }

    #[test]
    fn full_voice_trigger_produces_finite_output_and_resets_to_silence() {
        let mut voice = MembraneVoice::default();
        let p = MembraneParams::default();
        let out = voice.step_stereo(100.0, 48_000.0, Some(1.0), 0.0, &p);
        assert!(out[0].is_finite() && out[1].is_finite());
        voice.reset();
        assert!(!voice.active);
        assert_eq!(voice.step_stereo(100.0, 48_000.0, None, 0.0, &p), [0.0; 2]);
    }

    #[test]
    fn full_voice_is_deterministic_for_same_inputs() {
        let mut a = MembraneVoice::default();
        let mut b = MembraneVoice::default();
        let p = MembraneParams::default();
        for i in 0..500 {
            let trigger = if i == 0 { Some(0.9) } else { None };
            let oa = a.step_stereo(80.0, 48_000.0, trigger, 0.0, &p);
            let ob = b.step_stereo(80.0, 48_000.0, trigger, 0.0, &p);
            assert_eq!(oa, ob);
        }
    }

    #[test]
    fn full_voice_handles_non_finite_ext_excite_without_nan() {
        let mut voice = MembraneVoice::default();
        let p = MembraneParams::default();
        for excite in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let out = voice.step_stereo(100.0, 48_000.0, None, excite, &p);
            assert!(out[0].is_finite() && out[1].is_finite(), "excite {excite} gave non-finite output");
            voice.reset();
        }
    }
}
