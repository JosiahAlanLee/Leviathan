// SPDX-License-Identifier: BSD-3-Clause
//! Clean-room `#![no_std]` 128-node Scanned Synthesis voice (`scanned_voice.rs`).
//!
//! Derived from first principles and the published academic specification:
//!   Bill Verplank, Max Mathews, and Rob Shaw, "Scanned Synthesis",
//!   Proceedings of the 2000 International Computer Music Conference (ICMC 2000),
//!   Berlin, pp. 368-371.
//!
//! Clean-room & real-time invariants:
//!   - `#![no_std]` compatible: zero `std`, zero `libm`, zero heap (`alloc`).
//!   - Explicit `_f32` literals throughout; flushes sub-`1e-20_f32` decays to `0.0_f32`.
//!   - Sparse bounded-degree stencil evaluation (`O(N)` instead of a 64 KiB dense
//!     128x128 matrix), keeping `size_of::<ScannedVoice>()` at 2,088 bytes.
//!   - In-place initialization (`zeroed()` + `init(&mut self, ...)`) so large synth
//!     racks never need to construct or pass state by value on the stack.
//!   - Sample-rate-invariant fixed 1,500 Hz symplectic Euler physics clock with
//!     temporal linear interpolation + 4-point Catmull-Rom / 2D bilinear spatial
//!     interpolation to eliminate control-rate stair-step aliasing.

pub const NUM_NODES: usize = 128;
const NODE_MASK: usize = NUM_NODES - 1;
const GRID_W: usize = 16;
const GRID_H: usize = 8;

/// Fixed haptic/mechanical update rate (Hz), decoupled from audio sample rate.
pub const PHYS_RATE_HZ: f32 = 1500.0_f32;
const DEFAULT_SR: f32 = 48_000.0_f32;
const DEFAULT_INV_SR: f32 = 0.000_020_833_333_f32;
const DEFAULT_PHYS_INC: f32 = 0.031_25_f32; // 1500.0 / 48000.0 exact

const TAU: f32 = 6.283_185_5_f32;
const PI: f32 = 3.141_592_7_f32;
const FLUSH_EPS: f32 = 1.0e-20_f32;

/// Selectable sparse spring connectivity topologies over the 128 point masses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum SpringTopology {
    /// 1D periodic loop (`i - 1` and `i + 1` mod 128). Smooth harmonic waves.
    ClosedRing = 0,
    /// 1D string with pinned endpoints (`x[0] = x[127] = 0`). Odd/standing modes.
    FixedString = 1,
    /// 1D anti-periodic half-twist loop (`x[-1] = -x[127]`). Hollow odd-half modes.
    MobiusRing = 2,
    /// 2D 16x8 toroidal sheet (4-neighbor Von Neumann stencil). Inharmonic plate modes.
    Torus16x8 = 3,
    /// 1D ring with antipodal + golden-chord cross-springs (`+64`, `+47`). Metallic gong.
    CrossBracedRing = 4,
}

/// Audio-rate closed scan paths reading the mechanical mesh at fundamental pitch `f0`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ScanTrajectory {
    /// Uniform circular sweep `0..128` with binaural phase offset on the right channel.
    Circular = 0,
    /// Continuous raised-cosine back-and-forth sweep (eliminates endpoint jump on `FixedString`).
    PingPong = 1,
    /// Harmonic phase-warped orbit (`phi + warp * sin(4*pi*phi)`) adding PM sidebands.
    FigureEight = 2,
    /// Closed 2D Lissajous `(1:2)` orbital slice across the `16x8` toroidal surface.
    Lissajous2D = 3,
}

/// Real-time modulatable parameters for `ScannedVoice`.
#[derive(Clone, Copy, Debug)]
pub struct ScannedParams {
    /// Fundamental audio scan pitch in Hz.
    pub freq_hz: f32,
    /// Neighbor coupling stiffness (`0.0 ..= 1.0`). Controls mechanical wave speed.
    pub coupling: f32,
    /// Centering spring stiffness (`0.0 ..= 1.0`). Restores nodes toward `0.0`.
    pub centering: f32,
    /// Non-linear Duffing cubic hardening (`0.0 ..= 1.0`). Adds strike-dependent bloom.
    pub nonlinearity: f32,
    /// Viscous + Kelvin-Voigt structural damping (`0.0 ..= 1.0`; lower = longer ring).
    pub damping: f32,
    /// Continuous stick-slip bow drive (`0.0 ..= 1.0`; `0.0` = free percussive decay).
    pub bow_drive: f32,
    /// Trajectory warp / 2D Lissajous depth (`0.0 ..= 1.0`).
    pub scan_warp: f32,
    /// Stereo scanner spatial separation (`0.0 ..= 1.0`).
    pub stereo_spread: f32,
    /// Active spring connectivity topology.
    pub topology: SpringTopology,
    /// Active audio-rate scanner trajectory.
    pub trajectory: ScanTrajectory,
}

impl ScannedParams {
    pub const fn default_patch() -> Self {
        Self {
            freq_hz: 110.0_f32,
            coupling: 0.62_f32,
            centering: 0.14_f32,
            nonlinearity: 0.35_f32,
            damping: 0.18_f32,
            bow_drive: 0.0_f32,
            scan_warp: 0.30_f32,
            stereo_spread: 0.25_f32,
            topology: SpringTopology::ClosedRing,
            trajectory: ScanTrajectory::Circular,
        }
    }
}

/// Fixed-memory `#![no_std]` 128-node Scanned Synthesis voice (2,088 bytes total).
#[derive(Clone, Debug)]
pub struct ScannedVoice {
    /// Previous physics tick displacements for temporal interpolation.
    prev_x: [f32; NUM_NODES],
    /// Current physics tick displacements.
    curr_x: [f32; NUM_NODES],
    /// Node velocities (scaled in units of displacement per physics tick).
    vel: [f32; NUM_NODES],
    /// Scratch acceleration buffer so neighbor stencils read a coherent snapshot.
    scratch_acc: [f32; NUM_NODES],

    sample_rate: f32,
    inv_sample_rate: f32,
    /// Fractional progress `[0.0, 1.0)` between `prev_x` and `curr_x`.
    phys_phase: f32,
    phys_inc: f32,

    /// Audio-rate fundamental scanner phase `[0.0, 1.0)`.
    scan_phase: f32,
    /// Slow precession phase `[0.0, 1.0)` for 2D Lissajous / bow locus drift.
    orbit_phase: f32,

    /// Stereo 1-pole DC blocker state (`y[n] = x[n] - x[n-1] + R * y[n-1]`).
    dc_x1: [f32; 2],
    dc_y1: [f32; 2],
}

impl ScannedVoice {
    /// Const zeroed constructor safe for static / `MaybeUninit` placement.
    pub const fn zeroed() -> Self {
        Self {
            prev_x: [0.0_f32; NUM_NODES],
            curr_x: [0.0_f32; NUM_NODES],
            vel: [0.0_f32; NUM_NODES],
            scratch_acc: [0.0_f32; NUM_NODES],
            sample_rate: DEFAULT_SR,
            inv_sample_rate: DEFAULT_INV_SR,
            phys_phase: 0.0_f32,
            phys_inc: DEFAULT_PHYS_INC,
            scan_phase: 0.0_f32,
            orbit_phase: 0.0_f32,
            dc_x1: [0.0_f32; 2],
            dc_y1: [0.0_f32; 2],
        }
    }

    /// Initialize or reset in place without moving `Self` across the stack.
    pub fn init(&mut self, sample_rate: f32) {
        let sr = clamp_f32(sample_rate, 8_000.0_f32, 384_000.0_f32);
        self.sample_rate = sr;
        self.inv_sample_rate = 1.0_f32 / sr;
        self.phys_inc = PHYS_RATE_HZ * self.inv_sample_rate;
        self.reset();
    }

    /// Clear all mechanical energy, scanner phases, and DC-blocker history.
    pub fn reset(&mut self) {
        self.prev_x.fill(0.0_f32);
        self.curr_x.fill(0.0_f32);
        self.vel.fill(0.0_f32);
        self.scratch_acc.fill(0.0_f32);
        self.phys_phase = 0.0_f32;
        self.scan_phase = 0.0_f32;
        self.orbit_phase = 0.0_f32;
        self.dc_x1 = [0.0_f32; 2];
        self.dc_y1 = [0.0_f32; 2];
    }

    /// Inject a localized raised-cosine hammer/pluck impulse into the mesh.
    ///
    /// * `position` - Normalized center `[0.0, 1.0)` along the 128 nodes.
    /// * `width` - Normalized half-width `[0.02, 0.5]` (small = bright chisel, wide = warm mallet).
    /// * `velocity` - Signed impulse strength (typical range `0.1 ..= 1.0`).
    pub fn strike(&mut self, position: f32, width: f32, velocity: f32) {
        let center = wrap01(position) * (NUM_NODES as f32);
        let half_span = clamp_f32(width, 0.015_f32, 0.5_f32) * (NUM_NODES as f32);
        let inv_span = 1.0_f32 / half_span;
        let amp = clamp_f32(velocity, -1.2_f32, 1.2_f32);

        let mut i = 0;
        while i < NUM_NODES {
            let mut diff = (i as f32) - center;
            if diff > 64.0_f32 {
                diff -= 128.0_f32;
            } else if diff < -64.0_f32 {
                diff += 128.0_f32;
            }
            let norm = abs_f32(diff) * inv_span;
            if norm < 1.0_f32 {
                let w = 0.5_f32 * (1.0_f32 + fast_cos(PI * norm));
                self.vel[i] = clamp_f32(self.vel[i] + (amp * 0.22_f32 * w), -0.8_f32, 0.8_f32);
                self.curr_x[i] =
                    clamp_f32(self.curr_x[i] + (amp * 0.35_f32 * w), -1.4_f32, 1.4_f32);
                self.prev_x[i] = self.curr_x[i];
            }
            i += 1;
        }
    }

    /// Render a block of stereo frames `[L, R]` at audio rate.
    pub fn process_block(&mut self, params: &ScannedParams, out_l: &mut [f32], out_r: &mut [f32]) {
        let frames = if out_l.len() < out_r.len() {
            out_l.len()
        } else {
            out_r.len()
        };
        let mut n = 0;
        while n < frames {
            let [l, r] = self.tick(params);
            out_l[n] = l;
            out_r[n] = r;
            n += 1;
        }
    }

    /// Advance one audio sample, stepping the 1,500 Hz mechanical solver when due
    /// and scanning stereo trajectories across the temporally interpolated mesh.
    #[inline]
    pub fn tick(&mut self, params: &ScannedParams) -> [f32; 2] {
        self.phys_phase += self.phys_inc;
        while self.phys_phase >= 1.0_f32 {
            self.phys_phase -= 1.0_f32;
            self.step_physics(params);
        }

        let alpha_t = self.phys_phase;
        let warp = clamp_f32(params.scan_warp, 0.0_f32, 1.0_f32);
        let spread = clamp_f32(params.stereo_spread, 0.0_f32, 1.0_f32);

        let phi_l = self.scan_phase;
        let phi_r = wrap01(phi_l + (0.5_f32 * spread));

        let raw_l = self.read_trajectory(
            params.topology,
            params.trajectory,
            phi_l,
            warp,
            self.orbit_phase,
            alpha_t,
        );
        let raw_r = self.read_trajectory(
            params.topology,
            params.trajectory,
            phi_r,
            warp,
            wrap01(self.orbit_phase + (0.25_f32 * spread)),
            alpha_t,
        );

        let f0 = clamp_f32(params.freq_hz, 12.0_f32, self.sample_rate * 0.42_f32);
        self.scan_phase = wrap01(self.scan_phase + (f0 * self.inv_sample_rate));
        self.orbit_phase = wrap01(self.orbit_phase + (0.37_f32 * self.inv_sample_rate));

        [self.block_dc(0, raw_l), self.block_dc(1, raw_r)]
    }

    /// Perform one fixed-timestep (`1 / 1500 s`) Symplectic Euler mechanical update.
    ///
    /// Dimensionless stiffness is budgeted strictly below the CFL stability ceiling
    /// (`kappa_total <= 1.60 < 2.0`) across all 5 topologies.
    fn step_physics(&mut self, params: &ScannedParams) {
        self.prev_x = self.curr_x;

        let c_norm = clamp_f32(params.coupling, 0.0_f32, 1.0_f32);
        let k_norm = clamp_f32(params.centering, 0.0_f32, 1.0_f32);
        let nl = clamp_f32(params.nonlinearity, 0.0_f32, 1.0_f32);
        let damp = clamp_f32(params.damping, 0.0_f32, 1.0_f32);
        let bow = clamp_f32(params.bow_drive, 0.0_f32, 1.0_f32);

        let k_couple = 0.015_f32 + (c_norm * c_norm * 0.92_f32);
        let k_center = 0.0008_f32 + (k_norm * k_norm * 0.24_f32);
        let kv_damp = 0.002_f32 + (damp * 0.085_f32);
        let visc_retain = 1.0_f32 - (0.00015_f32 + (damp * damp * 0.028_f32));

        let bow_center =
            wrap01(0.23_f32 + (0.15_f32 * fast_sin(TAU * self.orbit_phase))) * 128.0_f32;
        let bow_target_v = 0.14_f32;

        let mut i = 0;
        while i < NUM_NODES {
            let xi = self.curr_x[i];
            let vi = self.vel[i];
            let (avg_nx, avg_nv) = self.neighbor_means(params.topology, i);

            // 1. Elastic neighbor coupling + Kelvin-Voigt high-wavenumber structural damping
            let f_couple = k_couple * (avg_nx - xi);
            let f_kv = kv_damp * (avg_nv - vi);

            // 2. Bounded rational Duffing centering spring: saturates stiffness smoothly
            let x2 = xi * xi;
            let duffing = 1.0_f32 + ((nl * 1.8_f32 * x2) / (1.0_f32 + x2));
            let f_center = -(k_center * duffing) * xi;

            // 3. Optional stick-slip continuous bow excitation over a ~12-node patch
            let mut f_bow = 0.0_f32;
            if bow > 1.0e-4_f32 {
                let mut d_node = (i as f32) - bow_center;
                if d_node > 64.0_f32 {
                    d_node -= 128.0_f32;
                } else if d_node < -64.0_f32 {
                    d_node += 128.0_f32;
                }
                if abs_f32(d_node) < 6.0_f32 {
                    let patch = 0.5_f32 * (1.0_f32 + fast_cos(PI * (d_node / 6.0_f32)));
                    let dv = bow_target_v - vi;
                    let ratio = dv * 14.0_f32;
                    let friction = ratio / (1.0_f32 + (ratio * ratio));
                    f_bow = bow * 0.032_f32 * patch * friction;
                }
            }

            self.scratch_acc[i] = f_couple + f_kv + f_center + f_bow;
            i += 1;
        }

        let pinned = params.topology == SpringTopology::FixedString;
        let mut j = 0;
        while j < NUM_NODES {
            if pinned && (j == 0 || j == NUM_NODES - 1) {
                self.vel[j] = 0.0_f32;
                self.curr_x[j] = 0.0_f32;
                self.prev_x[j] = 0.0_f32;
            } else {
                let mut v_next = (self.vel[j] * visc_retain) + self.scratch_acc[j];
                if abs_f32(v_next) < FLUSH_EPS {
                    v_next = 0.0_f32;
                }
                let mut x_next = fast_soft_limit(self.curr_x[j] + v_next);
                if abs_f32(x_next) < FLUSH_EPS {
                    x_next = 0.0_f32;
                }
                self.vel[j] = v_next;
                self.curr_x[j] = x_next;
            }
            j += 1;
        }
    }

    /// Degree-normalized neighbor displacement and velocity means (`O(1)` per node).
    #[inline]
    fn neighbor_means(&self, topology: SpringTopology, i: usize) -> (f32, f32) {
        match topology {
            SpringTopology::ClosedRing => {
                let l = i.wrapping_sub(1) & NODE_MASK;
                let r = (i + 1) & NODE_MASK;
                (
                    0.5_f32 * (self.curr_x[l] + self.curr_x[r]),
                    0.5_f32 * (self.vel[l] + self.vel[r]),
                )
            }
            SpringTopology::FixedString => {
                let l = if i > 0 { i - 1 } else { 0 };
                let r = if i + 1 < NUM_NODES {
                    i + 1
                } else {
                    NUM_NODES - 1
                };
                (
                    0.5_f32 * (self.curr_x[l] + self.curr_x[r]),
                    0.5_f32 * (self.vel[l] + self.vel[r]),
                )
            }
            SpringTopology::MobiusRing => {
                let (lx, lv) = if i == 0 {
                    (-self.curr_x[NUM_NODES - 1], -self.vel[NUM_NODES - 1])
                } else {
                    (self.curr_x[i - 1], self.vel[i - 1])
                };
                let (rx, rv) = if i + 1 == NUM_NODES {
                    (-self.curr_x[0], -self.vel[0])
                } else {
                    (self.curr_x[i + 1], self.vel[i + 1])
                };
                (0.5_f32 * (lx + rx), 0.5_f32 * (lv + rv))
            }
            SpringTopology::Torus16x8 => {
                let col = i & (GRID_W - 1);
                let row = i >> 4;
                let left = (row << 4) | (col.wrapping_sub(1) & (GRID_W - 1));
                let right = (row << 4) | ((col + 1) & (GRID_W - 1));
                let up = ((row.wrapping_sub(1) & (GRID_H - 1)) << 4) | col;
                let down = (((row + 1) & (GRID_H - 1)) << 4) | col;
                (
                    0.25_f32
                        * (self.curr_x[left]
                            + self.curr_x[right]
                            + self.curr_x[up]
                            + self.curr_x[down]),
                    0.25_f32 * (self.vel[left] + self.vel[right] + self.vel[up] + self.vel[down]),
                )
            }
            SpringTopology::CrossBracedRing => {
                let l = i.wrapping_sub(1) & NODE_MASK;
                let r = (i + 1) & NODE_MASK;
                let antipode = (i + 64) & NODE_MASK;
                let chord = (i + 47) & NODE_MASK;
                let mx = (0.35_f32 * (self.curr_x[l] + self.curr_x[r]))
                    + (0.15_f32 * (self.curr_x[antipode] + self.curr_x[chord]));
                let mv = (0.35_f32 * (self.vel[l] + self.vel[r]))
                    + (0.15_f32 * (self.vel[antipode] + self.vel[chord]));
                (mx, mv)
            }
        }
    }

    /// Evaluate the selected closed trajectory at normalized phase `phi in [0, 1)`.
    #[inline]
    fn read_trajectory(
        &self,
        topology: SpringTopology,
        trajectory: ScanTrajectory,
        phi: f32,
        warp: f32,
        orbit: f32,
        alpha_t: f32,
    ) -> f32 {
        match trajectory {
            ScanTrajectory::Circular => self.sample_ring_cubic(phi, alpha_t, topology),
            ScanTrajectory::PingPong => {
                let pos = 0.5_f32 + (126.0_f32 * 0.5_f32 * (1.0_f32 - fast_cos(TAU * phi)));
                self.sample_clamped_cubic(pos, alpha_t)
            }
            ScanTrajectory::FigureEight => {
                let warped = wrap01(phi + (0.22_f32 * warp * fast_sin(2.0_f32 * TAU * phi)));
                self.sample_ring_cubic(warped, alpha_t, topology)
            }
            ScanTrajectory::Lissajous2D => {
                let u = phi * (GRID_W as f32);
                let v_norm = 0.5_f32
                    + ((0.12_f32 + (0.36_f32 * warp)) * fast_sin(TAU * ((2.0_f32 * phi) + orbit)));
                let v = wrap01(v_norm) * (GRID_H as f32);
                self.sample_torus_bilinear(u, v, alpha_t)
            }
        }
    }

    #[inline]
    fn node_at(&self, idx: usize, alpha_t: f32) -> f32 {
        let p = self.prev_x[idx];
        p + (alpha_t * (self.curr_x[idx] - p))
    }

    #[inline]
    fn sample_ring_cubic(&self, phase: f32, alpha_t: f32, topology: SpringTopology) -> f32 {
        // A Möbius displacement is antiperiodic. Two laps form one pitch
        // period. Apply the sign per cubic tap, including the preceding node.
        let twisted = topology == SpringTopology::MobiusRing;
        let pos = phase * (if twisted { 2 * NUM_NODES } else { NUM_NODES }) as f32;
        let i = pos as usize;
        let node = |idx: usize| {
            let value = self.node_at(idx & NODE_MASK, alpha_t);
            if twisted && idx & NUM_NODES != 0 {
                -value
            } else {
                value
            }
        };
        catmull_rom(
            node(i.wrapping_sub(1)),
            node(i),
            node(i + 1),
            node(i + 2),
            pos - i as f32,
        )
    }

    #[inline]
    fn sample_clamped_cubic(&self, pos: f32, alpha_t: f32) -> f32 {
        let p = clamp_f32(pos, 0.0_f32, 127.0_f32);
        let i1 = p as usize;
        let frac = p - (i1 as f32);
        let i0 = if i1 > 0 { i1 - 1 } else { 0 };
        let i2 = if i1 + 1 < NUM_NODES {
            i1 + 1
        } else {
            NUM_NODES - 1
        };
        let i3 = if i1 + 2 < NUM_NODES {
            i1 + 2
        } else {
            NUM_NODES - 1
        };

        catmull_rom(
            self.node_at(i0, alpha_t),
            self.node_at(i1, alpha_t),
            self.node_at(i2, alpha_t),
            self.node_at(i3, alpha_t),
            frac,
        )
    }

    #[inline]
    fn sample_torus_bilinear(&self, u: f32, v: f32, alpha_t: f32) -> f32 {
        let u0 = (u as usize) & (GRID_W - 1);
        let v0 = (v as usize) & (GRID_H - 1);
        let u1 = (u0 + 1) & (GRID_W - 1);
        let v1 = (v0 + 1) & (GRID_H - 1);
        let fu = u - ((u as usize) as f32);
        let fv = v - ((v as usize) as f32);

        let z00 = self.node_at((v0 << 4) | u0, alpha_t);
        let z10 = self.node_at((v0 << 4) | u1, alpha_t);
        let z01 = self.node_at((v1 << 4) | u0, alpha_t);
        let z11 = self.node_at((v1 << 4) | u1, alpha_t);

        let top = z00 + (fu * (z10 - z00));
        let bot = z01 + (fu * (z11 - z01));
        top + (fv * (bot - top))
    }

    #[inline]
    fn block_dc(&mut self, ch: usize, x: f32) -> f32 {
        let mut y = (x - self.dc_x1[ch]) + (0.999_5_f32 * self.dc_y1[ch]);
        if abs_f32(y) < FLUSH_EPS {
            y = 0.0_f32;
        }
        self.dc_x1[ch] = x;
        self.dc_y1[ch] = y;
        y
    }
}

// ============================================================================
// Pure `no_std` / zero-`libm` DSP math primitives
// ============================================================================

#[inline]
fn abs_f32(x: f32) -> f32 {
    if x < 0.0_f32 {
        -x
    } else {
        x
    }
}

#[inline]
fn clamp_f32(x: f32, lo: f32, hi: f32) -> f32 {
    if x < lo {
        lo
    } else if x > hi {
        hi
    } else {
        x
    }
}

#[inline]
fn wrap01(x: f32) -> f32 {
    let i = x as i32;
    let mut f = x - (i as f32);
    if f < 0.0_f32 {
        f += 1.0_f32;
    } else if f >= 1.0_f32 {
        f -= 1.0_f32;
    }
    f
}

#[inline]
fn catmull_rom(y0: f32, y1: f32, y2: f32, y3: f32, t: f32) -> f32 {
    let c0 = y1;
    let c1 = 0.5_f32 * (y2 - y0);
    let c2 = y0 - (2.5_f32 * y1) + (2.0_f32 * y2) - (0.5_f32 * y3);
    let c3 = (0.5_f32 * (y3 - y0)) + (1.5_f32 * (y1 - y2));
    (((((c3 * t) + c2) * t) + c1) * t) + c0
}

#[inline]
fn fast_soft_limit(x: f32) -> f32 {
    let s = x * (1.0_f32 / 1.5_f32);
    let s2 = s * s;
    1.5_f32
        * clamp_f32(
            (s * (27.0_f32 + s2)) / (27.0_f32 + (9.0_f32 * s2)),
            -1.0_f32,
            1.0_f32,
        )
}

#[inline]
fn fast_sin(rad: f32) -> f32 {
    let turns = rad * (1.0_f32 / TAU);
    let k = (turns + (if turns >= 0.0_f32 { 0.5_f32 } else { -0.5_f32 })) as i32;
    let x = rad - ((k as f32) * TAU);
    // Fold into the central half wave. Direct evaluation at +/-pi
    // gave opposite nonzero limits and skipped nodes at the wrap.
    let x = if x > 0.5 * PI {
        PI - x
    } else if x < -0.5 * PI {
        -PI - x
    } else {
        x
    };
    let x2 = x * x;
    let p = 1.0 / 362880.0 - x2 / 39916800.0;
    let p = 1.0 / 5040.0 - x2 * p;
    let p = 1.0 / 120.0 - x2 * p;
    x * (1.0 - x2 * (1.0 / 6.0 - x2 * p))
}

#[inline]
fn fast_cos(rad: f32) -> f32 {
    fast_sin(rad + (0.5_f32 * PI))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mobius_closes_both_seams_at_the_requested_period() {
        let mut v = ScannedVoice::zeroed();
        for i in 0..NUM_NODES {
            v.prev_x[i] = (PI * i as f32 / NUM_NODES as f32).cos();
            v.curr_x[i] = v.prev_x[i];
        }
        for path in [ScanTrajectory::Circular, ScanTrajectory::FigureEight] {
            let read = |p| v.read_trajectory(SpringTopology::MobiusRing, path, p, 0.4, 0., 0.5);
            assert!(read(0.) > 0.99 && read(0.5) < -0.99);
            for seam in [0.5, 1.] {
                assert!((read(seam - 0.00001) - read(wrap01(seam + 0.00001))).abs() < 0.001);
            }
            for i in 0..64 {
                let p = i as f32 / 128.;
                assert!((read(p) + read(p + 0.5)).abs() < 0.001);
            }
        }
    }

    use core::mem::size_of;

    #[test]
    fn compact_struct_footprint() {
        let bytes = size_of::<ScannedVoice>();
        println!("size_of::<ScannedVoice>() = {bytes} bytes");
        assert!(bytes < 2500, "ScannedVoice too large: {bytes} bytes");
    }

    #[test]
    fn all_topologies_and_trajectories_remain_finite_and_audible() {
        let topologies = [
            SpringTopology::ClosedRing,
            SpringTopology::FixedString,
            SpringTopology::MobiusRing,
            SpringTopology::Torus16x8,
            SpringTopology::CrossBracedRing,
        ];
        let trajectories = [
            ScanTrajectory::Circular,
            ScanTrajectory::PingPong,
            ScanTrajectory::FigureEight,
            ScanTrajectory::Lissajous2D,
        ];

        let mut voice = ScannedVoice::zeroed();
        for &topo in &topologies {
            for &traj in &trajectories {
                voice.init(48_000.0_f32);
                voice.strike(0.35_f32, 0.12_f32, 0.9_f32);
                let params = ScannedParams {
                    freq_hz: 110.0_f32,
                    coupling: 0.88_f32,
                    centering: 0.25_f32,
                    nonlinearity: 0.75_f32,
                    damping: 0.10_f32,
                    bow_drive: 0.25_f32,
                    scan_warp: 0.55_f32,
                    stereo_spread: 0.40_f32,
                    topology: topo,
                    trajectory: traj,
                };

                let mut energy = 0.0_f32;
                let mut peak = 0.0_f32;
                for _ in 0..24_000 {
                    let [l, r] = voice.tick(&params);
                    assert!(
                        l.is_finite() && r.is_finite(),
                        "NaN/Inf on {topo:?} / {traj:?}"
                    );
                    energy += (l * l) + (r * r);
                    let a = abs_f32(l).max(abs_f32(r));
                    if a > peak {
                        peak = a;
                    }
                }
                assert!(energy > 1.0_f32, "Silent output on {topo:?} / {traj:?}");
                assert!(
                    peak < 2.5_f32,
                    "Unbounded peak {peak} on {topo:?} / {traj:?}"
                );
            }
        }
    }
}
#[test]
fn scanner_is_continuous_at_wraps() {
    let mut worst = 0.0_f32;
    for k in -4..=4 {
        let x = PI * k as f32;
        let delta = (fast_sin(x + 1e-6) - fast_sin(x - 1e-6)).abs();
        worst = worst.max(63.0 * delta);
    }
    println!("Worst ping-pong node jump {worst}");
    assert!(worst < 0.001);
    for i in -32768..=32768 {
        let x = i as f32 * TAU / 8192.0;
        assert!((fast_sin(x) - x.sin()).abs() < 0.000005);
    }
}

pub const BASE: [f32; 8] = [0.72, 0.22, 0.38, 0.16, 0.0, 0.26, 0.34, 0.19];
pub const LABELS: [&str; 8] = [
    "Coupling",
    "Centering",
    "Hardening",
    "Damping",
    "Bow",
    "Scan warp",
    "Strike",
    "Width",
];
pub const MESHES: [&str; 5] = [
    "Closed ring",
    "Fixed string",
    "Möbius ring",
    "Torus 16 × 8",
    "Cross-braced ring",
];
pub const PATHS: [&str; 4] = ["Circular", "Ping-pong", "Figure eight", "Lissajous"];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Patch {
    pub values: [f32; 8],
    pub mesh: u8,
    pub path: u8,
}
impl Patch {
    pub fn sanitized(mut self) -> Self {
        self.mesh = self.mesh.min(4);
        self.path = self.path.min(3);
        for (v, b) in self.values.iter_mut().zip(BASE) {
            *v = if v.is_finite() { v.clamp(0., 1.) } else { b };
        }
        self
    }
}
impl ScannedVoice {
    pub(crate) fn play(
        &mut self,
        hz: f32,
        sr: f32,
        gate: bool,
        hit: Option<f32>,
        patch: Patch,
        knobs: &[f32; 8],
        neutral: &[f32; 8],
        depth: f32,
    ) -> f32 {
        if self.sample_rate != sr {
            self.init(sr);
        }
        let mut v = patch.values;
        for ((x, k), n) in v.iter_mut().zip(knobs).zip(neutral) {
            let delta = if k < n {
                (*k - *n) * *x / n.max(1e-6)
            } else {
                (*k - *n) * (1. - *x) / (1. - *n).max(1e-6)
            };
            *x = (*x + depth * delta).clamp(0., 1.);
        }
        if let Some(velocity) = hit {
            self.strike(v[6], 0.015 + 0.485 * v[7], velocity);
        }
        let params = ScannedParams {
            freq_hz: hz,
            coupling: v[0],
            centering: v[1],
            nonlinearity: v[2],
            damping: v[3],
            bow_drive: if gate { v[4] } else { 0. },
            scan_warp: v[5],
            stereo_spread: 0.,
            topology: match patch.mesh {
                1 => SpringTopology::FixedString,
                2 => SpringTopology::MobiusRing,
                3 => SpringTopology::Torus16x8,
                4 => SpringTopology::CrossBracedRing,
                _ => SpringTopology::ClosedRing,
            },
            trajectory: match patch.path {
                1 => ScanTrajectory::PingPong,
                2 => ScanTrajectory::FigureEight,
                3 => ScanTrajectory::Lissajous2D,
                _ => ScanTrajectory::Circular,
            },
        };
        self.tick(&params)[0] * 0.48
    }
}
