// SPDX-License-Identifier: BSD-3-Clause
//! Seeded six-line casts and additive magic-square banks. Fixed storage only.
use crate::{
    bytebus_lab::SchmittGate,
    seance::{exp2_f32, sin_cos_turns},
};
// Row-major cell of each successive harmonic. Siamese, complemented diagonals,
// and the quadrant exchange construction (order six).
const CELLS: [&[u8]; 7] = [
    &[1, 8, 3, 6, 4, 2, 5, 0, 7],
    &[3, 13, 14, 0, 8, 6, 5, 11, 4, 10, 9, 7, 15, 1, 2, 12],
    &[
        2, 23, 19, 10, 6, 11, 7, 3, 24, 15, 20, 16, 12, 8, 4, 9, 0, 21, 17, 13, 18, 14, 5, 1, 22,
    ],
    &[
        1, 14, 6, 30, 25, 2, 8, 18, 13, 22, 35, 27, 33, 28, 23, 29, 21, 34, 4, 17, 9, 15, 10, 5,
        11, 3, 16, 19, 32, 24, 12, 7, 20, 26, 0, 31,
    ],
    &[
        3, 46, 40, 34, 21, 15, 9, 16, 10, 4, 47, 41, 28, 22, 29, 23, 17, 11, 5, 48, 35, 42, 36, 30,
        24, 18, 12, 6, 13, 0, 43, 37, 31, 25, 19, 26, 20, 7, 1, 44, 38, 32, 39, 33, 27, 14, 8, 2,
        45,
    ],
    &[
        63, 1, 2, 60, 59, 5, 6, 56, 8, 54, 53, 11, 12, 50, 49, 15, 16, 46, 45, 19, 20, 42, 41, 23,
        39, 25, 26, 36, 35, 29, 30, 32, 31, 33, 34, 28, 27, 37, 38, 24, 40, 22, 21, 43, 44, 18, 17,
        47, 48, 14, 13, 51, 52, 10, 9, 55, 7, 57, 58, 4, 3, 61, 62, 0,
    ],
    &[
        4, 77, 69, 61, 53, 36, 28, 20, 12, 21, 13, 5, 78, 70, 62, 45, 37, 29, 38, 30, 22, 14, 6,
        79, 71, 54, 46, 55, 47, 39, 31, 23, 15, 7, 80, 63, 72, 64, 56, 48, 40, 32, 24, 16, 8, 17,
        0, 73, 65, 57, 49, 41, 33, 25, 34, 26, 9, 1, 74, 66, 58, 50, 42, 51, 43, 35, 18, 10, 2, 75,
        67, 59, 68, 60, 52, 44, 27, 19, 11, 3, 76,
    ],
];
#[derive(Clone, Copy, Debug, Default)]
pub struct Yarrow {
    rng: u32,
    key: Option<(u32, u8, bool)>,
    clock: SchmittGate,
    reset: SchmittGate,
    pub present: u8,
    pub future: u8,
    pub tick: bool,
}
impl Yarrow {
    fn draw(&mut self) -> u8 {
        self.rng = self.rng.wrapping_mul(1664525).wrapping_add(1013904223);
        (self.rng >> 28) as u8
    }
    pub fn change(&self) -> u8 {
        self.present ^ self.future
    }
    /// Mode 0 oracle, 1 mutation, 2 passage. Reset immediately publishes cast one.
    pub fn step(&mut self, seed: u32, mode: u8, coins: bool, clock: f32, reset: f32) {
        let rising = self.clock.step(clock).1;
        let restart = self.reset.step(reset).1 || self.key != Some((seed, mode, coins));
        self.tick = restart || rising;
        if !self.tick {
            return;
        }
        if restart {
            self.rng = seed;
            self.key = Some((seed, mode, coins));
        }
        if mode == 2 && !restart && self.change() != 0 {
            self.present ^= 1 << self.change().trailing_zeros();
            return;
        }
        let mutate = mode == 1 && !restart;
        self.present = if mutate { self.future } else { 0 };
        self.future = 0;
        for i in 0..6 {
            let bit = 1 << i;
            let r = self.draw();
            if !mutate && (4..12).contains(&r) {
                self.present |= bit
            }
            let yang = self.present & bit != 0;
            let moving = if mutate {
                r < if coins {
                    4
                } else if yang {
                    6
                } else {
                    2
                }
            } else if coins {
                (2..6).contains(&r)
            } else {
                (3..7).contains(&r)
            };
            if yang != moving {
                self.future |= bit
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Kamea {
    phase: f32,
    shift: f32,
    levels: [f32; 6],
}
#[derive(Clone, Copy, Debug)]
pub struct Tone {
    pub order: u8,
    pub scan: f32,
    pub columns: bool,
    pub offset: f32,
    pub morph: f32,
    pub pitch: f32,
    pub present: u8,
    pub future: u8,
}
impl Kamea {
    /// V/oct relative to C4. Offset in fundamental units. Six raw bank sums
    /// are normalized before mixing. No gain compensation for missing partials.
    pub fn step(&mut self, t: Tone, sr: f32) -> [f32; 6] {
        let n = t.order.clamp(3, 9) as usize;
        let dt = 261.62555 * exp2_f32(t.pitch.clamp(-10., 6.)) / sr.max(1.);
        let offset = t.offset.clamp(0., 1.);
        self.phase = (self.phase + dt) % 1.;
        self.shift = (self.shift + dt * offset) % 1.;
        let (s, c) = sin_cos_turns(self.phase);
        let (mut y, mut x) = sin_cos_turns(self.shift);
        let mut rows = [0.; 9];
        let mut banks = [0.; 6];
        for (h, &cell) in CELLS[n - 3].iter().enumerate() {
            let freq = dt * (h as f32 + 1. + offset);
            if freq >= 0.5 {
                break;
            }
            (x, y) = (x * c - y * s, y * c + x * s);
            let v = y * ((0.5 - freq) * 20.).min(1.);
            let r = cell as usize / n;
            let col = cell as usize % n;
            rows[if t.columns { col } else { r }] += v;
            if r == col {
                banks[4] += v
            }
            if r + col == n - 1 {
                banks[5] += v
            }
        }
        let pos = t.scan.clamp(0., 1.) * n as f32;
        let a = pos as usize;
        let f = pos - a as f32;
        for (i, b) in banks.iter_mut().enumerate() {
            if i < 4 {
                *b = rows[(a + i) % n] * (1. - f) + rows[(a + i + 1) % n] * f
            }
            let p = ((t.present >> i) & 1) as f32;
            let q = ((t.future >> i) & 1) as f32;
            let target = 0.06 + 0.94 * (p + (q - p) * t.morph.clamp(0., 1.));
            self.levels[i] += (target - self.levels[i]) * (300. / sr.max(1.)).min(1.);
            *b *= self.levels[i] / n as f32;
        }
        banks
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn magic() {
        for (k, cells) in CELLS.iter().enumerate() {
            let n = k + 3;
            let mut sums = [0; 20];
            let mut seen = [false; 81];
            for (h, &cell) in cells.iter().enumerate() {
                let j = cell as usize;
                assert!(!seen[j]);
                seen[j] = true;
                let (r, c) = (j / n, j % n);
                sums[r] += h + 1;
                sums[n + c] += h + 1;
                if r == c {
                    sums[2 * n] += h + 1
                }
                if r + c == n - 1 {
                    sums[2 * n + 1] += h + 1
                }
            }
            assert!(sums[..2 * n + 2].iter().all(|&v| v == n * (n * n + 1) / 2));
        }
    }
    #[test]
    fn transitions() {
        for mode in 0..3 {
            let mut y = Yarrow::default();
            y.step(42, mode, false, 0., 0.);
            let pair = (y.present, y.future);
            assert_eq!(pair, (21, 12));
            for _ in 0..100 {
                let before = y;
                y.step(42, mode, false, 10., 0.);
                if mode == 1 {
                    assert_eq!(y.present, before.future)
                }
                if mode == 2 && before.change() != 0 {
                    assert_eq!(y.change().count_ones() + 1, before.change().count_ones())
                }
                y.step(42, mode, false, 10., 0.);
                assert!(!y.tick);
                y.step(42, mode, false, 0., 0.);
            }
            y.step(42, mode, false, 10., 10.);
            assert_eq!((y.present, y.future), pair);
        }
    }
    #[test]
    fn yarrow_present_future_stay_within_six_bits() {
        for mode in 0..3 {
            let mut y = Yarrow::default();
            for i in 0..50 {
                y.step(i * 7 + 1, mode, i % 2 == 0, if i % 3 == 0 { 10. } else { 0. }, 0.);
                assert_eq!(y.present & !0x3F, 0);
                assert_eq!(y.future & !0x3F, 0);
            }
        }
    }
    #[test]
    fn yarrow_same_inputs_deterministic() {
        let mut a = Yarrow::default();
        let mut b = Yarrow::default();
        for i in 0..20 {
            let seed = i * 13 + 5;
            let mode = (i % 3) as u8;
            let coins = i % 2 == 0;
            let clock = if i % 2 == 0 { 10. } else { 0. };
            a.step(seed, mode, coins, clock, 0.);
            b.step(seed, mode, coins, clock, 0.);
            assert_eq!(a.present, b.present);
            assert_eq!(a.future, b.future);
            assert_eq!(a.tick, b.tick);
        }
    }
    #[test]
    fn yarrow_reset_restarts_from_initial_state() {
        let mut y = Yarrow::default();
        y.step(7, 0, false, 0., 0.);
        let initial = (y.present, y.future);
        for _ in 0..10 {
            y.step(7, 0, false, 10., 0.);
            y.step(7, 0, false, 0., 0.);
        }
        y.step(7, 0, false, 10., 10.);
        assert_eq!((y.present, y.future), initial);
    }
    #[test]
    fn kamea_output_finite_and_deterministic() {
        let tone = Tone {
            order: 6,
            scan: 0.4,
            columns: false,
            offset: 0.5,
            morph: 0.5,
            pitch: 0.0,
            present: 0x21,
            future: 0x12,
        };
        let mut k1 = Kamea::default();
        let mut k2 = Kamea::default();
        for _ in 0..20 {
            let o1 = k1.step(tone, 48000.);
            let o2 = k2.step(tone, 48000.);
            assert_eq!(o1, o2);
            for v in o1 {
                assert!(v.is_finite());
            }
        }
    }
    #[test]
    fn kamea_zero_sample_rate_stays_finite() {
        let mut k = Kamea::default();
        let tone = Tone {
            order: 5,
            scan: 0.5,
            columns: true,
            offset: 0.5,
            morph: 0.5,
            pitch: 2.0,
            present: 0x3F,
            future: 0,
        };
        for _ in 0..10 {
            let out = k.step(tone, 0.);
            for v in out {
                assert!(v.is_finite());
            }
        }
    }
    #[test]
    fn kamea_out_of_range_order_clamped_and_finite() {
        let mut k = Kamea::default();
        for order in [0u8, 1, 2, 3, 9, 10, 255] {
            let tone = Tone {
                order,
                scan: 1.5,
                columns: false,
                offset: -1.0,
                morph: 2.0,
                pitch: -20.0,
                present: 0x3F,
                future: 0x3F,
            };
            let out = k.step(tone, 44100.);
            for v in out {
                assert!(v.is_finite());
            }
        }
    }
    #[test]
    fn kamea_levels_settle_toward_target() {
        let mut k = Kamea::default();
        let tone = Tone {
            order: 4,
            scan: 0.0,
            columns: false,
            offset: 0.0,
            morph: 1.0,
            pitch: 0.0,
            present: 0,
            future: 0x3F,
        };
        let mut prev = k.step(tone, 48000.);
        for _ in 0..200 {
            let out = k.step(tone, 48000.);
            for v in out {
                assert!(v.is_finite());
            }
            prev = out;
        }
        // levels should not oscillate unboundedly; output bounded by ~6/n
        for v in prev {
            assert!(v.abs() < 10.);
        }
    }
}
