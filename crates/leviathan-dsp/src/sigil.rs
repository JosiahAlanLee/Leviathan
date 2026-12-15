//! Clocked Air name paths. See docs/SIGIL.md for the reading convention.
use crate::watchtower::{lookup, Tick, Watchtower};
pub const NAMES: [&str; 8] = ["CZNS", "XCZ", "TOTT", "ATO", "SIAS", "RSI", "FMND", "PFM"];
/// Cell identifiers 0..155 are Air. 156..160 are EXARP.
pub fn point(path: u8, reverse: bool, phase: u8) -> (u8, u8) {
    let row = (path & 7) / 2;
    let short = path & 1 != 0;
    let length = if short { 3 } else { 4 };
    let p = phase % length;
    let i = if reverse { length - 1 - p } else { p };
    let start = 24 + 12 * row;
    if short && i == 0 {
        return (157 + row, b"EXARP"[row as usize + 1] - b'A');
    }
    let col = if short {
        i - 1
    } else {
        [0, 1, 3, 4][i as usize]
    };
    let cell = start + col;
    (cell, lookup(0, 0, cell))
}
#[derive(Clone, Copy, Default)]
pub struct Reader {
    pub tower: Watchtower,
    phase: u8,
    pub cell: u8,
    pub letter: u8,
    pub sum: u8,
}
impl Reader {
    pub fn step(&mut self, path: u8, reverse: bool, v: f32, clock: f32, reset: f32, word: u8) {
        let p = self.phase;
        let tick = self.tower.step_mapped(v, clock, reset, |w| {
            w.wrapping_add(point(path, reverse, p).1)
        });
        match tick {
            Tick::Held => (),
            Tick::Reset => {
                self.phase = 0;
                self.cell = 0;
                self.letter = 0;
                self.sum = 0;
            }
            Tick::Advance => {
                self.phase = (p + 1) % 12;
                (self.cell, self.letter) = point(path, reverse, p);
                self.sum = word.wrapping_add(self.letter);
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn read_both_ways() {
        for (path, name) in NAMES.iter().enumerate() {
            for (i, b) in name.bytes().enumerate() {
                assert_eq!(point(path as u8, false, i as u8).1, b - b'A');
                assert_eq!(
                    point(path as u8, true, (name.len() - 1 - i) as u8).1,
                    b - b'A'
                );
            }
        }
    }
    #[test]
    fn phase_crosses_phrases_and_reset_wins() {
        let mut r = Reader::default();
        for i in 0..48 {
            r.step(1, false, 0., 0., 0., 0);
            r.step(1, false, 0., 10., 0., 255);
            assert_eq!(r.cell, [157, 24, 25][i % 3]);
            assert_eq!(r.sum, r.letter.wrapping_sub(1));
            assert_eq!(r.tower.start, i % 16 == 0);
            r.step(1, true, 1., 10., 0., 3);
            assert_eq!(r.cell, [157, 24, 25][i % 3]);
        }
        r.step(1, false, 0., 10., 10., 0);
        assert_eq!(r.cell, 0);
        r.step(1, false, 0., 0., 0., 0);
        r.step(1, false, 0., 10., 0., 0);
        assert_eq!(r.cell, 157);
    }
}
