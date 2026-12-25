use bytemuck::{Pod, Zeroable};
use leviathan_core::CvFrame;

pub mod visual_control;
pub mod light;
pub mod veins;
pub use veins::half_floats;
pub mod optical;
pub mod render_graph;
pub mod sources;
pub mod spectra;
pub use spectra::{SpectraImage, SPECTRA_HEIGHT, SPECTRA_WIDTH, SPECTRUM_BANDS};

/// Maximum accepted custom `.wgsl` shader source size (`256 KiB`).
pub const MAX_CUSTOM_WGSL_BYTES: usize = 256 * 1024;

/// Width in texels of the `@group(1) @binding(0)` real-time audio texture (`audio_tex`).
pub const AUDIO_TEX_WIDTH: u32 = 256;
/// Height in texels of `audio_tex` (Row `0` = L/R/Mono waveform, Row `1` = 4-band spectrum).
pub const AUDIO_TEX_HEIGHT: u32 = 2;
/// Total byte length of one `256x2` `Rgba8Unorm` `audio_tex` upload (`2,048` bytes).
pub const AUDIO_TEX_BYTES: usize = (AUDIO_TEX_WIDTH as usize) * (AUDIO_TEX_HEIGHT as usize) * 4;

/// Lock-free `Copy` snapshot of 256 decimated stereo waveform samples and 4 smoothed band envelopes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AudioScopeSnapshot {
    /// Geometry, two strike histories and pickup state from the audio clock.
    pub helix: [[f32; 4]; 4],
    /// Packed blade angles and four strike lights from the same audio sample.
    pub kinetic: [[u32; 4]; 17],
    /// Left waveform mapped `[-1.0, +1.0] -> [0, 255]` (`128` = `0.0` silence).
    pub wave_l: [u8; 256],
    /// Right waveform mapped `[-1.0, +1.0] -> [0, 255]` (`128` = `0.0` silence).
    pub wave_r: [u8; 256],
    /// Smoothed `[sub, low_mid, high_mid, air]` energy envelopes in `[0.0, 1.0]`.
    pub bands: [f32; 4],
    /// Prism modal energy and three signed displacements per string.
    pub prism: [[f32; 4]; 7],
    /// Shield's points read and heard, step (64 while listening) and count heard, flawed
    /// line or 99, and part of the step as `f32` bits.
    pub shield: [u32; 4],
    /// Left, right and mid levels and mid's falling peak in 512 bands from 20 Hz to 20 kHz,
    /// mapped from -100..0 dBFS to 0..65535. See [`spectra`].
    pub spectrum: [[u16; 4]; SPECTRUM_BANDS],
    /// Left and right of a triggered 512-point trace, `spectra::TRACE_SCALE` per unit.
    pub trace: [[i16; 2]; SPECTRUM_BANDS],
}

impl AudioScopeSnapshot {
    pub fn kinetic_bytes(&self) -> &[u8] {
        bytemuck::bytes_of(&self.kinetic)
    }
    pub fn helix_bytes(&self) -> &[u8] {
        bytemuck::bytes_of(&self.helix)
    }
}

impl Default for AudioScopeSnapshot {
    fn default() -> Self {
        Self {
            helix: [[0.; 4]; 4],
            kinetic: [[0; 4]; 17],
            wave_l: [128; 256],
            wave_r: [128; 256],
            bands: [0.0; 4],
            prism: [[0.; 4]; 7],
            shield: [0, 64, 99, 0],
            spectrum: [[0; 4]; SPECTRUM_BANDS],
            trace: [[0; 2]; SPECTRUM_BANDS],
        }
    }
}

impl AudioScopeSnapshot {
    pub fn prism_bytes(&self) -> &[u8] {
        bytemuck::bytes_of(&self.prism)
    }
    /// Follows `prism_bytes` in the audio uniform buffer.
    pub fn shield_bytes(&self) -> &[u8] {
        bytemuck::bytes_of(&self.shield)
    }

    /// Packs this snapshot into a `256x2` `Rgba8Unorm` buffer (`2,048` bytes) for `audio_tex`.
    ///
    /// - Row `0` (`uv.y = 0.25`): `.r` = L wave, `.g` = R wave, `.b` = Mono wave, `.a` = `255`.
    /// - Row `1` (`uv.y = 0.75`): `.r` = 256-bin interpolated spectrum curve (`sub..air`),
    ///   `.g` = `sub` (`< 120 Hz`), `.b` = `low_mid` (`120..700 Hz`), `.a` = high/air (`> 700 Hz`).
    pub fn pack_rgba8(&self, out: &mut [u8; AUDIO_TEX_BYTES]) {
        for x in 0..256 {
            let l = self.wave_l[x];
            let r = self.wave_r[x];
            let mono = ((u16::from(l) + u16::from(r)) / 2) as u8;
            let row0 = x * 4;
            out[row0] = l;
            out[row0 + 1] = r;
            out[row0 + 2] = mono;
            out[row0 + 3] = 255;
        }

        let b = [
            sanitize_unit(self.bands[0]),
            sanitize_unit(self.bands[1]),
            sanitize_unit(self.bands[2]),
            sanitize_unit(self.bands[3]),
        ];
        let b_sub = unit_to_u8(b[0]);
        let b_low = unit_to_u8(b[1]);
        let b_high = unit_to_u8(0.5 * (b[2] + b[3]));

        for x in 0..256 {
            let pos = (x as f32 / 255.0) * 3.0;
            let seg = (pos as usize).min(2);
            let frac = pos - seg as f32;
            let interp = b[seg] + (b[seg + 1] - b[seg]) * frac;
            let row1 = 1024 + x * 4;
            out[row1] = unit_to_u8(interp);
            out[row1 + 1] = b_sub;
            out[row1 + 2] = b_low;
            out[row1 + 3] = b_high;
        }
    }
}

/// Optional 32-byte block-rate audio analysis uniform block bound at `@group(1) @binding(1)`.
///
/// Keeps the 64-byte `VisualUniforms` (`@group(0) @binding(0)`) frozen. When the
/// project's `audio_reactive` toggle is off, `reactive == 0.0` and all analysis
/// fields stay zero.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct AudioUniforms {
    pub level: f32,
    pub low: f32,
    pub mid: f32,
    pub high: f32,
    pub onset: f32,
    pub reactive: f32,
    pub _pad: [f32; 2],
}

const _: () = assert!(core::mem::size_of::<AudioUniforms>() == 32);

impl AudioUniforms {
    pub fn from_analysis(
        level: f32,
        low: f32,
        mid: f32,
        high: f32,
        onset: f32,
        reactive: bool,
    ) -> Self {
        if !reactive {
            return Self::default();
        }
        Self {
            level: sanitize_unit(level),
            low: sanitize_unit(low),
            mid: sanitize_unit(mid),
            high: sanitize_unit(high),
            onset: sanitize_unit(onset),
            reactive: 1.0,
            _pad: [0.0; 2],
        }
    }

    pub fn as_bytes(&self) -> &[u8] {
        bytemuck::bytes_of(self)
    }
}

#[inline]
fn sanitize_unit(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

#[inline]
fn unit_to_u8(v: f32) -> u8 {
    (sanitize_unit(v) * 255.0).round() as u8
}

#[inline]
fn sample_to_u8(s: f32) -> u8 {
    let clean = if s.is_finite() {
        s.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    ((clean * 0.5 + 0.5) * 255.0).round() as u8
}

#[inline]
fn one_pole_coeff(cutoff_hz: f32, sample_rate: f32) -> f32 {
    let sr = sample_rate.max(8_000.0);
    let x = -core::f32::consts::TAU * cutoff_hz / sr;
    (1.0 - x.exp()).clamp(0.0005, 0.99)
}

/// Zero-allocation real-time stereo waveform decimator and stereo 4-band crossover envelope follower.
pub struct AudioScopeTap {
    pub helix: [[f32; 4]; 4],
    ring_l: [u8; 256],
    ring_r: [u8; 256],
    write_pos: usize,
    acc_l: f32,
    acc_r: f32,
    decim_count: u8,
    a_sub: f32,
    a_low: f32,
    a_mid: f32,
    attack: f32,
    release: f32,
    lp_sub: [f32; 2],
    lp_low: [f32; 2],
    lp_mid: [f32; 2],
    bands: [f32; 4],
}

impl AudioScopeTap {
    pub fn new(sample_rate: f32) -> Self {
        let sr = if sample_rate.is_finite() && sample_rate > 0.0 {
            sample_rate
        } else {
            48_000.0
        };
        let attack = (1.0 - (-1.0 / (sr * 0.004)).exp()).clamp(0.001, 0.5);
        let release = (1.0 - (-1.0 / (sr * 0.075)).exp()).clamp(0.0001, 0.1);
        Self {
            helix: [[0.; 4]; 4],
            ring_l: [128; 256],
            ring_r: [128; 256],
            write_pos: 0,
            acc_l: 0.0,
            acc_r: 0.0,
            decim_count: 0,
            a_sub: one_pole_coeff(120.0, sr),
            a_low: one_pole_coeff(700.0, sr),
            a_mid: one_pole_coeff(3_500.0, sr),
            attack,
            release,
            lp_sub: [0.0; 2],
            lp_low: [0.0; 2],
            lp_mid: [0.0; 2],
            bands: [0.0; 4],
        }
    }

    #[inline]
    pub fn push_stereo(&mut self, left: f32, right: f32) {
        let l = if left.is_finite() {
            left.clamp(-2.0, 2.0)
        } else {
            0.0
        };
        let r = if right.is_finite() {
            right.clamp(-2.0, 2.0)
        } else {
            0.0
        };

        self.acc_l += l;
        self.acc_r += r;
        self.decim_count += 1;
        if self.decim_count >= 4 {
            self.ring_l[self.write_pos] = sample_to_u8(self.acc_l * 0.25);
            self.ring_r[self.write_pos] = sample_to_u8(self.acc_r * 0.25);
            self.write_pos = (self.write_pos + 1) & 255;
            self.acc_l = 0.0;
            self.acc_r = 0.0;
            self.decim_count = 0;
        }

        let ch = [l, r];
        for c in 0..2 {
            self.lp_sub[c] += self.a_sub * (ch[c] - self.lp_sub[c]);
            self.lp_low[c] += self.a_low * (ch[c] - self.lp_low[c]);
            self.lp_mid[c] += self.a_mid * (ch[c] - self.lp_mid[c]);
        }

        let sub_mag = 0.5 * (self.lp_sub[0].abs() + self.lp_sub[1].abs());
        let low_mag = 0.5
            * ((self.lp_low[0] - self.lp_sub[0]).abs()
                + (self.lp_low[1] - self.lp_sub[1]).abs());
        let mid_mag = 0.5
            * ((self.lp_mid[0] - self.lp_low[0]).abs()
                + (self.lp_mid[1] - self.lp_low[1]).abs());
        let air_mag = 0.5 * ((ch[0] - self.lp_mid[0]).abs() + (ch[1] - self.lp_mid[1]).abs());

        let split = [
            sub_mag * 1.8,
            low_mag * 2.2,
            mid_mag * 2.4,
            air_mag * 2.6,
        ];

        for (env, &level) in self.bands.iter_mut().zip(&split) {
            let target = level.min(1.0);
            let coeff = if target > *env {
                self.attack
            } else {
                self.release
            };
            *env += coeff * (target - *env);
        }
    }

    pub fn snapshot(&self) -> AudioScopeSnapshot {
        self.with_prism([[0.; 4]; 7])
    }

    pub fn with_prism(&self, prism: [[f32; 4]; 7]) -> AudioScopeSnapshot {
        let mut wave_l = [128u8; 256];
        let mut wave_r = [128u8; 256];
        for i in 0..256 {
            let src = (self.write_pos + i) & 255;
            wave_l[i] = self.ring_l[src];
            wave_r[i] = self.ring_r[src];
        }
        AudioScopeSnapshot {
            helix: self.helix,
            kinetic: [[0; 4]; 17],
            wave_l,
            wave_r,
            bands: self.bands,
            prism,
            ..AudioScopeSnapshot::default()
        }
    }
}

/// 16-byte aligned uniform block shared directly with WGSL shaders (`64` bytes total).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct VisualUniforms {
    pub beat: f32,
    pub z_norm: f32,
    pub roll_rad: f32,
    pub feedback_norm: f32,
    pub gate_energy: [f32; 4],
    pub pitch_norm: [f32; 4],
    pub byte_mask: u32,
    pub frame_index: u32,
    pub width: f32,
    pub height: f32,
}

const _: () = assert!(core::mem::size_of::<VisualUniforms>() == 64);
const _: () = assert!(core::mem::size_of::<VisualUniforms>() % 16 == 0);

impl VisualUniforms {
    pub fn from_cv(cv: &CvFrame, frame_index: u32, width: u32, height: u32) -> Self {
        let v_scale = 1.0 / 10.0;
        let mut mask = 0u32;
        for b in 0..8 {
            if cv.bytebus_v[b] > 5.0 {
                mask |= 1 << b;
            }
        }
        let mut uniforms = Self {
            beat: cv.beat as f32,
            z_norm: (cv.z_v * v_scale).clamp(0.0, 1.0),
            roll_rad: (cv.roll_v / 5.0) * core::f32::consts::PI,
            feedback_norm: (cv.feedback_v * v_scale).clamp(0.0, 0.98),
            gate_energy: [
                (cv.gate_v[0] * v_scale).clamp(0.0, 1.0),
                (cv.gate_v[1] * v_scale).clamp(0.0, 1.0),
                (cv.gate_v[2] * v_scale).clamp(0.0, 1.0),
                (cv.gate_v[3] * v_scale).clamp(0.0, 1.0),
            ],
            pitch_norm: [
                cv.pitch_v[0],
                cv.pitch_v[1],
                cv.pitch_v[2],
                cv.pitch_v[3],
            ],
            byte_mask: mask,
            frame_index,
            width: width.max(1) as f32,
            height: height.max(1) as f32,
        };
        visual_control::apply(&mut uniforms, &cv.controls);
        uniforms
    }

    #[inline]
    pub fn as_bytes(&self) -> &[u8] {
        bytemuck::bytes_of(self)
    }
}

/// WGSL fullscreen triangle + ping-pong reactive Möbius/PDE feedback fragment shader compiled via `wgpu`/`naga`.
pub const FEEDBACK_SHADER_WGSL: &str = r#"
struct VisualUniforms {
    beat: f32,
    z_norm: f32,
    roll_rad: f32,
    feedback_norm: f32,
    gate_energy: vec4<f32>,
    pitch_norm: vec4<f32>,
    byte_mask: u32,
    frame_index: u32,
    width: f32,
    height: f32,
};

struct AudioUniforms {
    level: f32,
    low: f32,
    mid: f32,
    high: f32,
    onset: f32,
    reactive: f32,
    _pad0: f32,
    _pad1: f32,
};

@group(0) @binding(0)
var<uniform> u: VisualUniforms;
@group(0) @binding(1)
var prev_tex: texture_2d<f32>;
@group(0) @binding(2)
var prev_sampler: sampler;
@group(1) @binding(0)
var audio_tex: texture_2d<f32>;
@group(1) @binding(1)
var<uniform> audio: AudioUniforms;

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VertexOut {
    var out: VertexOut;
    let x = f32((idx << 1u) & 2u);
    let y = f32(idx & 2u);
    out.pos = vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
    out.uv = vec2<f32>(x, y);
    return out;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let aspect = u.width / max(u.height, 1.0);
    let p0 = (in.uv * 2.0 - vec2<f32>(1.0, 1.0)) * vec2<f32>(aspect, 1.0);
    let c = cos(u.roll_rad);
    let s = sin(u.roll_rad);
    let zoom = 1.5 - 0.8 * u.z_norm;
    let p = vec2<f32>(p0.x * c - p0.y * s, p0.x * s + p0.y * c) * zoom;
    let r = length(p);
    let a = atan2(p.y, p.x);

    let wave_sample = textureSample(audio_tex, prev_sampler, vec2<f32>(in.uv.x, 0.25));
    let spec_sample = textureSample(audio_tex, prev_sampler, vec2<f32>(in.uv.x, 0.75));
    let mono_wave = (wave_sample.b - 0.5) * 2.0;
    let trace_dist = abs((in.uv.y - 0.5) + mono_wave * 0.28);
    let scope_line = smoothstep(0.018, 0.003, trace_dist) * (0.35 + 0.65 * spec_sample.g);

    let ring = sin(10.0 * r - u.beat * 6.2831853 + 3.0 * sin(4.0 * a));
    let grid = cos(p.x * (6.0 + 8.0 * u.gate_energy.y)) * cos(p.y * (6.0 + 8.0 * u.gate_energy.z));
    let byte_pulse = f32(u.byte_mask & 255u) / 255.0;
    let react = clamp(audio.reactive, 0.0, 1.0);
    let kick = max(u.gate_energy.x, max(spec_sample.g * 0.85, audio.low * react));
    let react_rgb = vec3<f32>(
        audio.low * 0.24 + audio.onset * 0.22,
        audio.mid * 0.22 + audio.level * 0.10,
        audio.high * 0.26,
    ) * react;
    let excite = vec3<f32>(
        0.08 + 0.55 * max(ring, 0.0) + 0.35 * kick + 0.25 * scope_line,
        0.10 + 0.45 * abs(grid) + 0.18 * byte_pulse + 0.55 * scope_line,
        0.16 + 0.65 * max(-ring, 0.0) + 0.25 * u.gate_energy.w + 0.35 * spec_sample.a + 0.40 * scope_line
    ) + react_rgb;

    let fb_rot = 0.035 * sin(u.roll_rad) + 0.015 * (u.pitch_norm.x * 0.2);
    let fc = cos(fb_rot);
    let fs = sin(fb_rot);
    let centered = in.uv - vec2<f32>(0.5, 0.5);
    let warped = vec2<f32>(centered.x * fc - centered.y * fs, centered.x * fs + centered.y * fc)
        * (0.985 - 0.04 * kick)
        + vec2<f32>(0.5, 0.5);
    let prev_col = textureSample(prev_tex, prev_sampler, warped).rgb;
    let shifted = vec3<f32>(prev_col.y, prev_col.z, prev_col.x);

    let fb = clamp(u.feedback_norm, 0.0, 0.94);
    let mixed = excite * (1.0 - fb) + shifted * (fb * 0.22) + prev_col * (fb * 0.78);
    return vec4<f32>(clamp(mixed, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
"#;

/// Built-in Chladni / Fischinger / HydraPy A/V ping-pong feedback WGSL shader.
/// Audio waveform + 4-band spectrum (`audio_tex`) and ByteBus (`u.byte_mask`) drive
/// dual standing-wave Chladni eigenmodes `(m, n)` with optical feedback advection.
/// `CHLADNI_SWAY` scales the automatic rotation; see [`chladni_feedback_shader`].
pub const CHLADNI_FEEDBACK_SHADER_WGSL: &str = r#"
// Scales the plate's automatic rotation: the rock with the beat, the turn with the
// ByteBus high nibble and the swirl of the feedback trail. The Roll lane still applies.
const CHLADNI_SWAY: f32 = 1.0;

struct VisualUniforms {
    beat: f32,
    z_norm: f32,
    roll_rad: f32,
    feedback_norm: f32,
    gate_energy: vec4<f32>,
    pitch_norm: vec4<f32>,
    byte_mask: u32,
    frame_index: u32,
    width: f32,
    height: f32,
};

struct AudioUniforms {
    level: f32,
    low: f32,
    mid: f32,
    high: f32,
    onset: f32,
    reactive: f32,
    _pad0: f32,
    _pad1: f32,
};

@group(0) @binding(0)
var<uniform> u: VisualUniforms;
@group(0) @binding(1)
var prev_tex: texture_2d<f32>;
@group(0) @binding(2)
var prev_sampler: sampler;
@group(1) @binding(0)
var audio_tex: texture_2d<f32>;
@group(1) @binding(1)
var<uniform> audio: AudioUniforms;

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VertexOut {
    var out: VertexOut;
    let x = f32((idx << 1u) & 2u);
    let y = f32(idx & 2u);
    out.pos = vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
    out.uv = vec2<f32>(x, y);
    return out;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let pi = 3.14159265;
    let aspect = u.width / max(u.height, 1.0);
    let p0 = (in.uv * 2.0 - vec2<f32>(1.0, 1.0)) * vec2<f32>(aspect, 1.0);

    let wave_x = textureSample(audio_tex, prev_sampler, vec2<f32>(in.uv.x, 0.25));
    let wave_y = textureSample(audio_tex, prev_sampler, vec2<f32>(in.uv.y, 0.25));
    let spec = textureSample(audio_tex, prev_sampler, vec2<f32>(in.uv.x, 0.75));
    let wl = (wave_x.r - 0.5) * 2.0;
    let wr = (wave_y.g - 0.5) * 2.0;

    let byte_lo = f32(u.byte_mask & 15u) / 15.0;
    let byte_hi = f32((u.byte_mask >> 4u) & 15u) / 15.0;

    let rot = u.roll_rad + CHLADNI_SWAY * 0.18 * sin(u.beat * 1.5707963)
        + CHLADNI_SWAY * 0.35 * (byte_hi - 0.5);
    let c = cos(rot);
    let s = sin(rot);
    let zoom = 1.22 - 0.45 * u.z_norm + 0.14 * spec.g;
    let p = vec2<f32>(p0.x * c - p0.y * s, p0.x * s + p0.y * c) * zoom;

    // Dual A/V Chladni standing-wave mode numbers (m, n) modulated by pitch, audio, & ByteBus
    let m = 2.0 + 4.0 * byte_lo + 1.8 * spec.g + 0.5 * u.pitch_norm.x;
    let n = 3.0 + 5.0 * byte_hi + 2.2 * spec.b + 0.5 * u.pitch_norm.y;
    let phi_a = u.beat * 1.5707963 + wl * 0.65;
    let phi_b = u.beat * 1.0471975 + wr * 0.65;

    let chladni = cos(m * pi * p.x + phi_a) * cos(n * pi * p.y + phi_b)
                - cos(n * pi * p.x + phi_b) * cos(m * pi * p.y + phi_a);

    // Polar interference ring (HydraPy spatial grating blend)
    let r = length(p);
    let ang = atan2(p.y, p.x);
    let polar = cos((m + 1.0) * pi * r - phi_a) * cos(floor(n) * ang + phi_b);
    let field = mix(chladni * 0.5, polar, 0.28 + 0.25 * u.gate_energy.y);

    // Razor-sharp glowing sand lines along nodal zeros (field ~= 0) over obsidian plate
    let sand = exp(-34.0 * field * field);
    let halo = exp(-6.5 * field * field);

    // Subtle stereo optical trace crossing the Chladni plate
    let trace_d = abs((in.uv.y - 0.5) + wl * 0.26);
    let trace = smoothstep(0.011, 0.002, trace_d) * (0.22 + 0.68 * spec.a);

    let excite = vec3<f32>(
        0.02 + 0.92 * sand * (0.72 + 0.28 * spec.g) + 0.16 * halo * u.gate_energy.x + 0.18 * trace,
        0.03 + 0.72 * sand * (0.65 + 0.35 * spec.b) + 0.28 * halo * (0.35 + 0.65 * byte_lo) + 0.55 * trace,
        0.05 + 0.38 * sand + 0.42 * halo * (0.35 + 0.65 * spec.a) + 0.38 * trace
    );

    // TouchDesigner-style optical feedback warp advected by the Chladni gradient
    let warp_a = CHLADNI_SWAY * 0.022 * sin(u.beat * 0.785398) + 0.018 * field;
    let wc = cos(warp_a);
    let ws = sin(warp_a);
    let cen = in.uv - vec2<f32>(0.5, 0.5);
    let adv_uv = vec2<f32>(cen.x * wc - cen.y * ws, cen.x * ws + cen.y * wc)
        * (0.986 - 0.028 * spec.g)
        + vec2<f32>(0.5, 0.5);
    let prev_rgb = textureSample(prev_tex, prev_sampler, adv_uv).rgb;
    let prism = vec3<f32>(prev_rgb.r * 0.84, prev_rgb.g * 0.87, prev_rgb.b * 0.93);

    let fb = clamp(max(u.feedback_norm, 0.38), 0.0, 0.88);
    let out_rgb = mix(excite, prism, fb * 0.68) + sand * vec3<f32>(0.22, 0.14, 0.02);
    return vec4<f32>(clamp(out_rgb, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
"#;

/// The Chladni pass with its automatic rotation scaled by `sway`: 1.0 is the built-in
/// shader exactly, 0.0 holds the plate still apart from the Roll lane. Viewers who are
/// prone to motion sickness react to a whole frame that rocks and turns.
pub fn chladni_feedback_shader(sway: f32) -> String {
    let sway = if sway.is_finite() { sway.clamp(0.0, 2.0) } else { 1.0 };
    CHLADNI_FEEDBACK_SHADER_WGSL.replacen(
        "const CHLADNI_SWAY: f32 = 1.0;",
        &format!("const CHLADNI_SWAY: f32 = {sway:?};"),
        1,
    )
}

/// Built-in 3D Subterranean Aquifer & Bioluminescent Pulsar Bee-Swarm WGSL shader (`aquifer_swarm_3d.wgsl`).
pub const AQUIFER_SWARM_SHADER_WGSL: &str = r#"
struct VisualUniforms {
    beat: f32,
    z_norm: f32,
    roll_rad: f32,
    feedback_norm: f32,
    gate_energy: vec4<f32>,
    pitch_norm: vec4<f32>,
    byte_mask: u32,
    frame_index: u32,
    width: f32,
    height: f32,
};

struct AudioUniforms {
    level: f32,
    low: f32,
    mid: f32,
    high: f32,
    onset: f32,
    reactive: f32,
    _pad0: f32,
    _pad1: f32,
};

@group(0) @binding(0)
var<uniform> u: VisualUniforms;
@group(0) @binding(1)
var prev_tex: texture_2d<f32>;
@group(0) @binding(2)
var prev_sampler: sampler;
@group(1) @binding(0)
var audio_tex: texture_2d<f32>;
@group(1) @binding(1)
var<uniform> audio: AudioUniforms;

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VertexOut {
    var out: VertexOut;
    let x = f32((idx << 1u) & 2u);
    let y = f32(idx & 2u);
    out.pos = vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
    out.uv = vec2<f32>(x, y);
    return out;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let aspect = u.width / max(u.height, 1.0);
    let scr = (in.uv * 2.0 - vec2<f32>(1.0, 1.0)) * vec2<f32>(aspect, 1.0);

    let wave_s = textureSample(audio_tex, prev_sampler, vec2<f32>(in.uv.x, 0.25));
    let spec_s = textureSample(audio_tex, prev_sampler, vec2<f32>(in.uv.x, 0.75));
    let wl = (wave_s.r - 0.5) * 2.0;
    let wr = (wave_s.g - 0.5) * 2.0;

    let cam_yaw = u.beat * 0.22 + u.roll_rad * 0.5;
    let cy = cos(cam_yaw);
    let sy = sin(cam_yaw);
    let cam_dist = 2.35 - 0.55 * u.z_norm;

    // Cylindrical subterranean cistern water-caustic floor & vaulted ceiling rings
    let r2d = length(scr);
    let cistern_ring = exp(-18.0 * abs(r2d - 0.88)) * 0.35;
    let caustic = sin(16.0 * r2d - u.beat * 3.14159 + 2.5 * sin(5.0 * atan2(scr.y, scr.x)))
                * (0.15 + 0.45 * spec_s.g);
    var col = vec3<f32>(0.02, 0.04, 0.07)
            + max(caustic, 0.0) * vec3<f32>(0.04, 0.14, 0.20)
            + cistern_ring * vec3<f32>(0.16, 0.32, 0.42);

    // Project Left and Right Binaural Hydrophone Probes in 3D
    let pl_3d = vec3<f32>(-0.46 * cy, -0.05 + wl * 0.08, -0.46 * sy);
    let pr_3d = vec3<f32>( 0.46 * cy, -0.05 + wr * 0.08,  0.46 * sy);
    let pl_scr = pl_3d.xy / (cam_dist + pl_3d.z);
    let pr_scr = pr_3d.xy / (cam_dist + pr_3d.z);
    let dl_p = length(scr - pl_scr * 1.85);
    let dr_p = length(scr - pr_scr * 1.85);
    col += exp(-42.0 * dl_p) * vec3<f32>(0.15, 0.78, 0.92) * (0.55 + 0.65 * abs(wl));
    col += exp(-42.0 * dr_p) * vec3<f32>(0.92, 0.48, 0.24) * (0.55 + 0.65 * abs(wr));

    // Project 20 3D Pitched Pulsar Bees orbiting inside the aquifer
    var swarm_glow = vec3<f32>(0.0);
    let t = u.beat * 1.35;
    for (var i: u32 = 0u; i < 20u; i = i + 1u) {
        let fi = f32(i);
        let oct_active = f32((u.byte_mask >> (i & 7u)) & 1u);
        let a1 = t * (0.55 + 0.037 * fi) + fi * 2.39996;
        let a2 = t * (0.41 + 0.029 * fi) + fi * 1.61803;
        let rad = 0.58 + 0.24 * sin(a2 * 0.7) + 0.12 * spec_s.b;
        let bx = rad * cos(a1);
        let bz = rad * sin(a1);
        let by = 0.48 * sin(a2) + 0.10 * wl * sin(fi);

        let rx = bx * cy - bz * sy;
        let rz = bx * sy + bz * cy;
        let z_depth = max(cam_dist + rz, 0.6);
        let b_scr = vec2<f32>(rx, by) * (1.85 / z_depth);
        let d = length(scr - b_scr);
        let pulse = 0.65 + 0.35 * sin(t * 6.0 + fi * 1.9) + 0.45 * oct_active;
        let spark = exp(-95.0 * d * z_depth * 0.45) * pulse / (z_depth * 0.55);
        let bee_tint = mix(vec3<f32>(0.98, 0.78, 0.26), vec3<f32>(0.28, 0.95, 0.82), fract(fi * 0.381966));
        swarm_glow += spark * bee_tint;
    }
    col += swarm_glow * (0.52 + 0.55 * spec_s.b + 0.35 * spec_s.a);

    // Underwater caustic trail advection from previous ping-pong frame
    let flow = vec2<f32>(
        0.004 * sin(in.uv.y * 12.0 + u.beat * 1.5),
        0.004 * cos(in.uv.x * 12.0 - u.beat * 1.3)
    );
    let trail_uv = (in.uv - vec2<f32>(0.5, 0.5)) * 0.992 + vec2<f32>(0.5, 0.5) + flow;
    let prev_rgb = textureSample(prev_tex, prev_sampler, trail_uv).rgb;
    let fb = clamp(max(u.feedback_norm, 0.58), 0.0, 0.90);
    let out_rgb = max(col, prev_rgb * (fb * 0.86));
    return vec4<f32>(clamp(out_rgb, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
"#;

/// Documented starter `.wgsl` shader template exported by `"Export Starter .wgsl"` for live-coding.
pub const STARTER_SHADER_TEMPLATE_WGSL: &str = r#"// Leviathan Custom Ping-Pong Feedback Shader Starter (.wgsl)
// BSD-3-Clause — Edit `fs_main` while Leviathan watches this file to live-reload!
//
// `@group(0)` ABI contract (64-byte VisualUniforms + ping-pong previous frame):
//   - u.beat          : continuous musical beat phase
//   - u.z_norm        : normalized Z automation [0.0 .. 1.0]
//   - u.roll_rad      : roll automation angle in radians [-pi .. +pi]
//   - u.feedback_norm : feedback mix amount [0.0 .. 0.98]
//   - u.gate_energy   : per-bank gate envelopes (x=B0, y=B1, z=B2, w=B3) [0.0 .. 1.0]
//   - u.pitch_norm    : per-bank 1V/oct pitch offsets (x=B0, y=B1, z=B2, w=B3)
//   - u.byte_mask     : 8-bit ByteBus bitmask (0..255)
//   - u.frame_index   : monotonic render frame counter
//   - u.width, height : render target dimensions in pixels
//
// Optional `@group(1) @binding(0)` real-time 256x2 audio texture (`audio_tex`):
//   - uv.y = 0.25 (Row 0): .r = L wave, .g = R wave, .b = Mono wave (0.5 = silence)
//   - uv.y = 0.75 (Row 1): .r = 256-bin spectrum, .g = sub, .b = low-mid, .a = high/air

struct VisualUniforms {
    beat: f32,
    z_norm: f32,
    roll_rad: f32,
    feedback_norm: f32,
    gate_energy: vec4<f32>,
    pitch_norm: vec4<f32>,
    byte_mask: u32,
    frame_index: u32,
    width: f32,
    height: f32,
};

struct AudioUniforms {
    level: f32,
    low: f32,
    mid: f32,
    high: f32,
    onset: f32,
    reactive: f32,
    _pad0: f32,
    _pad1: f32,
};

@group(0) @binding(0)
var<uniform> u: VisualUniforms;
@group(0) @binding(1)
var prev_tex: texture_2d<f32>;
@group(0) @binding(2)
var prev_sampler: sampler;
@group(1) @binding(0)
var audio_tex: texture_2d<f32>;
@group(1) @binding(1)
var<uniform> audio: AudioUniforms;

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VertexOut {
    var out: VertexOut;
    let x = f32((idx << 1u) & 2u);
    let y = f32(idx & 2u);
    out.pos = vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
    out.uv = vec2<f32>(x, y);
    return out;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let aspect = u.width / max(u.height, 1.0);
    let uv_c = (in.uv - vec2<f32>(0.5, 0.5)) * vec2<f32>(aspect, 1.0);
    let c = cos(u.roll_rad);
    let s = sin(u.roll_rad);
    let p = vec2<f32>(uv_c.x * c - uv_c.y * s, uv_c.x * s + uv_c.y * c) * (1.35 - 0.6 * u.z_norm);

    let wave_tex = textureSample(audio_tex, prev_sampler, vec2<f32>(in.uv.x, 0.25));
    let spec_tex = textureSample(audio_tex, prev_sampler, vec2<f32>(in.uv.x, 0.75));
    let scope_y = (wave_tex.b - 0.5) * 0.55;
    let trace = smoothstep(0.016, 0.003, abs((in.uv.y - 0.5) + scope_y));

    let wave = 0.5 + 0.5 * sin(12.0 * length(p) - u.beat * 6.2831853);
    let byte_glow = f32(u.byte_mask & 255u) / 255.0;
    let fg = vec3<f32>(
        0.12 + 0.65 * wave * (0.35 + 0.65 * max(u.gate_energy.x, spec_tex.g)) + 0.35 * trace,
        0.14 + 0.55 * abs(sin(p.x * 8.0)) * (0.3 + 0.7 * u.gate_energy.y) + 0.2 * byte_glow + 0.65 * trace,
        0.20 + 0.60 * abs(cos(p.y * 8.0)) * (0.3 + 0.7 * u.gate_energy.z) + 0.35 * spec_tex.r + 0.45 * trace
    );

    let drift = (in.uv - vec2<f32>(0.5, 0.5)) * (0.988 - 0.03 * u.gate_energy.x) + vec2<f32>(0.5, 0.5);
    let prev_rgb = textureSample(prev_tex, prev_sampler, drift).rgb;
    let fb = clamp(u.feedback_norm, 0.0, 0.94);
    let color = mix(fg, prev_rgb.gbr * 0.25 + prev_rgb * 0.75, fb);
    return vec4<f32>(clamp(color, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
"#;

/// Returns `true` when `name` ends with a case-insensitive `.wgsl` file extension.
pub fn is_wgsl_filename(name: &str) -> bool {
    let trimmed = name.trim();
    match trimmed.rsplit_once('.') {
        Some((_, ext)) => ext.eq_ignore_ascii_case("wgsl"),
        None => false,
    }
}

fn strip_wgsl_comments(src: &str) -> Result<String, String> {
    let mut out = String::with_capacity(src.len());
    let bytes = src.as_bytes();
    let mut i = 0;
    let mut block_depth = 0usize;

    while i < bytes.len() {
        if block_depth > 0 {
            if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                block_depth += 1;
                i += 2;
            } else if i + 1 < bytes.len() && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                block_depth -= 1;
                out.push(' ');
                i += 2;
            } else {
                if bytes[i] == b'\n' {
                    out.push('\n');
                }
                i += 1;
            }
        } else if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            block_depth = 1;
            i += 2;
        } else {
            let ch = src[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }

    if block_depth != 0 {
        return Err("Unterminated /* ... */ block comment in WGSL source".to_string());
    }
    Ok(out)
}

/// Fast pre-flight contract check for custom Leviathan WGSL shaders before GPU compilation.
///
/// Accepts both `T10` `@group(0)`-only shaders and `T13` `@group(0)` + `@group(1)` (`audio_tex`) shaders.
pub fn validate_wgsl_contract(source: &str) -> Result<(), String> {
    if source.trim().is_empty() {
        return Err("WGSL shader source is empty".to_string());
    }
    if source.len() > MAX_CUSTOM_WGSL_BYTES {
        return Err(format!(
            "WGSL shader exceeds max size ({} > {} bytes)",
            source.len(),
            MAX_CUSTOM_WGSL_BYTES
        ));
    }

    let stripped = strip_wgsl_comments(source)?;

    let mut brace_depth = 0i32;
    let mut paren_depth = 0i32;
    for ch in stripped.chars() {
        match ch {
            '{' => brace_depth += 1,
            '}' => {
                brace_depth -= 1;
                if brace_depth < 0 {
                    return Err("Unbalanced '}' in WGSL shader source".to_string());
                }
            }
            '(' => paren_depth += 1,
            ')' => {
                paren_depth -= 1;
                if paren_depth < 0 {
                    return Err("Unbalanced ')' in WGSL shader source".to_string());
                }
            }
            _ => {}
        }
    }
    if brace_depth != 0 {
        return Err("Unclosed '{' in WGSL shader source".to_string());
    }
    if paren_depth != 0 {
        return Err("Unclosed '(' in WGSL shader source".to_string());
    }

    for marker in [
        "@group(0)",
        "@binding(0)",
        "@vertex",
        "fn vs_main",
        "@fragment",
        "fn fs_main",
    ] {
        if !stripped.contains(marker) {
            return Err(format!(
                "WGSL shader missing required Leviathan ABI marker `{marker}`"
            ));
        }
    }

    for bad_group in ["@group(2)", "@group(3)"] {
        if stripped.contains(bad_group) {
            return Err(format!(
                "WGSL shader uses unsupported bind group `{bad_group}` (only @group(0) and optional @group(1) audio_tex are bound)"
            ));
        }
    }

    if stripped.contains("@group(1)") {
        let compact: String = stripped.chars().filter(|c| !c.is_whitespace()).collect();
        let has_g1_b0 = compact.contains("@group(1)@binding(0)");
        let has_g1_b1 = compact.contains("@group(1)@binding(1)");
        let has_g1_b2 = compact.contains("@group(1)@binding(2)");
        if (has_g1_b0 || has_g1_b2) && !stripped.contains("texture_2d<f32>") {
            return Err(
                "WGSL @group(1) @binding(0) `audio_tex` and @binding(2) `audio_spectra` must be declared as `texture_2d<f32>`"
                    .to_string(),
            );
        }
        if !has_g1_b0 && !has_g1_b1 && !has_g1_b2 {
            return Err(
                "WGSL @group(1) only supports @binding(0) `audio_tex`, @binding(1) `AudioUniforms` and @binding(2) `audio_spectra`"
                    .to_string(),
            );
        }
    }

    Ok(())
}

/// Ping-pong RGBA8 software feedback surface for headless fallback & deterministic verification.
pub struct FeedbackSurface {
    pub width: usize,
    pub height: usize,
    front: Vec<u8>,
    back: Vec<u8>,
}

impl FeedbackSurface {
    pub fn new(width: usize, height: usize) -> Self {
        let len = width * height * 4;
        Self {
            width,
            height,
            front: vec![0; len],
            back: vec![0; len],
        }
    }

    pub fn step(&mut self, u: &VisualUniforms) -> &[u8] {
        self.step_with_bus(u, None)
    }

    pub fn clear(&mut self) {
        self.front.fill(0);
        self.back.fill(0);
    }

    /// Current completed frame, without advancing the feedback simulation.
    pub fn pixels(&self) -> &[u8] {
        &self.back
    }

    pub fn step_with_bus(&mut self, u: &VisualUniforms, word: Option<u8>) -> &[u8] {
        let w = self.width.max(1) as f32;
        let h = self.height.max(1) as f32;
        let aspect = w / h;
        let (sin_r, cos_r) = u.roll_rad.sin_cos();
        let zoom = 1.5 - 0.8 * u.z_norm;
        let fb = u.feedback_norm.clamp(0.0, 0.94);
        let byte_glow = word.map_or(0.0, |byte| 0.18 * (f32::from(byte) / 255.0));

        for y in 0..self.height {
            let ny = (y as f32 / h) * 2.0 - 1.0;
            for x in 0..self.width {
                let nx = ((x as f32 / w) * 2.0 - 1.0) * aspect;
                let px = (nx * cos_r - ny * sin_r) * zoom;
                let py = (nx * sin_r + ny * cos_r) * zoom;
                let r = (px * px + py * py).sqrt();
                let a = ny.atan2(nx);

                let ring = (10.0 * r - u.beat * 6.2831853 + 3.0 * (4.0 * a).sin()).sin();
                let grid = (px * (6.0 + 8.0 * u.gate_energy[1])).cos()
                    * (py * (6.0 + 8.0 * u.gate_energy[2])).cos();
                let kick = u.gate_energy[0];

                let r_val = 0.08 + 0.55 * ring.max(0.0) + 0.35 * kick;
                let g_val = 0.10 + 0.45 * grid.abs() + 0.25 * fb + byte_glow;
                let b_val = 0.16 + 0.65 * (-ring).max(0.0) + 0.25 * u.gate_energy[3];

                let idx = (y * self.width + x) * 4;
                let prev_r = self.back[idx] as f32 / 255.0;
                let prev_g = self.back[idx + 1] as f32 / 255.0;
                let prev_b = self.back[idx + 2] as f32 / 255.0;

                let final_r = (r_val * (1.0 - fb) + prev_r * fb).clamp(0.0, 1.0);
                let final_g = (g_val * (1.0 - fb) + prev_g * fb).clamp(0.0, 1.0);
                let final_b = (b_val * (1.0 - fb) + prev_b * fb).clamp(0.0, 1.0);

                self.front[idx] = (final_r * 255.0) as u8;
                self.front[idx + 1] = (final_g * 255.0) as u8;
                self.front[idx + 2] = (final_b * 255.0) as u8;
                self.front[idx + 3] = 255;
            }
        }

        std::mem::swap(&mut self.front, &mut self.back);
        &self.back
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visual_uniforms_byte_layout_and_cv_normalization() {
        let mut cv = CvFrame::default();
        cv.beat = 4.25;
        cv.z_v = 5.0;
        cv.feedback_v = 7.5;
        cv.gate_v = [10.0, 2.5, 0.0, 5.0, 0.0, 0.0, 0.0, 0.0];
        cv.pitch_v = [0.25, -0.5, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        cv.bytebus_v[0] = 6.0;
        cv.bytebus_v[3] = 8.0;

        let u = VisualUniforms::from_cv(&cv, 42, 640, 360);
        assert_eq!(u.beat, 4.25);
        assert!((u.z_norm - 0.5).abs() < 1e-5);
        assert!((u.feedback_norm - 0.75).abs() < 1e-5);
        assert!((u.gate_energy[0] - 1.0).abs() < 1e-5);
        assert_eq!(u.gate_energy, [1.0, 0.25, 0.0, 0.5]);
        assert_eq!(u.pitch_norm, [0.25, -0.5, 1.0, 0.0]);
        assert_eq!(u.byte_mask, 0b0000_1001);
        assert_eq!(u.frame_index, 42);
        assert_eq!(u.width, 640.0);
        assert_eq!(u.height, 360.0);
        assert_eq!(u.as_bytes().len(), 64);
    }

    #[test]
    fn feedback_shader_declares_ping_pong_bindings_and_entry_points() {
        assert!(FEEDBACK_SHADER_WGSL.contains("@group(0) @binding(0)"));
        assert!(FEEDBACK_SHADER_WGSL.contains("@group(0) @binding(1)"));
        assert!(FEEDBACK_SHADER_WGSL.contains("@group(0) @binding(2)"));
        assert!(FEEDBACK_SHADER_WGSL.contains("@group(1) @binding(0)"));
        assert!(FEEDBACK_SHADER_WGSL.contains("fn vs_main"));
        assert!(FEEDBACK_SHADER_WGSL.contains("fn fs_main"));
        assert!(FEEDBACK_SHADER_WGSL.contains("textureSample(prev_tex, prev_sampler"));
    }

    #[test]
    fn software_feedback_surface_ping_pongs_deterministically() {
        let mut surf = FeedbackSurface::new(32, 18);
        let mut cv = CvFrame::default();
        cv.gate_v[0] = 10.0;
        cv.feedback_v = 6.0;
        let u0 = VisualUniforms::from_cv(&cv, 0, 32, 18);
        let frame0 = surf.step(&u0).to_vec();
        assert_eq!(frame0.len(), 32 * 18 * 4);
        assert!(frame0.chunks_exact(4).all(|px| px[3] == 255));

        cv.gate_v[0] = 0.0;
        let u1 = VisualUniforms::from_cv(&cv, 1, 32, 18);
        let frame1 = surf.step(&u1);
        assert_ne!(frame0.as_slice(), frame1);
    }

    #[test]
    fn starter_wgsl_template_and_t10_group0_only_shaders_both_validate() {
        validate_wgsl_contract(FEEDBACK_SHADER_WGSL)
            .expect("built-in feedback shader must satisfy contract");
        validate_wgsl_contract(STARTER_SHADER_TEMPLATE_WGSL)
            .expect("starter template shader must satisfy contract");

        let t10_only = r#"
            struct VisualUniforms { beat: f32, z_norm: f32, roll_rad: f32, feedback_norm: f32,
                gate_energy: vec4<f32>, pitch_norm: vec4<f32>, byte_mask: u32, frame_index: u32,
                width: f32, height: f32 };
            @group(0) @binding(0) var<uniform> u: VisualUniforms;
            @vertex fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
                return vec4<f32>(0.0, 0.0, 0.0, 1.0);
            }
            @fragment fn fs_main() -> @location(0) vec4<f32> {
                return vec4<f32>(u.z_norm, 0.0, 0.0, 1.0);
            }
        "#;
        validate_wgsl_contract(t10_only).expect("T10 @group(0)-only shader must remain valid");
        let spectra_only = t10_only.replace(
            "@vertex",
            "@group(1) @binding(2) var audio_spectra: texture_2d<f32>;\n@vertex",
        );
        validate_wgsl_contract(&spectra_only).expect("a shader may read only audio_spectra");
        assert!(validate_wgsl_contract(&spectra_only.replace("texture_2d<f32>", "texture_2d<u32>")).is_err());
        assert!(validate_wgsl_contract(&t10_only.replace(
            "@vertex",
            "@group(1) @binding(3) var other: texture_2d<f32>;\n@vertex",
        ))
        .is_err());
        validate_wgsl_contract(CHLADNI_FEEDBACK_SHADER_WGSL)
            .expect("Built-in CHLADNI_FEEDBACK_SHADER_WGSL must pass contract");
        assert_eq!(chladni_feedback_shader(1.0), CHLADNI_FEEDBACK_SHADER_WGSL);
        for sway in [0.0, 0.25, 2.0, 7.0, f32::NAN] {
            let shader = chladni_feedback_shader(sway);
            validate_wgsl_contract(&shader).expect("scaled Chladni shader must pass contract");
            let expected = if sway.is_nan() { 1.0 } else { sway.clamp(0.0, 2.0) };
            assert!(shader.contains(&format!("const CHLADNI_SWAY: f32 = {expected:?};")));
        }
        validate_wgsl_contract(AQUIFER_SWARM_SHADER_WGSL)
            .expect("Built-in AQUIFER_SWARM_SHADER_WGSL must pass contract");

        for marker in [
            "struct VisualUniforms",
            "@group(0) @binding(0)",
            "@group(0) @binding(1)",
            "@group(0) @binding(2)",
            "@group(1) @binding(0)",
            "audio_tex",
            "prev_tex",
            "prev_sampler",
            "fn vs_main",
            "fn fs_main",
        ] {
            assert!(
                STARTER_SHADER_TEMPLATE_WGSL.contains(marker),
                "starter template missing marker {marker}"
            );
        }
    }

    #[test]
    fn wgsl_contract_validator_rejects_malformed_or_unsupported_group_shaders() {
        assert!(validate_wgsl_contract("   ").is_err());
        assert!(validate_wgsl_contract("// @vertex fn vs_main @fragment fn fs_main").is_err());

        let unclosed_brace = format!("{STARTER_SHADER_TEMPLATE_WGSL}\nfn broken() {{");
        assert!(validate_wgsl_contract(&unclosed_brace).is_err());

        let missing_fs = STARTER_SHADER_TEMPLATE_WGSL.replace("fn fs_main", "fn wrong_entry");
        assert!(validate_wgsl_contract(&missing_fs).is_err());

        let unsupported_group2 =
            format!("{STARTER_SHADER_TEMPLATE_WGSL}\n@group(2) @binding(0) var extra: sampler;");
        assert!(validate_wgsl_contract(&unsupported_group2).is_err());

        let wrong_group1_type = r#"
            @group(0) @binding(0) var<uniform> u: f32;
            @group(1) @binding(0) var<uniform> bad_audio: f32;
            @vertex fn vs_main() -> @builtin(position) vec4<f32> { return vec4<f32>(0.0); }
            @fragment fn fs_main() -> @location(0) vec4<f32> { return vec4<f32>(1.0); }
        "#;
        assert!(validate_wgsl_contract(wrong_group1_type).is_err());

        assert!(is_wgsl_filename("custom_feedback.wgsl"));
        assert!(is_wgsl_filename("PATCH.WGSL"));
        assert!(!is_wgsl_filename("kick_01.wav"));
        assert!(!is_wgsl_filename("project.leviathan.json"));
    }

    #[test]
    fn audio_scope_tap_and_rgba8_packer_separate_low_and_high_bands() {
        let sr = 48_000.0_f32;
        let mut low_tap = AudioScopeTap::new(sr);
        for n in 0..2_048 {
            let phase = core::f32::consts::TAU * 55.0 * (n as f32 / sr);
            let s = 0.8 * phase.sin();
            // Unequal in-phase channels exercise the stereo waves and mono bands.
            low_tap.push_stereo(s, 0.5 * s);
        }
        let low_snap = low_tap.snapshot();
        assert!(
            low_snap.bands[0] > low_snap.bands[3] * 3.0,
            "55 Hz sub wave should concentrate in sub band: {:?}",
            low_snap.bands
        );
        assert_ne!(low_snap.wave_l, [128; 256]);
        assert_ne!(low_snap.wave_l, low_snap.wave_r);

        let mut high_tap = AudioScopeTap::new(sr);
        for n in 0..2_048 {
            let phase = core::f32::consts::TAU * 7_000.0 * (n as f32 / sr);
            let s = 0.8 * phase.sin();
            high_tap.push_stereo(s, s);
        }
        let high_snap = high_tap.snapshot();
        assert!(
            high_snap.bands[3] > high_snap.bands[0] * 3.0,
            "7 kHz tone should concentrate in air band: {:?}",
            high_snap.bands
        );

        let mut texels = [0u8; AUDIO_TEX_BYTES];
        low_snap.pack_rgba8(&mut texels);
        assert_eq!(texels[..1024].chunks_exact(4).all(|px| px[3] == 255), true);
        assert!(texels[1024] > texels[1024 + 255 * 4]);
    }

    #[test]
    fn audio_uniforms_abi_and_optional_group1_binding1_contract() {
        assert_eq!(core::mem::size_of::<VisualUniforms>(), 64);
        assert_eq!(core::mem::size_of::<AudioUniforms>(), 32);

        assert_eq!(
            AudioUniforms::from_analysis(0.8, 0.5, 0.4, 0.3, 0.9, false),
            AudioUniforms::default()
        );
        let active = AudioUniforms::from_analysis(1.5, f32::NAN, 0.4, -0.2, 0.75, true);
        assert_eq!(active.level, 1.0);
        assert_eq!(active.low, 0.0);
        assert_eq!(active.mid, 0.4);
        assert_eq!(active.high, 0.0);
        assert_eq!(active.onset, 0.75);
        assert_eq!(active.reactive, 1.0);

        let audio_uniform_only = r#"
            struct VisualUniforms { beat: f32, z_norm: f32, roll_rad: f32, feedback_norm: f32,
                gate_energy: vec4<f32>, pitch_norm: vec4<f32>, byte_mask: u32, frame_index: u32,
                width: f32, height: f32 };
            struct AudioUniforms { level: f32, low: f32, mid: f32, high: f32,
                onset: f32, reactive: f32, _pad0: f32, _pad1: f32 };
            @group(0) @binding(0) var<uniform> u: VisualUniforms;
            @group(1) @binding(1) var<uniform> audio: AudioUniforms;
            @vertex fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
                return vec4<f32>(0.0, 0.0, 0.0, 1.0);
            }
            @fragment fn fs_main() -> @location(0) vec4<f32> {
                return vec4<f32>(audio.level, audio.low, audio.high, 1.0);
            }
        "#;
        validate_wgsl_contract(audio_uniform_only)
            .expect("@group(1) @binding(1) AudioUniforms-only shader must validate");
    }
}

/// Shared WGSL helpers for native two-input visual processing.
pub const PROCESS_WGSL: &str = include_str!("process.wgsl");

/// WGSL stages for neighbourhood filters and feedback simulations.
pub mod texture {
    pub const COMMON: &str = include_str!("texture/common.wgsl");
    pub const SIMULATION: &str = include_str!("texture/simulation.wgsl");
    pub const FILTER: &str = include_str!("texture/filter.wgsl");
    pub const SORT: &str = include_str!("texture/sort.wgsl");
    pub const TAPE: &str = include_str!("texture/tape.wgsl");
}

/// GPU field generators and stateful simulations.
pub mod fields {
    pub const HEADER: &str = include_str!("fields/header.wgsl");
    pub const MATH: &str = include_str!("fields/math.wgsl");
    pub const MARBLE: &str = include_str!("fields/marble.wgsl");
    pub const SOLIDS: &str = include_str!("fields/solids.wgsl");
    pub const AGENTS: &str = include_str!("fields/agents.wgsl");
    pub const TRAILS: &str = include_str!("fields/trails.wgsl");
}
