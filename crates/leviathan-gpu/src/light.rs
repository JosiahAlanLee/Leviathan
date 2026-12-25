//! Two-dimensional light transport: lamps, shadows and light inside bodies.
//!
//! The method is Orion Reed's reciprocal holographic radiance cascades
//! (<https://orionreed.github.io/radiance/reciprocal-hrc/>), after Freeman, Sannikov and
//! Margel (arXiv:2505.02041). This is an original implementation written from the
//! derivation in Don Park's `rhrc-ts` (`docs/algorithm.md`, MIT).
//!
//! Short rays join into rays twice as long until they cross the grid. Running the same
//! tree backwards then hands every cell the light arriving along all of them. The work
//! depends on the grid alone, never on how many lamps or bodies there are.
use core::f64::consts::{PI, TAU};

pub const LIGHT_WGSL: &str = include_str!("light.wgsl");

/// Mean lengths of the leaf rays of rise 0 and ±1, tuned by the method's author.
const CHORDS: [f64; 2] = [0.960_433_87, 1.358_258_6];

/// Rays start at one column and double, so the grid is a power of two.
pub const SIZES: [u32; 3] = [128, 256, 512];
pub const RAY_BYTES: u64 = 20;
pub const ADJOINT_BYTES: u64 = 12;

/// Slots for the rays of `length` columns: blocks × rises × start rows.
pub fn rays(n: u32, length: u32) -> u32 {
    n / length * (2 * length + 1) * (n + length)
}

/// Bytes the solver keeps on the GPU for an `n` × `n` grid.
pub fn storage(n: u32) -> u64 {
    let levels = levels(n).map(|l| u64::from(rays(n, l)) * RAY_BYTES).sum::<u64>();
    let adjoints = 2 * u64::from(rays(n, 1).max(rays(n, n / 2))) * ADJOINT_BYTES;
    // Per cell: 48 bytes of matter, 16 of emission, 16 of light and an 8-byte picture.
    levels + adjoints + u64::from(n) * u64::from(n) * 88 + tables_len(n) as u64 * 16
}

/// Lengths of the stored rays. Those of length `n` are never needed themselves.
pub fn levels(n: u32) -> impl DoubleEndedIterator<Item = u32> + ExactSizeIterator {
    (0..n.ilog2()).map(|i| 1 << i)
}

/// Where the cone weights of rays of `length` begin in the table.
pub fn cone_offset(length: u32) -> u32 {
    2 * (length - 1) + length.ilog2()
}

fn tables_len(n: u32) -> usize {
    (cone_offset(2 * n) + 4 * (2 * n + 1)) as usize
}

/// Light from beyond the picture. Radiances are linear.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Outside {
    /// Looking straight up, and straight down.
    pub sky: [[f32; 3]; 2],
    /// Mean light the sun adds to open space.
    pub sun: [f32; 3],
    /// Towards the sun, in radians: 0 is right, a quarter turn is overhead.
    pub sun_angle: f32,
    /// The angle the sun covers. Wider suns cast softer shadows.
    pub sun_size: f32,
}

impl Outside {
    /// Radiance seen when looking along a direction whose `y` points down.
    fn looking(&self, x: f64, y: f64) -> [f64; 3] {
        let length = x.hypot(y);
        let up = 0.5 - 0.5 * y / length;
        let size = f64::from(self.sun_size).clamp(0.02, PI);
        let off = ((-y).atan2(x) - f64::from(self.sun_angle) + PI).rem_euclid(TAU) - PI;
        // A disc with a soft rim, so a moving sun never steps from ray to ray.
        let rim = size * 0.25;
        let disc = ((size * 0.5 + rim * 0.5 - off.abs()) / rim).clamp(0.0, 1.0);
        std::array::from_fn(|c| {
            let sky = f64::from(self.sky[1][c]) * (1.0 - up) + f64::from(self.sky[0][c]) * up;
            sky + f64::from(self.sun[c]) * disc * TAU / size
        })
    }
}

/// Cone weights for every ray length, then the light entering each longest ray at its
/// two ends, for both orientations. Laid out as the shader reads it.
pub fn tables(n: u32, outside: &Outside) -> Vec<[f32; 4]> {
    let size = n as i32;
    let span = (2 * n + 1) as usize;
    let mut top = vec![0.0_f64; span];
    let mut ends = vec![[[[0.0_f64; 3]; 2]; 2]; span];
    // Every line of slope s belongs to the two nearest rises, in proportion.
    const STEPS: i32 = 24;
    for cell in -size..size {
        for step in 0..STEPS {
            let t = (f64::from(step) + 0.5) / f64::from(STEPS);
            let s = (f64::from(cell) + t) / f64::from(n);
            let chord = CHORDS[0] + (CHORDS[1] - CHORDS[0]) * s.abs();
            let weight = 1.0 / (f64::from(STEPS) * f64::from(n) * (1.0 + s * s) * chord);
            // [orientation][front, back]
            let seen = [
                [outside.looking(1.0, s), outside.looking(-1.0, -s)],
                [outside.looking(s, 1.0), outside.looking(-s, -1.0)],
            ];
            for (rise, share) in [(cell, 1.0 - t), (cell + 1, t)] {
                let at = (rise + size) as usize;
                top[at] += weight * share;
                for (sum, light) in ends[at].iter_mut().flatten().flatten().zip(seen.iter().flatten().flatten()) {
                    *sum += weight * share * light;
                }
            }
        }
    }
    let mut out = vec![[0.0; 4]; tables_len(n)];
    let mut cone = top;
    let mut length = n;
    loop {
        for (at, weight) in cone.iter().enumerate() {
            out[cone_offset(length) as usize + at][0] = *weight as f32;
        }
        if length == 1 { break; }
        // A ray of rise R splits into halves of rise R/2, or half of the time each way
        // for an odd R.
        let half = (length / 2) as i32;
        let whole = |rise: i32| cone.get(usize::try_from(rise + 2 * half).ok()?).copied();
        let next = (-half..=half).map(|a| {
            whole(2 * a).unwrap_or(0.0) + 0.5 * (whole(2 * a + 1).unwrap_or(0.0) + whole(2 * a - 1).unwrap_or(0.0))
        }).collect();
        cone = next;
        length /= 2;
    }
    let base = cone_offset(2 * n) as usize;
    for (at, ends) in ends.iter().enumerate() {
        for (orientation, ends) in ends.iter().enumerate() {
            for (end, light) in ends.iter().enumerate() {
                let slot = &mut out[base + (orientation * span + at) * 2 + end];
                for c in 0..3 { slot[c] = light[c] as f32; }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cell_in_open_space_sees_a_whole_circle() {
        for n in [8, 128, 512] {
            let table = tables(n, &Outside { sky: [[1.0; 3]; 2], ..Default::default() });
            // Four quarter turns: two orientations, each seen from both ends.
            let leaves: f64 = (0..3).map(|a| f64::from(table[cone_offset(1) as usize + a][0]) * CHORDS[usize::from(a != 1)]).sum();
            assert!((4.0 * leaves - TAU).abs() < 1e-4, "{n}: {leaves}");
            // A uniform sky enters each ray as exactly its cone.
            let base = cone_offset(2 * n) as usize;
            for at in 0..(2 * n + 1) as usize {
                let cone = table[cone_offset(n) as usize + at][0];
                for entry in [base + at * 2, base + at * 2 + 1, base + (at + (2 * n + 1) as usize) * 2] {
                    assert!((table[entry][1] - cone).abs() < 1e-7);
                }
            }
            assert_eq!(table.len(), base + 4 * (2 * n + 1) as usize);
        }
    }

    #[test]
    fn the_sun_adds_the_same_light_from_every_direction() {
        for degrees in (0..360).step_by(15) {
            let sun = Outside { sun: [1.0, 0.5, 0.0], sun_angle: (degrees as f32).to_radians(), sun_size: 0.1, ..Default::default() };
            let mut total = [0.0; 3];
            const LINES: usize = 20_000;
            for i in 0..LINES {
                let a = TAU * (i as f64 + 0.5) / LINES as f64;
                for (sum, light) in total.iter_mut().zip(sun.looking(a.cos(), -a.sin())) { *sum += light / LINES as f64; }
            }
            // The rim is centred on the edge, so the disc keeps its area.
            assert!((total[0] - 1.0).abs() < 0.01 && (total[1] - 0.5).abs() < 0.01 && total[2] == 0.0, "{degrees}: {total:?}");
        }
        // Overhead is up: light comes from a direction whose y is negative.
        let noon = Outside { sun: [1.0; 3], sun_angle: core::f32::consts::FRAC_PI_2, sun_size: 0.1, ..Default::default() };
        assert!(noon.looking(0.0, -1.0)[0] > 1.0 && noon.looking(0.0, 1.0)[0] == 0.0);
    }

    #[test]
    fn storage_fits_the_graph_budget() {
        assert_eq!(levels(8).collect::<Vec<_>>(), [1, 2, 4]);
        assert!(SIZES.iter().all(|n| n.is_power_of_two()));
        assert!(storage(512) < 176 << 20, "{}", storage(512) >> 20);
        // Every level stays inside the 128 MiB that any adapter lets one buffer bind.
        assert!(levels(512).all(|l| u64::from(rays(512, l)) * RAY_BYTES < 128 << 20));
    }
}
