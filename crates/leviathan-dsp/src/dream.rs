//! Sixteen clocked V/oct samples, with a bounded, deterministic counterphrase.
#[derive(Clone, Copy, Default)]
pub struct Dream {
    notes: [i8; 16],
    len: usize,
    pos: usize,
    answer: [i8; 16],
    ready: usize,
    high: [bool; 4],
    held: i8,
    pub sleeping: bool,
    pub playing: bool,
}

impl Dream {
    // Aim for contrary motion. First prefer a new directed edge, then
    // proximity to the target. Scan in phrase order to break ties.
    fn next(&self) -> i8 {
        let notes = &self.notes[..self.len];
        let here = if self.ready == 0 {
            notes[self.len - 1]
        } else {
            self.answer[self.ready - 1]
        };
        let target =
            here as i16 + notes[self.ready] as i16 - notes[(self.ready + 1) % self.len] as i16;
        let mut best = (true, i16::MAX);
        let mut chosen = here;
        for (i, &n) in notes.iter().enumerate() {
            if n == here {
                continue;
            }
            let known = (0..self.len).any(|j| notes[j] == here && notes[(j + 1) % self.len] == n);
            // A converged source otherwise tends to alternate two neighbors.
            let mut cost_semi = (target - n as i16).abs();
            let mut prev = notes[self.len - 1];
            for &to in &self.answer[..self.ready] {
                if to == n {
                    cost_semi += if prev == here { 16 } else { 4 };
                }
                prev = to;
            }
            let cost = (known, cost_semi);
            if cost < best {
                best = cost;
                chosen = notes[i];
            }
        }
        chosen
    }
    /// Gates in order: clock, sleep, recall, forget. Returns held V/oct.
    pub fn step(&mut self, v: f32, gates: [f32; 4], auto: bool) -> f32 {
        let mut edge = [false; 4];
        for (i, g) in gates.into_iter().enumerate() {
            let was = self.high[i];
            self.high[i] = g >= 1. || (was && g > 0.1);
            edge[i] = self.high[i] && !was;
        }
        let [clock, sleep, recall, forget] = edge;
        if forget {
            *self = Self {
                high: self.high,
                ..Self::default()
            };
        } else {
            if sleep && self.len > 0 {
                self.sleeping = true;
                self.playing = false;
            }
            if recall && self.len > 0 {
                self.sleeping = false;
                self.playing = true;
                self.pos = 0;
                self.held = self.notes[self.len - 1];
            }
            // Spread incubation over idle samples. An immediate recall can
            // still supply its first note on the same edge.
            if self.sleeping && self.ready < self.len {
                self.answer[self.ready] = self.next();
                self.ready += 1;
            }
            if clock && !self.sleeping {
                if auto && !self.playing && self.len == 16 {
                    self.playing = true;
                    self.pos = 0;
                } else if auto && self.playing && self.pos == self.len {
                    self.playing = false;
                    self.len = 0;
                }
                if self.playing {
                    if self.pos == self.len {
                        self.pos = 0;
                        self.held = self.notes[self.len - 1];
                    }
                    if self.ready <= self.pos {
                        self.answer[self.ready] = self.next();
                        self.ready += 1;
                    }
                    self.held = self.answer[self.pos];
                    self.pos += 1;
                } else {
                    self.ready = 0;
                    let x = if v.is_finite() {
                        v.clamp(-5., 5.) * 12.
                    } else {
                        0.
                    };
                    self.held = (x + if x < 0. { -0.5 } else { 0.5 }) as i8;
                    if self.len == 16 {
                        self.notes.rotate_left(1);
                    } else {
                        self.len += 1;
                    }
                    self.notes[self.len - 1] = self.held;
                }
            }
        }
        self.held as f32 / 12.
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn tick(d: &mut Dream, n: i8, auto: bool) -> i8 {
        d.step(0., [0.; 4], auto);
        (12. * d.step(n as f32 / 12., [10., 0., 0., 0.], auto)).round() as i8
    }
    #[test]
    fn novel_edge_and_replay() {
        let mut d = Dream::default();
        for n in [0, 3, 5, 7] {
            assert_eq!(tick(&mut d, n, false), n);
        }
        d.step(0., [0., 10., 0., 0.], false);
        assert_eq!(tick(&mut d, -12, false), 7);
        d.step(0., [0.; 4], false);
        assert_eq!(d.ready, 4);
        for _ in 0..2 {
            d.step(0., [0., 0., 10., 0.], false);
            let result = [0; 4].map(|_| tick(&mut d, -12, false));
            assert_eq!(result, [3, 0, 5, 3]);
        }
        assert_eq!(d.step(1., [10.; 4], true), 0.);
        assert_eq!(d.len, 0);
        assert_eq!(d.step(1., [10.; 4], true), 0.);
    }
    #[test]
    fn alternates_on_edges() {
        let mut d = Dream::default();
        for _ in 0..16 {
            assert_eq!(tick(&mut d, -3, true), -3);
        }
        for _ in 0..16 {
            assert_eq!(tick(&mut d, 12, true), -3);
            assert!(d.playing);
        }
        assert_eq!(tick(&mut d, 12, true), 12);
        assert!(!d.playing);
    }
}
