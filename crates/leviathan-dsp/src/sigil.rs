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
    #[test]
    fn point_letters_stay_in_range_for_all_paths_and_phases() {
        for path in 0..=255u8 {
            for phase in [0u8, 1, 2, 3, 11, 12, 255] {
                for reverse in [false, true] {
                    let (cell, letter) = point(path, reverse, phase);
                    assert!(letter < 26, "letter {} out of range", letter);
                    assert!(cell <= 160, "cell {} out of range", cell);
                }
            }
        }
    }
    #[test]
    fn point_short_path_phase_zero_is_exarp() {
        // Odd path => short (3-cell) name; phase 0 returns the EXARP cell.
        let (cell, letter) = point(1, false, 0);
        assert_eq!(cell, 157);
        assert_eq!(letter, b'X' - b'A');
        let (cell_r, letter_r) = point(1, true, 2);
        assert_eq!(cell_r, 157);
        assert_eq!(letter_r, b'X' - b'A');
        // Long path (even) never yields the EXARP cell at phase 0.
        let (cell_long, _) = point(0, false, 0);
        assert!(cell_long < 156);
    }
    #[test]
    fn point_is_deterministic_and_phase_wraps() {
        for path in [0u8, 1, 7, 100, 255] {
            for reverse in [false, true] {
                let a = point(path, reverse, 5);
                let b = point(path, reverse, 5);
                assert_eq!(a, b);
                // Phase wraps modulo the name length (3 or 4).
                let len = if path & 1 != 0 { 3 } else { 4 };
                assert_eq!(point(path, reverse, (5 + len) as u8), a);
            }
        }
    }
    #[test]
    fn reader_reset_clears_phase_cell_letter_sum() {
        let mut r = Reader::default();
        r.step(2, false, 0., 10., 0., 7);
        assert_eq!(r.phase, 1);
        assert!(r.sum == 7u8.wrapping_add(r.letter));
        r.step(2, false, 0., 10., 10., 0);
        assert_eq!(r.phase, 0);
        assert_eq!(r.cell, 0);
        assert_eq!(r.letter, 0);
        assert_eq!(r.sum, 0);
    }
    #[test]
    fn reader_sum_wraps_and_advances_every_clock() {
        let mut r = Reader::default();
        r.step(0, false, 0., 10., 0., 250);
        let letter0 = r.letter;
        assert_eq!(r.sum, 250u8.wrapping_add(letter0));
        r.step(0, false, 0., 0., 0., 0); // drop the clock
        r.step(0, false, 0., 10., 0., 250); // rising edge again
        assert_eq!(r.phase, 2);
        assert_eq!(r.sum, 250u8.wrapping_add(r.letter));
        assert_ne!(r.letter, letter0);
    }
    #[test]
    fn reader_phase_wraps_at_twelve() {
        let mut r = Reader::default();
        for _ in 0..13 {
            r.step(0, false, 0., 10., 0., 0); // rising clock edge
            r.step(0, false, 0., 0., 0., 0);   // clock low
        }
        assert_eq!(r.phase, 13 % 12);
    }
    #[test]
    fn reader_reset_while_held_still_zeroes_and_does_not_advance() {
        let mut r = Reader::default();
        r.step(0, false, 0., 10., 0., 0);
        assert_eq!(r.phase, 1);
        r.step(0, false, 0., 0., 0., 0); // clock low
        r.step(0, false, 0., 10., 10., 0); // clock rising edge with reset held -> Reset wins
        assert_eq!(r.phase, 0);
        assert_eq!(r.cell, 0);
        assert_eq!(r.sum, 0);
    }
    #[test]
    fn reader_step_with_non_finite_values_does_not_panic() {
        let mut r = Reader::default();
        r.step(3, false, f32::NAN, f32::INFINITY, 0., 0);
        r.step(3, true, f32::NAN, f32::INFINITY, f32::NAN, 0);
        r.step(3, false, f32::INFINITY, f32::NAN, 0., 0);
        // Non-finite clock/reset must not advance the phase.
        assert_eq!(r.phase, 0);
        r.step(3, false, 0., 10., 0., 0);
        assert_eq!(r.phase, 1);
    }
    #[test]
    fn reader_deterministic_across_identical_runs() {
        let run = || {
            let mut r = Reader::default();
            let mut log = [(0u8, 0u8, 0u8); 20];
            for (i, slot) in log.iter_mut().enumerate() {
                let v = (i as f32 - 10.) / 12.;
                r.step(5, i % 2 == 0, v, if i % 3 == 0 { 10. } else { 0. }, 0., i as u8);
                *slot = (r.cell, r.letter, r.sum);
            }
            log
        };
        assert_eq!(run(), run());
    }
}
