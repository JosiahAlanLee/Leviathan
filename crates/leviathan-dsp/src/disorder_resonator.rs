// SPDX-License-Identifier: BSD-3-Clause
// Copyright (c) 2026, Josiah Alan Lee

//! A finite, disordered resonator body with explicit spatial excitation and pickups.
//!
//! This is original DSP built from finite Hermitian coupling and elementary plane
//! rotations. It does not implement or depend on the new infinite-lattice proofs
//! in `openai/math`. All 32 modes of a finite body are discrete at every setting.
//!
//! # Numerical and musical contract
//!
//! - `base_hz` is the nominal **centre**, not the lowest modal frequency. The
//!   underlying generator has zero-mean diagonal disorder of at most 0.4 times
//!   the centre and adjacency row sums of at most 0.3 times the centre. The
//!   uncoupled, disorder-free body follows an ordinary sinusoid at `base_hz`.
//! - One symmetric split step applies diagonal half rotations, a palindrome of
//!   disjoint two-site rotations, and another diagonal half rotation. This is a
//!   second-order approximation to the continuous coupled generator; its mode
//!   frequencies change with sample rate. It is not an exact eigensolver.
//! - Coefficients are normalized in f64. Each elementary operation preserves
//!   energy before roundoff, and the explicit decay is contractive. No nonlinear
//!   limiter or per-sample energy renormalizer changes normal audio.
//! - The sum of rotation-angle bounds is kept below 0.9 pi per sample. Thus the
//!   static step's eigenphases remain within 0.45 cycles/sample. Rapid control
//!   modulation still creates sidebands; this is not a bandlimiting guarantee.
//! - `decay_s` is amplitude RT60: an unforced body falls by 60 dB in that time.
//!   A strike adds energy to the existing tail; only [`DisorderResonator::reset`]
//!   clears it. Editing any control, seed, or topology preserves the state.
//! - L input excites `excite_position`; R input independently excites its mirror
//!   `1 - excite_position`. They add to one shared body, without a stereo average.
//!   Each input has gain `input_gain * (1 - damping)`, giving a decay-independent
//!   bounded-input norm bound. Coincident, antiphase inputs can physically cancel.
//! - Pickups are at `pickup_position +/- pickup_spread / 2`, clamped to 0..1.
//!   Their default positions coincide at the centre, so the default output is
//!   exactly dual mono. Later moves crossfade their weight vectors with a fixed
//!   5 ms one-pole time constant; first setup and reset adopt the target directly.
//!   This deliberately softens audio-rate pickup CV. The convex crossfade can
//!   attenuate a transition between distant pickups; it never boosts its norm.
//!   Pitch, coupling, disorder, excitation and strikes are not smoothed here,
//!   and this is not a claim that every live control change is click-free.
//!
//! Positions follow site order. On the grid, that order is a serpentine path
//! through four rows of eight sites; on the ring, 0 and 1 are the same location.
//! Exciters are L2-normalized triangular profiles along this path. Width zero
//! interpolates two adjacent sites; width one excites the entire body. Pickups
//! use the same normalized two-site interpolation with width zero when settled.
//!
//! Processing, setup and telemetry use fixed arrays and bounded loops. Setup is
//! cached by the controls that affect it. No heap, eigensolver, I/O or platform
//! math library is used. Invalid floating inputs are sanitized; f64 state keeps
//! even finite f32::MAX excitation representable. Only conversion beyond the
//! representable f32 range saturates, not ordinary audio levels.

use core::f64::consts::{LN_10, PI, TAU};
use leviathan_core::lowbias32;

/// Fixed number of complex resonators, also the length of the energy snapshot.
pub const SITE_COUNT: usize = 32;
const ROWS: usize = 4;
const COLS: usize = 8;
const MIN_SAMPLE_RATE: f32 = 8_000.0;
const MAX_SAMPLE_RATE: f32 = 384_000.0;
const DEFAULT_SAMPLE_RATE: f32 = 48_000.0;
const SILENCE: f64 = 1.0e-30;
const PICKUP_SLEW_SECONDS: f64 = 0.005;
const PICKUP_SETTLED: f64 = 1.0e-12;

/// Connectivity of the finite body. The site count stays fixed when this changes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Topology {
    Chain = 0,
    Ring = 1,
    #[default]
    Grid = 2,
}

impl Topology {
    pub const ALL: [Self; 3] = [Self::Chain, Self::Ring, Self::Grid];

    pub const fn id(self) -> u8 {
        self as u8
    }

    pub const fn from_id(id: u8) -> Option<Self> {
        match id {
            0 => Some(Self::Chain),
            1 => Some(Self::Ring),
            2 => Some(Self::Grid),
            _ => None,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Chain => "Chain",
            Self::Ring => "Ring",
            Self::Grid => "Grid 4x8",
        }
    }

    const fn maximum_degree(self) -> f64 {
        match self {
            Self::Chain | Self::Ring => 2.0,
            Self::Grid => 4.0,
        }
    }
}

/// Parameters are ordinary controls; changing them never resets the resonators.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisorderParams {
    pub topology: Topology,
    pub seed: u32,
    /// Neighbor coupling, 0..1. The maximum adjacency row sum is 0.3 * centre Hz.
    pub coupling: f32,
    /// Seeded, zero-mean diagonal detuning, 0..1, at most +/-0.4 * centre Hz.
    pub disorder: f32,
    /// Amplitude RT60, 0.05..20 seconds.
    pub decay_s: f32,
    /// Strike and left-input position, 0..1; right input uses its mirror.
    pub excite_position: f32,
    /// Normalized triangular excitation width, 0..1.
    pub excite_width: f32,
    /// Centre of the two pickups, 0..1.
    pub pickup_position: f32,
    /// Separation of the pickups, 0..1; zero gives identical output channels.
    pub pickup_spread: f32,
    /// External input gain before the documented (1 - damping) normalization, 0..2.
    pub input_gain: f32,
    /// L2 norm added by a full-strength strike, 0..1.
    pub strike_level: f32,
}

impl Default for DisorderParams {
    fn default() -> Self {
        Self {
            topology: Topology::Grid,
            seed: 0x5eed_0032,
            coupling: 0.6,
            disorder: 0.35,
            decay_s: 4.0,
            excite_position: 0.2,
            excite_width: 0.08,
            pickup_position: 0.5,
            pickup_spread: 0.0,
            input_gain: 1.0,
            strike_level: 0.8,
        }
    }
}

impl DisorderParams {
    pub fn is_valid(&self) -> bool {
        [
            self.coupling,
            self.disorder,
            self.excite_position,
            self.excite_width,
            self.pickup_position,
            self.pickup_spread,
            self.strike_level,
        ]
        .iter()
        .all(|&v| v.is_finite() && (0.0..=1.0).contains(&v))
            && self.decay_s.is_finite()
            && (0.05..=20.0).contains(&self.decay_s)
            && self.input_gain.is_finite()
            && (0.0..=2.0).contains(&self.input_gain)
    }

    pub fn sanitized(mut self) -> Self {
        let defaults = Self::default();
        self.coupling = bounded(self.coupling, defaults.coupling, 0.0, 1.0);
        self.disorder = bounded(self.disorder, defaults.disorder, 0.0, 1.0);
        self.decay_s = bounded(self.decay_s, defaults.decay_s, 0.05, 20.0);
        self.excite_position = bounded(self.excite_position, defaults.excite_position, 0.0, 1.0);
        self.excite_width = bounded(self.excite_width, defaults.excite_width, 0.0, 1.0);
        self.pickup_position = bounded(self.pickup_position, defaults.pickup_position, 0.0, 1.0);
        self.pickup_spread = bounded(self.pickup_spread, defaults.pickup_spread, 0.0, 1.0);
        self.input_gain = bounded(self.input_gain, defaults.input_gain, 0.0, 2.0);
        self.strike_level = bounded(self.strike_level, defaults.strike_level, 0.0, 1.0);
        self
    }
}

#[derive(Clone, Copy, Debug)]
struct Rotation {
    cos: f64,
    sin: f64,
}

impl Rotation {
    const IDENTITY: Self = Self { cos: 1.0, sin: 0.0 };

    /// All callers supply |angle| < pi/2. Taylor errors at this limit are below
    /// f64 rounding after the additional terms, then normalization removes drift.
    fn new(angle: f64) -> Self {
        let square = angle * angle;
        // Explicit Horner forms keep audio-rate coefficient changes free of
        // runtime division loops. Degrees 21/20 suffice on the bounded domain.
        let mut sin = 1.0 / 51090942171709440000.0;
        sin = -1.0 / 121645100408832000.0 + square * sin;
        sin = 1.0 / 355687428096000.0 + square * sin;
        sin = -1.0 / 1307674368000.0 + square * sin;
        sin = 1.0 / 6227020800.0 + square * sin;
        sin = -1.0 / 39916800.0 + square * sin;
        sin = 1.0 / 362880.0 + square * sin;
        sin = -1.0 / 5040.0 + square * sin;
        sin = 1.0 / 120.0 + square * sin;
        sin = -1.0 / 6.0 + square * sin;
        sin = angle * (1.0 + square * sin);
        let mut cos = 1.0 / 2432902008176640000.0;
        cos = -1.0 / 6402373705728000.0 + square * cos;
        cos = 1.0 / 20922789888000.0 + square * cos;
        cos = -1.0 / 87178291200.0 + square * cos;
        cos = 1.0 / 479001600.0 + square * cos;
        cos = -1.0 / 3628800.0 + square * cos;
        cos = 1.0 / 40320.0 + square * cos;
        cos = -1.0 / 720.0 + square * cos;
        cos = 1.0 / 24.0 + square * cos;
        cos = -1.0 / 2.0 + square * cos;
        cos = 1.0 + square * cos;
        // Inverse square root Newton steps starting at one: the norm is already
        // within a few ulps of one. Two fixed steps also absorb polynomial error.
        let norm = sin * sin + cos * cos;
        let mut inverse = 1.5 - 0.5 * norm;
        inverse *= 1.5 - 0.5 * norm * inverse * inverse;
        Self {
            cos: cos * inverse,
            sin: sin * inverse,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Edges {
    pairs: [[u8; 2]; SITE_COUNT / 2],
    len: usize,
}

impl Edges {
    const EMPTY: Self = Self {
        pairs: [[0; 2]; SITE_COUNT / 2],
        len: 0,
    };

    fn push(&mut self, a: usize, b: usize) {
        self.pairs[self.len] = [a as u8, b as u8];
        self.len += 1;
    }
}

#[derive(Clone, Copy, Debug)]
struct CachedControls {
    params: DisorderParams,
    base_hz: f32,
    sample_rate: f32,
}

/// One body. Clone is an exact state copy; reset clears only the resonator state.
#[derive(Clone, Debug)]
pub struct DisorderResonator {
    real: [f64; SITE_COUNT],
    imag: [f64; SITE_COUNT],
    offsets: [f64; SITE_COUNT],
    diagonal_half: [Rotation; SITE_COUNT],
    edge_half: Rotation,
    edge_full: Rotation,
    edges: [Edges; 4],
    edge_groups: usize,
    damping: f64,
    excitation: [[f64; SITE_COUNT]; 2],
    pickups: [[f64; SITE_COUNT]; 2],
    pickup_targets: [[f64; SITE_COUNT]; 2],
    pickup_slew: f64,
    pickup_moving: bool,
    pickup_snap: bool,
    cached: Option<CachedControls>,
}

impl Default for DisorderResonator {
    fn default() -> Self {
        Self {
            real: [0.0; SITE_COUNT],
            imag: [0.0; SITE_COUNT],
            offsets: [0.0; SITE_COUNT],
            diagonal_half: [Rotation::IDENTITY; SITE_COUNT],
            edge_half: Rotation::IDENTITY,
            edge_full: Rotation::IDENTITY,
            edges: [Edges::EMPTY; 4],
            edge_groups: 0,
            damping: 1.0,
            excitation: [[0.0; SITE_COUNT]; 2],
            pickups: [[0.0; SITE_COUNT]; 2],
            pickup_targets: [[0.0; SITE_COUNT]; 2],
            pickup_slew: 1.0,
            pickup_moving: false,
            pickup_snap: true,
            cached: None,
        }
    }
}

impl DisorderResonator {
    /// Clears the physical state while retaining valid cached coefficients.
    /// The next sample adopts its pickup targets immediately, without a glide
    /// from a position that belonged to the old, now-silent body.
    pub fn reset(&mut self) {
        self.real.fill(0.0);
        self.imag.fill(0.0);
        self.pickup_snap = true;
    }

    /// Advances one sample. `trigger` is an impulse event, not a gate level;
    /// callers perform gate-edge detection. Strength is independently bounded
    /// to 0..1. A new strike is added after the current free-evolution step, so
    /// the first impulse sample has phase zero. No dry input is mixed to output.
    ///
    /// Finite sample rates are clamped to 8..384 kHz; invalid ones use 48 kHz.
    /// Finite centre frequencies are clamped to 1..20 kHz and then limited by
    /// the conservative spectral guard. Invalid centre frequencies use 220 Hz.
    #[inline]
    pub fn process(
        &mut self,
        base_hz: f32,
        sample_rate: f32,
        trigger: bool,
        strength: f32,
        input: [f32; 2],
        params: &DisorderParams,
    ) -> [f32; 2] {
        let params = params.sanitized();
        let base_hz = bounded(base_hz, 220.0, 1.0, 20_000.0);
        let sample_rate = bounded(
            sample_rate,
            DEFAULT_SAMPLE_RATE,
            MIN_SAMPLE_RATE,
            MAX_SAMPLE_RATE,
        );
        self.prepare(base_hz, sample_rate, params);
        self.advance_pickups();

        self.rotate_diagonal();
        if params.coupling > 0.0 {
            // Strang palindrome across disjoint matchings. For a chain/ring
            // there are two groups; for the grid there are four.
            for group in 0..self.edge_groups.saturating_sub(1) {
                self.rotate_edges(group, self.edge_half);
            }
            self.rotate_edges(self.edge_groups - 1, self.edge_full);
            for group in (0..self.edge_groups - 1).rev() {
                self.rotate_edges(group, self.edge_half);
            }
        }
        self.rotate_diagonal();

        let strike = if trigger {
            f64::from(bounded(strength, 0.0, 0.0, 1.0)) * f64::from(params.strike_level)
        } else {
            0.0
        };
        let drive = f64::from(params.input_gain) * (1.0 - self.damping);
        let left = finite_input(input[0]) * drive + strike;
        let right = finite_input(input[1]) * drive;
        let mut output = [0.0_f64; 2];
        for site in 0..SITE_COUNT {
            self.real[site] = flush(
                self.damping * self.real[site]
                    + self.excitation[0][site] * left
                    + self.excitation[1][site] * right,
            );
            self.imag[site] = flush(self.damping * self.imag[site]);
            output[0] += self.pickups[0][site] * self.real[site];
            output[1] += self.pickups[1][site] * self.real[site];
        }
        [finite_output(output[0]), finite_output(output[1])]
    }

    /// Sum of squared complex amplitudes, for diagnostics/snapshots. It is not
    /// audio power at one pickup. Saturates only if the number exceeds f32::MAX.
    pub fn energy(&self) -> f32 {
        let mut energy = 0.0;
        for site in 0..SITE_COUNT {
            energy += self.real[site] * self.real[site] + self.imag[site] * self.imag[site];
        }
        finite_output(energy)
    }

    /// Site energies in the documented serpentine/address order. Hosts should
    /// take this snapshot at their telemetry rate, not copy it on every sample.
    pub fn site_energy(&self) -> [f32; SITE_COUNT] {
        core::array::from_fn(|site| {
            finite_output(self.real[site] * self.real[site] + self.imag[site] * self.imag[site])
        })
    }

    fn prepare(&mut self, base_hz: f32, sample_rate: f32, params: DisorderParams) {
        let old = self.cached;
        if old.is_some_and(|old| {
            old.params == params && old.base_hz == base_hz && old.sample_rate == sample_rate
        }) {
            return;
        }
        let seed_changed = old.is_none_or(|old| old.params.seed != params.seed);
        let topology_changed = old.is_none_or(|old| old.params.topology != params.topology);
        let rate_changed = old.is_none_or(|old| old.sample_rate != sample_rate);

        if seed_changed {
            let mut mean = 0.0;
            for (site, offset) in self.offsets.iter_mut().enumerate() {
                let bits = lowbias32(params.seed ^ (site as u32 + 1).wrapping_mul(0x9e37_79b9));
                *offset = 2.0 * f64::from(bits) / f64::from(u32::MAX) - 1.0;
                mean += *offset;
            }
            mean /= SITE_COUNT as f64;
            let mut peak = 0.0_f64;
            for offset in &mut self.offsets {
                *offset -= mean;
                peak = peak.max(offset.abs());
            }
            if peak > 0.0 {
                for offset in &mut self.offsets {
                    *offset /= peak;
                }
            }
        }
        if topology_changed {
            self.build_edges(params.topology);
        }
        if seed_changed
            || topology_changed
            || rate_changed
            || old.is_none_or(|old| {
                old.base_hz != base_hz
                    || old.params.coupling != params.coupling
                    || old.params.disorder != params.disorder
            })
        {
            let disorder = 0.4 * f64::from(params.disorder);
            let coupling = 0.3 * f64::from(params.coupling);
            let rate = f64::from(sample_rate);
            let centre = f64::from(base_hz).min(0.45 * rate / (1.0 + disorder + coupling));
            for site in 0..SITE_COUNT {
                let radians = PI * centre * (1.0 + disorder * self.offsets[site]) / rate;
                self.diagonal_half[site] = Rotation::new(radians);
            }
            let edge_radians = TAU * centre * coupling / (params.topology.maximum_degree() * rate);
            self.edge_half = Rotation::new(0.5 * edge_radians);
            self.edge_full = Rotation::new(edge_radians);
        }
        if rate_changed || old.is_none_or(|old| old.params.decay_s != params.decay_s) {
            // x <= ln(1000)/(8000 * .05) < .018. The finite Taylor sum is
            // considerably more accurate than the eventual f32 output.
            let x = -3.0 * LN_10 / (f64::from(sample_rate) * f64::from(params.decay_s));
            self.damping = exp_small_negative(x).clamp(0.0, 1.0);
        }
        if rate_changed {
            self.pickup_slew =
                1.0 - exp_small_negative(-1.0 / (PICKUP_SLEW_SECONDS * f64::from(sample_rate)));
        }
        if topology_changed
            || old.is_none_or(|old| {
                old.params.excite_position != params.excite_position
                    || old.params.excite_width != params.excite_width
            })
        {
            self.excitation[0] =
                spatial_weights(params.excite_position, params.excite_width, params.topology);
            self.excitation[1] = spatial_weights(
                1.0 - params.excite_position,
                params.excite_width,
                params.topology,
            );
        }
        if topology_changed
            || old.is_none_or(|old| {
                old.params.pickup_position != params.pickup_position
                    || old.params.pickup_spread != params.pickup_spread
            })
        {
            let half = 0.5 * params.pickup_spread;
            let left = (params.pickup_position - half).clamp(0.0, 1.0);
            let right = (params.pickup_position + half).clamp(0.0, 1.0);
            self.pickup_targets[0] = spatial_weights(left, 0.0, params.topology);
            self.pickup_targets[1] = spatial_weights(right, 0.0, params.topology);
            self.pickup_moving = true;
        }
        self.cached = Some(CachedControls {
            params,
            base_hz,
            sample_rate,
        });
    }

    #[inline]
    fn advance_pickups(&mut self) {
        if self.pickup_snap {
            self.pickups = self.pickup_targets;
            self.pickup_snap = false;
            self.pickup_moving = false;
        } else if self.pickup_moving {
            let mut largest_delta = 0.0_f64;
            for channel in 0..2 {
                for site in 0..SITE_COUNT {
                    let delta = self.pickup_targets[channel][site] - self.pickups[channel][site];
                    self.pickups[channel][site] += self.pickup_slew * delta;
                    largest_delta = largest_delta.max(delta.abs());
                }
            }
            if largest_delta <= PICKUP_SETTLED {
                self.pickups = self.pickup_targets;
                self.pickup_moving = false;
            }
        }
    }

    fn build_edges(&mut self, topology: Topology) {
        self.edges.fill(Edges::EMPTY);
        if topology == Topology::Grid {
            self.edge_groups = 4;
            for row in 0..ROWS {
                for col in 0..COLS - 1 {
                    self.edges[col % 2].push(grid_site(row, col), grid_site(row, col + 1));
                }
            }
            for row in 0..ROWS - 1 {
                for col in 0..COLS {
                    self.edges[2 + row % 2].push(grid_site(row, col), grid_site(row + 1, col));
                }
            }
        } else {
            self.edge_groups = 2;
            for site in 0..SITE_COUNT - 1 {
                self.edges[site % 2].push(site, site + 1);
            }
            if topology == Topology::Ring {
                self.edges[1].push(SITE_COUNT - 1, 0);
            }
        }
    }

    #[inline]
    fn rotate_diagonal(&mut self) {
        for site in 0..SITE_COUNT {
            let old_real = self.real[site];
            let old_imag = self.imag[site];
            let rotation = self.diagonal_half[site];
            self.real[site] = rotation.cos * old_real - rotation.sin * old_imag;
            self.imag[site] = rotation.sin * old_real + rotation.cos * old_imag;
        }
    }

    #[inline]
    fn rotate_edges(&mut self, group: usize, rotation: Rotation) {
        let edges = &self.edges[group];
        for pair in &edges.pairs[..edges.len] {
            let a = usize::from(pair[0]);
            let b = usize::from(pair[1]);
            let (ar, ai, br, bi) = (self.real[a], self.imag[a], self.real[b], self.imag[b]);
            // exp(i * angle * [[0,1],[1,0]]) on the two complex amplitudes.
            self.real[a] = rotation.cos * ar - rotation.sin * bi;
            self.imag[a] = rotation.cos * ai + rotation.sin * br;
            self.real[b] = rotation.cos * br - rotation.sin * ai;
            self.imag[b] = rotation.cos * bi + rotation.sin * ar;
        }
    }
}

#[inline]
fn bounded(value: f32, fallback: f32, low: f32, high: f32) -> f32 {
    if value.is_finite() {
        value.clamp(low, high)
    } else {
        fallback
    }
}

#[inline]
fn finite_input(value: f32) -> f64 {
    if value.is_finite() {
        f64::from(value)
    } else {
        0.0
    }
}

#[inline]
fn finite_output(value: f64) -> f32 {
    if value.is_finite() {
        value.clamp(-f64::from(f32::MAX), f64::from(f32::MAX)) as f32
    } else {
        0.0
    }
}

#[inline]
fn flush(value: f64) -> f64 {
    if value.is_finite() && value.abs() >= SILENCE {
        value
    } else {
        0.0
    }
}

const fn grid_site(row: usize, column: usize) -> usize {
    row * COLS
        + if row % 2 == 0 {
            column
        } else {
            COLS - 1 - column
        }
}

/// Bounded coefficient preparation only: callers use -0.025 <= x <= 0.
fn exp_small_negative(x: f64) -> f64 {
    let mut term = 1.0;
    let mut sum = 1.0;
    for n in 1..=10 {
        term *= x / f64::from(n);
        sum += term;
    }
    sum
}

fn spatial_weights(position: f32, width: f32, topology: Topology) -> [f64; SITE_COUNT] {
    let ring = topology == Topology::Ring;
    let length = if ring { SITE_COUNT } else { SITE_COUNT - 1 } as f64;
    let centre = f64::from(position) * length;
    let radius = 1.0 + f64::from(width) * (SITE_COUNT - 1) as f64;
    let mut weights = [0.0; SITE_COUNT];
    let mut norm_squared = 0.0;
    for (site, weight) in weights.iter_mut().enumerate() {
        let mut distance = (site as f64 - centre).abs();
        if ring {
            distance = distance.min(SITE_COUNT as f64 - distance);
        }
        *weight = (1.0 - distance / radius).max(0.0);
        norm_squared += *weight * *weight;
    }
    // At least one site lies within .5 of centre, so norm_squared is positive.
    // Four Newton steps from the exponent-based estimate reach f64 precision
    // across this fixed range (.5..32), without a libm dependency.
    let mut root = f64::from_bits((norm_squared.to_bits() >> 1) + 0x1ff8_0000_0000_0000);
    for _ in 0..4 {
        root = 0.5 * (root + norm_squared / root);
    }
    let inverse = 1.0 / root;
    for weight in &mut weights {
        *weight *= inverse;
    }
    weights
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_params_are_valid_and_all_covers_three_topologies() {
        assert!(DisorderParams::default().is_valid());
        assert_eq!(Topology::ALL.len(), 3);
    }

    #[test]
    fn is_valid_rejects_out_of_range_and_non_finite() {
        let bad_coupling = DisorderParams {
            coupling: 2.0,
            ..DisorderParams::default()
        };
        assert!(!bad_coupling.is_valid());
        let nan_decay = DisorderParams {
            decay_s: f32::NAN,
            ..DisorderParams::default()
        };
        assert!(!nan_decay.is_valid());
    }

    #[test]
    fn sanitized_clamps_out_of_range_values() {
        let p = DisorderParams {
            coupling: 5.0,
            disorder: -2.0,
            decay_s: 100.0,
            strike_level: -1.0,
            input_gain: 4.0,
            ..DisorderParams::default()
        }
        .sanitized();
        assert_eq!(p.coupling, 1.0);
        assert_eq!(p.disorder, 0.0);
        assert_eq!(p.decay_s, 20.0);
        assert_eq!(p.strike_level, 0.0);
        assert_eq!(p.input_gain, 2.0);
    }

    #[test]
    fn silent_process_keeps_zero_energy() {
        let params = DisorderParams::default();
        let mut body = DisorderResonator::default();
        for _ in 0..256 {
            let out = body.process(440.0, 48_000.0, false, 0.0, [0.0; 2], &params);
            assert!(out.iter().all(|v| v.is_finite()));
        }
        assert_eq!(body.energy(), 0.0);
    }

    #[test]
    fn process_with_extreme_base_hz_and_sample_rate_stays_finite() {
        let params = DisorderParams::default();
        let mut body = DisorderResonator::default();
        for &(hz, sr) in &[(-100.0_f32, 1.0_f32), (50_000.0, 10_000_000.0), (0.0, 0.0)] {
            for _ in 0..64 {
                let out = body.process(hz, sr, true, 1.0, [0.5; 2], &params);
                assert!(out.iter().all(|v| v.is_finite()));
            }
        }
        assert!(body.energy().is_finite());
    }

    #[test]
    fn reset_clears_energy_and_site_energy() {
        let params = DisorderParams::default();
        let mut body = DisorderResonator::default();
        body.process(440.0, 48_000.0, true, 1.0, [0.0; 2], &params);
        assert!(body.energy() > 0.0);
        body.reset();
        assert_eq!(body.energy(), 0.0);
        assert!(body.site_energy().iter().all(|&e| e == 0.0));
    }

    #[test]
    fn identical_inputs_produce_identical_outputs() {
        let params = DisorderParams::default();
        let mut a = DisorderResonator::default();
        let mut b = DisorderResonator::default();
        for i in 0..256 {
            let trigger = i % 17 == 0;
            let out_a = a.process(440.0, 48_000.0, trigger, 0.7, [0.25; 2], &params);
            let out_b = b.process(440.0, 48_000.0, trigger, 0.7, [0.25; 2], &params);
            assert_eq!(out_a, out_b);
        }
    }

    #[test]
    fn site_energy_is_finite_and_non_negative() {
        let params = DisorderParams::default();
        let mut body = DisorderResonator::default();
        for i in 0..128 {
            body.process(220.0, 44_100.0, i == 0, 1.0, [0.5; 2], &params);
        }
        let energies = body.site_energy();
        assert_eq!(energies.len(), SITE_COUNT);
        assert!(energies.iter().all(|&e| e.is_finite() && e >= 0.0));
    }

    fn params_at_site_zero() -> DisorderParams {
        DisorderParams {
            topology: Topology::Chain,
            excite_position: 0.0,
            excite_width: 0.0,
            pickup_position: 0.0,
            pickup_spread: 0.0,
            strike_level: 1.0,
            input_gain: 0.0,
            ..DisorderParams::default()
        }
    }

    fn energy_wide(body: &DisorderResonator) -> f64 {
        body.real
            .iter()
            .zip(&body.imag)
            .map(|(r, i)| r * r + i * i)
            .sum()
    }

    #[test]
    fn uncoupled_body_matches_a_damped_sinusoid_at_each_sample_rate() {
        let params = DisorderParams {
            coupling: 0.0,
            disorder: 0.0,
            ..params_at_site_zero()
        };
        for rate in [8_000.0, 44_100.0, 48_000.0, 96_000.0, 192_000.0, 384_000.0] {
            let mut body = DisorderResonator::default();
            for n in 0..4096 {
                let actual = body.process(440.0, rate, n == 0, 1.0, [0.0; 2], &params);
                let t = n as f64 / f64::from(rate);
                let expected =
                    (-3.0 * LN_10 * t / f64::from(params.decay_s)).exp() * (TAU * 440.0 * t).cos();
                assert!(
                    (f64::from(actual[0]) - expected).abs() < 1.0e-6,
                    "rate={rate}, n={n}"
                );
                assert_eq!(actual[0], actual[1]);
            }
        }
    }

    #[test]
    fn ring_uniform_and_alternating_modes_match_independent_coupled_frequencies() {
        let params = DisorderParams {
            topology: Topology::Ring,
            coupling: 0.8,
            disorder: 0.0,
            ..params_at_site_zero()
        };
        for rate in [44_100.0, 48_000.0, 96_000.0] {
            for parity in [1.0_f64, -1.0] {
                let mut body = DisorderResonator::default();
                let amplitude = 1.0 / (SITE_COUNT as f64).sqrt();
                for (site, value) in body.real.iter_mut().enumerate() {
                    *value = amplitude * if site % 2 == 0 { 1.0 } else { parity };
                }
                // Uniform and alternating vectors are eigenvectors of each
                // complete ring matching, with adjacency eigenvalues +2/-2.
                // Consequently these modes are exact even under the split.
                let frequency = 440.0 * (1.0 + parity * 0.3 * f64::from(params.coupling));
                for n in 1..=4096 {
                    let output = body.process(440.0, rate, false, 0.0, [0.0; 2], &params);
                    let t = n as f64 / f64::from(rate);
                    let envelope = (-3.0 * LN_10 * t / f64::from(params.decay_s)).exp();
                    let expected_real = amplitude * envelope * (TAU * frequency * t).cos();
                    let expected_imag = amplitude * envelope * (TAU * frequency * t).sin();
                    assert!((f64::from(output[0]) - expected_real).abs() < 1.0e-7);
                    assert!((body.real[0] - expected_real).abs() < 1.0e-10);
                    assert!((body.imag[0] - expected_imag).abs() < 1.0e-10);
                    assert!((body.real[1] - parity * expected_real).abs() < 1.0e-10);
                }
            }
        }
    }

    #[test]
    fn energy_obeys_rt60_across_topologies_and_sample_rates() {
        for topology in Topology::ALL {
            for rate in [8_000.0, 44_100.0, 48_000.0, 96_000.0] {
                let params = DisorderParams {
                    topology,
                    coupling: 1.0,
                    disorder: 1.0,
                    decay_s: 0.05,
                    ..params_at_site_zero()
                };
                let mut body = DisorderResonator::default();
                body.process(1_900.0, rate, true, 1.0, [0.0; 2], &params);
                let frames = (rate * params.decay_s).round() as usize;
                for _ in 0..frames {
                    body.process(1_900.0, rate, false, 0.0, [0.0; 2], &params);
                }
                let expected = (-6.0 * LN_10 * frames as f64
                    / (f64::from(rate) * f64::from(params.decay_s)))
                .exp();
                assert!((energy_wide(&body) / expected - 1.0).abs() < 1.0e-8);
            }
        }
    }

    #[test]
    fn homogeneous_evolution_is_contractive_under_live_structural_changes() {
        let mut params = params_at_site_zero();
        params.decay_s = 20.0;
        let mut body = DisorderResonator::default();
        body.process(400.0, 48_000.0, true, 1.0, [0.0; 2], &params);
        let mut previous = energy_wide(&body);
        for n in 0..5000 {
            params.topology = Topology::ALL[n % 3];
            params.seed = n as u32;
            params.coupling = (n % 31) as f32 / 30.0;
            params.disorder = (n % 17) as f32 / 16.0;
            body.process(
                20.0 + (n % 2000) as f32,
                48_000.0,
                false,
                0.0,
                [0.0; 2],
                &params,
            );
            let energy = energy_wide(&body);
            assert!(energy <= previous + 1.0e-12);
            previous = energy;
        }
        assert!(previous > 0.8, "structural changes must preserve the tail");
    }

    #[test]
    fn default_pickups_are_identical_and_centre_positioned() {
        let params = DisorderParams::default();
        assert_eq!(params.pickup_position, 0.5);
        assert_eq!(params.pickup_spread, 0.0);
        let mut body = DisorderResonator::default();
        let mut peak = 0.0_f32;
        for n in 0..10_000 {
            let output = body.process(261.625_58, 48_000.0, n == 0, 1.0, [0.0; 2], &params);
            assert_eq!(output[0].to_bits(), output[1].to_bits());
            peak = peak.max(output[0].abs());
        }
        assert!(peak > 1.0e-3);
    }

    #[test]
    fn stereo_inputs_are_independent_spatial_drives_without_averaging() {
        let params = DisorderParams {
            coupling: 0.0,
            disorder: 0.0,
            input_gain: 1.0,
            pickup_position: 0.5,
            pickup_spread: 1.0,
            ..params_at_site_zero()
        };
        let mut left = DisorderResonator::default();
        let mut right = DisorderResonator::default();
        let l = left.process(440.0, 48_000.0, false, 0.0, [1.0, 0.0], &params);
        let r = right.process(440.0, 48_000.0, false, 0.0, [0.0, 1.0], &params);
        assert!(l[0] > 0.0);
        assert_eq!(l[1], 0.0);
        assert_eq!(r[0], 0.0);
        assert_eq!(l[0], r[1]);
        let expected = 1.0 - (-3.0 * LN_10 / (48_000.0 * f64::from(params.decay_s))).exp();
        assert!((f64::from(l[0]) / expected - 1.0).abs() < 1.0e-6);
    }

    #[test]
    fn spatial_profiles_keep_strike_energy_and_pickup_norm_bounded() {
        for topology in Topology::ALL {
            for position in [0.0, 0.17, 0.5, 0.93, 1.0] {
                for width in [0.0, 0.1, 0.5, 1.0] {
                    let params = DisorderParams {
                        topology,
                        excite_position: position,
                        excite_width: width,
                        pickup_position: 0.5,
                        pickup_spread: 1.0,
                        ..params_at_site_zero()
                    };
                    let mut body = DisorderResonator::default();
                    let output = body.process(440.0, 48_000.0, true, 1.0, [0.0; 2], &params);
                    assert!((energy_wide(&body) - 1.0).abs() < 1.0e-12);
                    assert!(output.iter().all(|x| x.abs() <= 1.0 + 1.0e-6));
                }
            }
        }
    }

    #[test]
    fn changing_pickups_or_unforced_excitation_keeps_exact_state() {
        let params = params_at_site_zero();
        let mut original = DisorderResonator::default();
        original.process(440.0, 48_000.0, true, 1.0, [0.0; 2], &params);
        let mut changed = original.clone();
        let other = DisorderParams {
            excite_position: 0.8,
            excite_width: 0.9,
            pickup_position: 1.0,
            pickup_spread: 0.8,
            ..params
        };
        let a = original.process(440.0, 48_000.0, false, 0.0, [0.0; 2], &params);
        let b = changed.process(440.0, 48_000.0, false, 0.0, [0.0; 2], &other);
        assert_eq!(original.real, changed.real);
        assert_eq!(original.imag, changed.imag);
        assert_ne!(a, b);
    }

    #[test]
    fn a_large_pickup_edit_crossfades_in_seconds_without_changing_body_or_mono() {
        for rate in [8_000.0, 48_000.0, 96_000.0] {
            let params = DisorderParams {
                coupling: 0.0,
                disorder: 0.0,
                decay_s: 20.0,
                ..params_at_site_zero()
            };
            let mut moving = DisorderResonator::default();
            assert_eq!(
                moving.process(100.0, rate, true, 1.0, [0.0; 2], &params),
                [1.0; 2]
            );
            let mut fixed = moving.clone();
            let changed = DisorderParams {
                pickup_position: 1.0,
                ..params
            };
            let first = moving.process(100.0, rate, false, 0.0, [0.0; 2], &changed);
            let unchanged = fixed.process(100.0, rate, false, 0.0, [0.0; 2], &params);
            // An unsmoothed move would instantly output zero: the far site is
            // unexcited. This first sample still observes at least 97% of the
            // old site, even at the minimum supported sample rate.
            assert!(first[0] > 0.97 * unchanged[0]);
            assert!(first[0] < unchanged[0]);
            assert_eq!(first[0].to_bits(), first[1].to_bits());
            let frames = (f64::from(rate) * PICKUP_SLEW_SECONDS).round() as usize;
            for _ in 1..frames {
                let output = moving.process(100.0, rate, false, 0.0, [0.0; 2], &changed);
                fixed.process(100.0, rate, false, 0.0, [0.0; 2], &params);
                assert_eq!(output[0].to_bits(), output[1].to_bits());
            }
            // At one time constant, the old pickup has e^-1 weight, independently
            // of sample rate. Crossfading the observation leaves physical energy
            // and every complex state component exactly unchanged.
            assert!((moving.pickups[0][0] - (-1.0_f64).exp()).abs() < 1.0e-12);
            assert_eq!(moving.real, fixed.real);
            assert_eq!(moving.imag, fixed.imag);
            assert_eq!(moving.energy(), fixed.energy());
            assert!(moving.pickups[0].iter().map(|w| w * w).sum::<f64>() <= 1.0);
            for _ in 0..frames * 30 {
                moving.process(100.0, rate, false, 0.0, [0.0; 2], &changed);
            }
            assert!(!moving.pickup_moving);
            assert_eq!(moving.pickups, moving.pickup_targets);

            // Reset snaps to the new target, even if a previous pickup move was
            // unfinished, so the first strike at that target has its full level.
            moving.process(100.0, rate, false, 0.0, [0.0; 2], &params);
            moving.reset();
            let at_target = DisorderParams {
                excite_position: 1.0,
                ..changed
            };
            assert_eq!(
                moving.process(100.0, rate, true, 1.0, [0.0; 2], &at_target),
                [1.0; 2]
            );
        }
    }

    #[test]
    fn same_seed_is_repeatable_and_a_changed_seed_changes_the_sound() {
        let params = DisorderParams {
            disorder: 1.0,
            ..params_at_site_zero()
        };
        let other = DisorderParams {
            seed: params.seed.wrapping_add(1),
            ..params
        };
        let mut a = DisorderResonator::default();
        let mut b = DisorderResonator::default();
        let mut c = DisorderResonator::default();
        let mut difference = 0.0;
        for n in 0..4096 {
            let x = a.process(440.0, 48_000.0, n == 0, 1.0, [0.0; 2], &params);
            let y = b.process(440.0, 48_000.0, n == 0, 1.0, [0.0; 2], &params);
            let z = c.process(440.0, 48_000.0, n == 0, 1.0, [0.0; 2], &other);
            assert_eq!(x, y);
            difference += (x[0] - z[0]).abs();
        }
        assert!(difference > 1.0);
    }

    #[test]
    fn coefficient_ranges_and_disjoint_matchings_hold_for_every_topology() {
        for topology in Topology::ALL {
            let mut body = DisorderResonator::default();
            let params = DisorderParams {
                topology,
                coupling: 1.0,
                disorder: 1.0,
                ..DisorderParams::default()
            };
            body.process(20_000.0, 8_000.0, false, 0.0, [0.0; 2], &params);
            let mut count = 0;
            let mut degree = [0; SITE_COUNT];
            for edges in &body.edges[..body.edge_groups] {
                let mut visited = [false; SITE_COUNT];
                for pair in &edges.pairs[..edges.len] {
                    for &site in pair {
                        let site = usize::from(site);
                        assert!(!visited[site]);
                        visited[site] = true;
                        degree[site] += 1;
                    }
                    count += 1;
                }
            }
            assert_eq!(
                count,
                match topology {
                    Topology::Chain => 31,
                    Topology::Ring => 32,
                    Topology::Grid => 52,
                }
            );
            assert!(degree
                .iter()
                .all(|&n| n as f64 <= topology.maximum_degree()));
            assert!(body.offsets.iter().all(|x| x.abs() <= 1.0));
            assert!(body.offsets.iter().sum::<f64>().abs() < 1.0e-12);
            for rotation in body
                .diagonal_half
                .iter()
                .chain([&body.edge_half, &body.edge_full])
            {
                assert!(
                    (rotation.cos * rotation.cos + rotation.sin * rotation.sin - 1.0).abs()
                        < 5.0e-16
                );
            }
        }
    }

    #[test]
    fn controls_and_invalid_values_cannot_spontaneously_excite_a_silent_body() {
        let mut body = DisorderResonator::default();
        let mut params = DisorderParams::default();
        for n in 0..100 {
            params.seed = n;
            params.topology = Topology::ALL[n as usize % 3];
            params.pickup_spread = if n % 2 == 0 { 1.0 } else { f32::NAN };
            params.coupling = f32::INFINITY;
            let output = body.process(
                f32::NAN,
                f32::NEG_INFINITY,
                false,
                f32::INFINITY,
                [f32::NAN, f32::INFINITY],
                &params,
            );
            assert_eq!(output, [0.0; 2]);
            assert_eq!(body.energy(), 0.0);
            assert!(params.sanitized().is_valid());
        }
    }

    #[test]
    fn continuous_and_extreme_inputs_remain_finite_without_normal_audio_clipping() {
        let params = DisorderParams {
            input_gain: 2.0,
            decay_s: 20.0,
            ..params_at_site_zero()
        };
        let mut body = DisorderResonator::default();
        for n in 0..5000 {
            let input = if n % 3 == 0 {
                [f32::MAX, -f32::MAX]
            } else {
                [1.0, -1.0]
            };
            let output = body.process(440.0, 384_000.0, n % 127 == 0, 1.0, input, &params);
            assert!(output.iter().all(|x| x.is_finite()));
            assert!(body.energy().is_finite());
            assert!(body.site_energy().iter().all(|x| x.is_finite()));
        }
        // Two phase-aligned strikes at zero elapsed state phase are additive;
        // amplitudes above one are not secretly hard-clipped.
        let mut body = DisorderResonator::default();
        let params = DisorderParams {
            coupling: 0.0,
            disorder: 0.0,
            ..params_at_site_zero()
        };
        body.process(1.0, 48_000.0, true, 1.0, [0.0; 2], &params);
        let output = body.process(1.0, 48_000.0, true, 1.0, [0.0; 2], &params);
        assert!(output[0] > 1.9);
    }

    #[test]
    fn long_tail_decays_and_reset_is_silent() {
        let params = DisorderParams {
            decay_s: 0.05,
            ..params_at_site_zero()
        };
        let mut body = DisorderResonator::default();
        body.process(440.0, 8_000.0, true, 1.0, [0.0; 2], &params);
        for _ in 0..48_000 {
            body.process(440.0, 8_000.0, false, 0.0, [0.0; 2], &params);
        }
        assert_eq!(body.energy(), 0.0);
        body.process(440.0, 8_000.0, true, 1.0, [0.0; 2], &params);
        assert!(body.energy() > 0.0);
        body.reset();
        assert_eq!(
            body.process(440.0, 8_000.0, false, 0.0, [0.0; 2], &params),
            [0.0; 2]
        );
    }
}
