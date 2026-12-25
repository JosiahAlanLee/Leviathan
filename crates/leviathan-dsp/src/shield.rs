// SPDX-License-Identifier: BSD-3-Clause
//! Shield: a geomantic chart as a parity-checked XOR tree. See docs/shield.md.
//!
//! Sixteen gates are four mothers. Transposing them gives four daughters. Adding
//! neighbours modulo 2 gives four nieces, two witnesses and one judge, and the judge
//! plus the first mother gives the reconciler. A set bit is a single point (odd).
//! Bit 0 of a figure is its top line.
use crate::bytebus_lab::SchmittGate;

pub const FIGURES: usize = 16;
/// One reading: sixteen figures of four lines.
pub const STEPS: u8 = 64;
/// Lines a flaw can land on: daughters, nieces, witnesses and judge.
pub const FLAWS: u8 = 44;
const JUDGE: usize = 14;
/// Telemetry with nothing to show: listening, no points, no flaw.
pub const EMPTY_FRAME: [u32; 4] = [0, STEPS as u32, NO_FLAW, 0];
const NO_FLAW: u32 = 99;
/// Traditional names, indexed by figure.
pub const NAMES: [&str; FIGURES] = [
    "Populus", "Laetitia", "Rubeus", "Fortuna Minor", "Albus", "Amissio", "Conjunctio",
    "Cauda Draconis", "Tristitia", "Carcer", "Acquisitio", "Puer", "Fortuna Major", "Puella",
    "Caput Draconis", "Via",
];
/// Eight tones inside an octave. The figure's upper three bits choose one and its
/// parity chooses the octave, so all sixteen figures differ in pitch.
const TONES: [u8; 8] = [0, 2, 3, 5, 7, 8, 9, 10];

/// Mothers 0–3, daughters 4–7, nieces 8–11, witnesses 12–13, judge 14, reconciler 15.
/// `flaw` flips one line as that figure is written, before anything is derived from it.
pub fn chart(points: u16, flaw: Option<u8>) -> [u8; FIGURES] {
    let slip = |i: usize| match flaw {
        Some(f) if f < FLAWS && usize::from(f / 4) + 4 == i => 1 << (f % 4),
        _ => 0,
    };
    let mut c = [0_u8; FIGURES];
    for i in 0..4 {
        c[i] = (points >> (4 * i)) as u8 & 15;
    }
    for i in 4..8 {
        for m in 0..4 {
            c[i] |= (c[m] >> (i - 4) & 1) << m;
        }
        c[i] ^= slip(i);
    }
    for i in 8..15 {
        let a = 2 * (i - 8);
        c[i] = c[a] ^ c[a + 1] ^ slip(i);
    }
    c[15] = c[JUDGE] ^ c[0];
    c
}

pub const fn odd(figure: u8) -> bool {
    figure.count_ones() & 1 == 1
}

/// Semitones above the root. A true judge is always even, so it stays in the low octave.
pub fn semitones(figure: u8) -> u8 {
    TONES[usize::from(figure >> 1 & 7)] + if odd(figure) { 12 } else { 0 }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Inputs {
    pub point: f32,
    pub clock: f32,
    pub cast: f32,
    pub flaw: f32,
    pub reset: f32,
    /// Mothers 1–2 and 3–4. A patched bus replaces those eight captured points.
    pub buses: [Option<u8>; 2],
}

#[derive(Clone, Debug, Default)]
pub struct Shield {
    clock: SchmittGate,
    cast: SchmittGate,
    flaw: SchmittGate,
    reset: SchmittGate,
    gate: SchmittGate,
    running: bool,
    marked: bool,
    window: u16,
    heard: u8,
    pending: bool,
    slipped: bool,
    pub points: u16,
    pub figures: [u8; FIGURES],
    /// 0–63 while reading, `None` while listening for the first sixteen points.
    pub step: Option<u8>,
    since: u32,
    interval: u32,
    tap: u32,
    pub taps: bool,
    pub start: bool,
    pub tick: bool,
    /// Semitones above the root for the figure being read, and for the last true judge.
    pub pitch: u8,
    pub root: u8,
}

impl Shield {
    pub fn step(&mut self, flaw_line: u8, x: Inputs, sr: f32) {
        self.start = false;
        self.tick = false;
        let (_, reset) = self.reset.step(x.reset);
        let (_, clock) = self.clock.step(x.clock);
        let (_, cast) = self.cast.step(x.cast);
        let (flaw, _) = self.flaw.step(x.flaw);
        let (_, mark) = self.gate.step(x.point);
        if reset {
            *self = Self {
                clock: self.clock, cast: self.cast, flaw: self.flaw, reset: self.reset,
                gate: self.gate,
                ..Self::default()
            };
        }
        self.pending |= cast;
        self.since = self.since.saturating_add(1);
        if clock {
            self.tick = true;
            // The transport clock does not swing but notes do, so a point is a gate that
            // rose at any time in the step just ended.
            if self.running {
                self.interval = self.since;
                self.window = self.window >> 1 | u16::from(self.marked) << 15;
                self.heard = (self.heard + 1).min(16);
            }
            self.running = true;
            self.marked = false;
            self.since = 0;
            let next = self.step.map_or(STEPS, |s| s + 1);
            if (next >= STEPS && self.ready(x.buses)) || self.pending {
                self.latch(x.buses);
                self.step = Some(0);
                self.start = true;
            } else if next < STEPS {
                self.step = Some(next);
            }
        }
        self.marked |= mark;
        if let Some(s) = self.step {
            if flaw != self.slipped || self.start {
                self.slipped = flaw;
                self.figures = chart(self.points, flaw.then_some(flaw_line));
                if !self.botch() {
                    self.root = semitones(self.figures[JUDGE]);
                }
            }
            let figure = self.figures[usize::from(s / 4)];
            self.pitch = semitones(figure);
            let double = figure >> (s % 4) & 1 == 0;
            let length = (self.interval / 4).clamp(1, (sr.max(1.0) * 0.02) as u32 + 1);
            if clock || (double && self.interval > 1 && self.since == self.interval / 2) {
                self.tap = length;
            }
        }
        self.taps = self.tap > 0;
        self.tap = self.tap.saturating_sub(1);
    }

    fn ready(&self, buses: [Option<u8>; 2]) -> bool {
        self.heard >= 16 || buses.iter().all(Option::is_some)
    }

    fn latch(&mut self, buses: [Option<u8>; 2]) {
        self.pending = false;
        let [low, high] = self.window.to_le_bytes();
        self.points = u16::from_le_bytes([buses[0].unwrap_or(low), buses[1].unwrap_or(high)]);
    }

    /// The figure being read in the low nibble, its place 0–15 in the high one.
    pub fn word(&self) -> u8 {
        self.step.map_or(0, |s| s / 4 << 4 | self.figures[usize::from(s / 4)])
    }

    /// The last judge read, true or not.
    pub fn judge(&self) -> u8 {
        self.figures[JUDGE]
    }

    /// The chart for the picture: points being read (low half) and heard (high half), the
    /// step (`STEPS` while listening) with the count heard above it, the flawed line or 99,
    /// and how far into the step we are, as `f32` bits.
    pub fn frame(&self, flaw_line: u8) -> [u32; 4] {
        let heard = u32::from(self.window) >> (16 - u32::from(self.heard));
        let now = if self.heard < 16 { u32::from(self.marked) << self.heard } else { 0 };
        let part = if self.interval > 0 { (self.since as f32 / self.interval as f32).min(1.0) } else { 0.0 };
        [
            u32::from(self.points) | (heard | now) << 16,
            u32::from(self.step.unwrap_or(STEPS)) | (u32::from(self.heard) + u32::from(self.running)) << 8,
            if self.slipped { u32::from(flaw_line) } else { NO_FLAW },
            part.to_bits(),
        ]
    }

    /// The judge is odd, so somebody added wrong.
    pub fn botch(&self) -> bool {
        self.step.is_some() && odd(self.figures[JUDGE])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One clock: 100 samples, high for the first half.
    fn beat(s: &mut Shield, x: Inputs) -> (u32, bool) {
        let (mut taps, mut start, mut was) = (0, false, s.taps);
        for i in 0..100 {
            let on = f32::from(u8::from(i < 50));
            s.step(0, Inputs { clock: 10. * on, point: x.point * on, ..x }, 48_000.);
            taps += u32::from(s.taps && !was);
            was = s.taps;
            start |= s.start;
        }
        (taps, start)
    }
    fn gate(on: bool) -> f32 {
        if on { 10. } else { 0. }
    }

    #[test]
    fn every_chart_has_an_even_judge_and_all_eight_are_equally_likely() {
        let mut count = [0_u32; 16];
        for points in 0..=u16::MAX {
            count[usize::from(chart(points, None)[JUDGE])] += 1;
        }
        for (figure, n) in count.into_iter().enumerate() {
            assert_eq!(n, if odd(figure as u8) { 0 } else { 8192 });
        }
    }

    #[test]
    fn a_worked_chart() {
        // Via, Populus, Fortuna Minor, Amissio.
        let c = chart(0x530F, None);
        assert_eq!(c, [15, 0, 3, 5, 13, 5, 9, 1, 15, 6, 8, 8, 9, 0, 9, 6]);
    }

    #[test]
    fn any_single_flaw_turns_the_judge_odd() {
        for points in (0..=u16::MAX).step_by(7) {
            for flaw in 0..FLAWS {
                assert!(odd(chart(points, Some(flaw))[JUDGE]));
            }
            assert_eq!(chart(points, Some(FLAWS)), chart(points, None));
        }
    }

    #[test]
    fn a_changed_mother_is_a_different_true_chart() {
        for points in (0..=u16::MAX).step_by(251) {
            for bit in 0..16 {
                let c = chart(points ^ 1 << bit, None);
                assert!(!odd(c[JUDGE]));
                assert_ne!(c, chart(points, None));
            }
        }
    }

    #[test]
    fn sixteen_figures_have_sixteen_pitches() {
        let mut seen = 0_u32;
        for f in 0..16 {
            seen |= 1 << semitones(f);
            assert_eq!(semitones(f) >= 12, odd(f));
        }
        assert_eq!(seen.count_ones(), 16);
    }

    #[test]
    fn listens_for_sixteen_then_reads_sixty_four() {
        let points = 0x530F_u16;
        let mut s = Shield::default();
        for i in 0..16 {
            assert_eq!(beat(&mut s, Inputs { point: gate(points >> i & 1 == 1), ..Default::default() }), (0, false));
            assert_eq!(s.step, None);
        }
        let figures = chart(points, None);
        // Silence during the reading: the last sixteen rests become the next chart, Populus throughout.
        for i in 0..64_u8 {
            let (taps, start) = beat(&mut s, Inputs::default());
            let line = figures[usize::from(i / 4)] >> (i % 4) & 1;
            assert_eq!((taps, start), (2 - u32::from(line), i == 0), "step {i}");
            assert_eq!(s.word(), i / 4 << 4 | figures[usize::from(i / 4)]);
        }
        assert_eq!(beat(&mut s, Inputs::default()), (2, true));
        assert_eq!(s.points, 0);
    }

    #[test]
    fn buses_replace_points_and_cast_restarts_the_reading() {
        let mut s = Shield::default();
        let x = Inputs { buses: [Some(0x0F), Some(0x53)], ..Default::default() };
        assert!(beat(&mut s, x).1, "two buses need no listening");
        assert_eq!(s.points, 0x530F);
        beat(&mut s, x);
        s.step(0, Inputs { cast: 10., ..x }, 48_000.);
        assert_eq!(s.step, Some(1), "a cast waits for the clock");
        assert!(beat(&mut s, x).1);
        assert_eq!(s.step, Some(0));
    }

    #[test]
    fn a_flaw_raises_botch_and_holds_the_root() {
        let mut s = Shield::default();
        let x = Inputs { buses: [Some(0x0F), Some(0x53)], ..Default::default() };
        beat(&mut s, x);
        let root = s.root;
        assert!(!s.botch());
        beat(&mut s, Inputs { flaw: 10., ..x });
        assert!(s.botch());
        assert_eq!(s.root, root);
        beat(&mut s, x);
        assert!(!s.botch());
        assert_eq!(s.figures, chart(0x530F, None));
    }

    #[test]
    fn reset_forgets_and_a_clock_with_it_is_the_first_step() {
        let mut s = Shield::default();
        let x = Inputs { buses: [Some(1), Some(2)], ..Default::default() };
        beat(&mut s, x);
        s.step(0, Inputs { reset: 10., ..x }, 48_000.);
        assert_eq!((s.step, s.taps, s.word()), (None, false, 0));
        // The transport raises Reset and Clock together, and the first point with them.
        let mut s = Shield::default();
        for i in 0..17 {
            let on = Inputs { point: gate(i == 0), clock: 10., reset: gate(i == 0), ..Default::default() };
            s.step(0, on, 48_000.);
            assert_eq!(s.step.is_some(), i == 16);
            s.step(0, Inputs::default(), 48_000.);
        }
        assert_eq!(s.points, 1);
    }

    #[test]
    fn the_frame_follows_listening_reading_and_the_flaw() {
        let mut s = Shield::default();
        assert_eq!(s.frame(5), EMPTY_FRAME);
        for i in 0..16 {
            beat(&mut s, Inputs { point: gate(0x530F_u16 >> i & 1 == 1), ..Default::default() });
            let [points, step, flaw, _] = s.frame(5);
            assert_eq!((points >> 16, step, flaw), (0x530F & ((2 << i) - 1), 64 | (i + 1) << 8, 99));
        }
        beat(&mut s, Inputs { flaw: 10., ..Default::default() });
        let [points, step, flaw, part] = s.frame(5);
        assert_eq!((points & 0xFFFF, step & 0xFF, flaw), (0x530F, 0, 5));
        assert!((0.9..=1.0).contains(&f32::from_bits(part)));
    }

    #[test]
    fn hears_a_swung_tracker_lane() {
        use leviathan_core::{EngineConfig, Pattern, TrackerEvaluator};
        for swing in [0.5, 0.66, 0.75] {
            let mut pattern = Pattern { swing, ..Pattern::default() };
            for i in 0..16 {
                let cell = &mut pattern.lanes[0][i];
                (cell.active, cell.gate_fraction, cell.velocity) = (0xA349 >> i & 1 == 1, 0.5, 100);
            }
            let mut tracker = TrackerEvaluator::new(EngineConfig::default());
            tracker.playing = true;
            let mut s = Shield::default();
            while s.step.is_none() {
                let cv = tracker.step_sample(&pattern);
                s.step(0, Inputs { point: cv.gate_v[0], clock: cv.clock_v, ..Default::default() }, 48_000.);
            }
            assert_eq!(s.points, 0xA349, "swing {swing}");
        }
    }

    #[test]
    fn hostile_input_stays_in_range() {
        let mut s = Shield::default();
        for (i, v) in [f32::NAN, f32::INFINITY, -1e30, 10., 0., 10.].into_iter().cycle().take(5000).enumerate() {
            s.step(i as u8, Inputs { point: v, clock: v, cast: -v, flaw: v, reset: 0., buses: [None; 2] }, 0.);
            assert!(s.step.is_none_or(|n| n < STEPS) && s.pitch < 24 && s.root < 12);
        }
    }
}
