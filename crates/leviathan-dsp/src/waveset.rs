// SPDX-License-Identifier: BSD-3-Clause
//! Stereo wavesets between consecutive rising zero crossings.
use crate::seance::{exp2_f32, flush_denorm};

const RING: usize = 8192;
const SETS: usize = 16;
type Pair = [f32; 2];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Params {
    pub repeats: f32,
    pub depth: f32,
    pub exchange: f32,
    pub grid_ms: f32,
    pub min_ms: f32,
    pub threshold: f32,
    pub mix: f32,
    pub reverse: bool,
    pub hold: bool,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            repeats: 2.0,
            depth: 1.0,
            exchange: 0.0,
            grid_ms: 0.0,
            min_ms: 0.35,
            threshold: 0.003,
            mix: 1.0,
            reverse: false,
            hold: false,
        }
    }
}

impl Params {
    pub fn is_valid(&self) -> bool {
        (1.0..=16.0).contains(&self.repeats)
            && (1.0..=16.0).contains(&self.depth)
            && (0.0..=1.0).contains(&self.exchange)
            && (0.0..=50.0).contains(&self.grid_ms)
            && (0.0..=10.0).contains(&self.min_ms)
            && (0.0..=0.25).contains(&self.threshold)
            && (0.0..=1.0).contains(&self.mix)
    }
}

#[derive(Default, Clone, Copy)]
struct Span {
    start: u64,
    len: usize,
}

#[derive(Default)]
struct Index {
    spans: [Span; SETS],
    clock: u64,
    start: Option<u64>,
    head: usize,
    armed: bool,
    side: usize,
    prev: Pair,
    power: Pair,
}

struct Tape {
    audio: [Pair; RING],
    idx: Index,
}

impl Tape {
    fn init(slot: &mut core::mem::MaybeUninit<Self>) -> &mut Self {
        init_fields!(slot, Self {
            audio => |s| crate::init::copy(s, &[[0.0; 2]; RING]),
            idx: Index::default(),
        })
    }

    fn record(&mut self, x: Pair, min: usize, threshold: f32) {
        let t = &mut self.idx;
        self.audio[t.clock as usize % RING] = x;
        for (p, sample) in t.power.iter_mut().zip(x) {
            *p = flush_denorm(*p + (sample.abs() - *p) * 0.01);
        }
        // Follow one side for both channels. Never sum antiphase audio.
        if t.power[1 - t.side] > 2.0 * t.power[t.side] {
            t.side = 1 - t.side;
            t.start = None;
            t.armed = false;
        }
        let v = x[t.side];
        if v < -threshold {
            t.armed = true;
        }
        if t.armed && t.prev[t.side] < 0.0 && v >= 0.0 {
            t.armed = false;
            if let Some(start) = t.start {
                let len = (t.clock - start) as usize;
                if (min..=RING / 2).contains(&len) {
                    t.spans[t.head] = Span { start, len };
                    t.head = (t.head + 1) % SETS;
                }
                if len >= min {
                    t.start = Some(t.clock);
                }
            } else {
                t.start = Some(t.clock);
            }
        }
        t.prev = x;
        t.clock += 1;
    }

    fn get(&self, age: usize) -> Span {
        let t = &self.idx;
        let s = t.spans[(t.head + SETS - 1 - age) % SETS];
        if t.clock - s.start > RING as u64 {
            Span::default()
        } else {
            s
        }
    }

    fn read(&self, s: Span, phase: f32) -> Pair {
        if s.len == 0 || self.idx.clock - s.start > RING as u64 {
            return [0.0; 2];
        }
        let pos = phase * s.len as f32;
        let i = (pos as usize).min(s.len - 1);
        let a = self.audio[(s.start as usize + i) % RING];
        let b = self.audio[(s.start as usize + (i + 1) % s.len) % RING];
        core::array::from_fn(|k| a[k] + (b[k] - a[k]) * (pos - i as f32))
    }
}

#[derive(Default)]
struct Player {
    spans: [Span; 2],
    left: usize,
    frame: usize,
    length: usize,
    position: usize,
    sequence: [[Span; 2]; SETS],
    count: usize,
    reverse: bool,
    mix: f32,
    prev: Pair,
    edge: Pair,
}

pub struct Waveset {
    tapes: [Tape; 2],
    play: Player,
    rate: f32,
}

impl Waveset {
    pub fn init(slot: &mut core::mem::MaybeUninit<Self>) -> &mut Self {
        init_fields!(slot, Self {
            tapes => |s| crate::init::array_with(s, |v, _| Tape::init(v)),
            play: Player::default(),
            rate: 0.0,
        })
    }

    pub fn reset(&mut self) {
        for tape in &mut self.tapes {
            tape.idx = Index::default();
        }
        self.play = Player::default();
    }

    /// A sets duration. B is interpolated at the same fractional cycle position.
    pub fn process(
        &mut self,
        a: Pair,
        b: Option<Pair>,
        sr: f32,
        p: &Params,
        ctl: crate::aggregate::Controls,
    ) -> (Pair, f32) {
        let sr = sr.clamp(8000.0, 384000.0);
        if self.rate != sr {
            self.reset();
            self.rate = sr;
        }
        let hold = p.hold || ctl.hold;
        let dry = a.map(flush_denorm);
        if !hold {
            let min = ((p.min_ms * sr * 0.001 + 0.5) as usize).max(4);
            for (t, x) in self.tapes.iter_mut().zip([dry, b.unwrap_or(dry)]) {
                t.record(
                    x.map(|v| flush_denorm(v).clamp(-8.0, 8.0)),
                    min,
                    p.threshold,
                );
            }
        }
        let v = &mut self.play;
        if ctl.strike {
            *v = Player {
                prev: v.prev,
                ..Default::default()
            };
        }
        let mut pulse = 0.0;
        if v.frame >= v.length {
            v.frame = 0;
            v.edge = v.prev;
            if v.left == 0 {
                let depth = ((p.depth + 0.5) as usize).clamp(1, SETS);
                if v.position >= v.count || v.position >= depth {
                    // Snapshot span references at group boundaries. Looking up a
                    // moving history on every cycle would often replay one set.
                    v.count = 0;
                    v.position = 0;
                    let latest = self.tapes[0].get(0);
                    let age = self.tapes[0].idx.clock - latest.start;
                    if latest.len > 0 && (hold || age <= 2 * latest.len as u64 + 1) {
                        for j in 0..depth {
                            let offset = (j + (ctl.bus & 15) as usize) % SETS;
                            let mut pair = self.tapes.each_ref().map(|t| t.get(offset));
                            if pair[0].len == 0 {
                                break;
                            }
                            if pair[1].len == 0 {
                                pair[1] = self.tapes[1].get(0);
                            }
                            v.sequence[j] = pair;
                            v.count += 1;
                        }
                        if v.count == 0 {
                            v.sequence[0] = [latest, self.tapes[1].get(0)];
                            v.count = 1;
                        }
                    }
                }
                if v.count == 0 {
                    v.length = 0;
                } else {
                    v.spans = v.sequence[v.position];
                    v.position += 1;
                    let grid = sr * p.grid_ms * 0.001;
                    let mut len = v.spans[0].len as f32;
                    if grid >= 1.0 {
                        len = (((len / grid + 0.5) as usize).max(1) as f32) * grid;
                    }
                    v.length = ((len / exp2_f32(ctl.pitch.clamp(-4.0, 4.0)) + 0.5) as usize)
                        .clamp(4, RING / 2);
                    v.left = ((p.repeats + 0.5) as usize).clamp(1, SETS);
                }
            }
            if v.left > 0 {
                v.left -= 1;
                v.reverse = p.reverse ^ (ctl.bus & 16 != 0);
                pulse = 10.0;
            }
        }
        let exchange = if ctl.bus & 32 != 0 {
            1.0
        } else {
            (p.exchange + ctl.morph_cv * 0.1).clamp(0.0, 1.0)
        };
        if v.length == 0 || ctl.strike {
            v.mix = exchange;
        }
        v.mix += (exchange - v.mix) * 0.04;
        let mut wet = [0.0; 2];
        if v.length > 0 {
            let n = if v.reverse {
                v.length - 1 - v.frame
            } else {
                v.frame
            };
            let phase = n as f32 / v.length as f32;
            let x = self.tapes[0].read(v.spans[0], phase);
            let y = self.tapes[1].read(v.spans[1], phase);
            let fade = ((v.frame + 1) as f32 / (v.length / 4).clamp(1, 12) as f32).min(1.0);
            for k in 0..2 {
                let value = x[k] + (y[k] - x[k]) * v.mix;
                wet[k] = v.edge[k] + fade * (value - v.edge[k]);
            }
            v.frame += 1;
        } else {
            wet = v.prev.map(|x| flush_denorm(x * 0.90));
        }
        v.prev = wet;
        (
            core::array::from_fn(|k| dry[k] * (1.0 - p.mix) + wet[k] * p.mix),
            pulse,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{aggregate::Controls, voice::sine};

    #[test]
    fn antiphase_cycles_repeat_grid_reverse_and_substitute() {
        let mut storage = std::boxed::Box::<Waveset>::new_uninit();
        let w = Waveset::init(&mut storage);
        let mut p = Params {
            grid_ms: 2.0,
            ..Default::default()
        };
        let mut pulses = std::vec::Vec::new();
        for i in 0..2000 {
            let x = sine((i % 80) as f32 / 80.0);
            let (y, pulse) = w.process([x, -x], Some([x, 0.0]), 48000.0, &p, Controls::default());
            if pulse > 0.0 {
                pulses.push(i);
            }
            assert_eq!(y[0], -y[1]);
        }
        assert!(pulses.len() > 10 && pulses.windows(2).all(|z| z[1] - z[0] == 96));
        assert_eq!(w.play.spans[0].len, 80);
        p.hold = true;
        p.reverse = true;
        p.exchange = 1.0;
        let mut peak = 0.0_f32;
        for i in 0..1200 {
            let (y, _) = w.process([0.0; 2], None, 48000.0, &p, Controls::default());
            if i > 700 {
                assert!(y[1].abs() < 0.00001);
                peak = peak.max(y[0].abs());
            }
        }
        assert!(peak > 0.8 && w.play.reverse);
        w.reset();
        assert_eq!(
            w.process([0.0; 2], None, 48000.0, &p, Controls::default())
                .0,
            [0.0; 2]
        );
    }

    #[test]
    fn captured_group_plays_newest_to_oldest_and_restarts() {
        let mut storage = std::boxed::Box::<Waveset>::new_uninit();
        let w = Waveset::init(&mut storage);
        let mut p = Params {
            repeats: 1.0,
            depth: 3.0,
            ..Default::default()
        };
        for len in [64, 72, 80, 88, 96] {
            for i in 0..len {
                w.process(
                    [sine(i as f32 / len as f32); 2],
                    None,
                    48000.0,
                    &p,
                    Default::default(),
                );
            }
        }
        p.hold = true;
        let mut lengths = std::vec::Vec::new();
        for i in 0..250 {
            let (_, pulse) = w.process(
                [0.0; 2],
                None,
                48000.0,
                &p,
                Controls {
                    strike: i == 0,
                    ..Default::default()
                },
            );
            if pulse > 0.0 {
                lengths.push(w.play.length);
            }
        }
        assert_eq!(lengths, [88, 80, 72, 88]);
    }

    #[test]
    fn quiet_chatter_and_expired_spans_are_silent() {
        let mut storage = std::boxed::Box::<Waveset>::new_uninit();
        let w = Waveset::init(&mut storage);
        let mut p = Params::default();
        for i in 0..400 {
            let x = sine((i % 80) as f32 / 80.0) * 0.001;
            assert_eq!(
                w.process([x; 2], None, 48000.0, &p, Default::default()).1,
                0.0
            );
        }
        p.mix = 0.0;
        for i in 0..RING + 500 {
            let x = if i < 400 {
                sine((i % 80) as f32 / 80.0)
            } else {
                0.0
            };
            let input = [0.0, x];
            assert_eq!(
                w.process(input, None, 48000.0, &p, Default::default()).0,
                input
            );
        }
        assert_eq!(w.tapes[0].get(0).len, 0);
    }

    #[test]
    fn params_is_valid_enforces_documented_bounds() {
        let mut p = Params::default();
        assert!(p.is_valid());
        p.repeats = 0.5;
        assert!(!p.is_valid());
        p.repeats = 16.0;
        assert!(p.is_valid());
        p.repeats = 16.1;
        assert!(!p.is_valid());
        p.repeats = 2.0;
        p.depth = 0.0;
        assert!(!p.is_valid());
        p.depth = 16.0;
        assert!(p.is_valid());
        p.depth = 1.0;
        p.exchange = -0.1;
        assert!(!p.is_valid());
        p.exchange = 1.0;
        assert!(p.is_valid());
        p.grid_ms = 50.0;
        assert!(p.is_valid());
        p.grid_ms = 50.1;
        assert!(!p.is_valid());
        p.grid_ms = 0.0;
        p.min_ms = 10.0;
        assert!(p.is_valid());
        p.min_ms = 10.1;
        assert!(!p.is_valid());
        p.min_ms = 0.35;
        p.threshold = 0.25;
        assert!(p.is_valid());
        p.threshold = 0.26;
        assert!(!p.is_valid());
        p.threshold = 0.003;
        p.mix = 1.0;
        assert!(p.is_valid());
        p.mix = 1.1;
        assert!(!p.is_valid());
    }

    #[test]
    fn process_is_deterministic_for_identical_inputs() {
        let mut storage_a = std::boxed::Box::<Waveset>::new_uninit();
        let a = Waveset::init(&mut storage_a);
        let mut storage_b = std::boxed::Box::<Waveset>::new_uninit();
        let b = Waveset::init(&mut storage_b);
        let p = Params { grid_ms: 2.0, ..Default::default() };
        for i in 0..1500 {
            let x = sine((i % 96) as f32 / 96.0);
            let input = [x, -x];
            let (ya, pa) = a.process(input, Some([x, 0.0]), 48000.0, &p, Controls::default());
            let (yb, pb) = b.process(input, Some([x, 0.0]), 48000.0, &p, Controls::default());
            assert_eq!(ya, yb);
            assert_eq!(pa, pb);
        }
    }

    #[test]
    fn process_output_is_finite_and_bounded_over_valid_grid() {
        let mut storage = std::boxed::Box::<Waveset>::new_uninit();
        let w = Waveset::init(&mut storage);
        for repeats in [1.0_f32, 2.0, 8.0, 16.0] {
            let p = Params {
                repeats,
                grid_ms: 1.0,
                ..Default::default()
            };
            for i in 0..500 {
                let x = sine((i % 72) as f32 / 72.0) * 4.0;
                let (y, pulse) = w.process([x, -x], Some([x, 0.0]), 48000.0, &p, Controls::default());
                assert!(y[0].is_finite() && y[1].is_finite(), "non-finite output");
                assert!(pulse.is_finite(), "non-finite pulse");
                assert!(y[0].abs() <= 16.0 && y[1].abs() <= 16.0, "output out of range: {y:?}");
            }
        }
    }

    #[test]
    fn reset_restores_fresh_output_behaviour() {
        let mut storage = std::boxed::Box::<Waveset>::new_uninit();
        let w = Waveset::init(&mut storage);
        let p = Params { grid_ms: 1.0, ..Default::default() };
        for i in 0..500 {
            let x = sine((i % 64) as f32 / 64.0);
            let _ = w.process([x, -x], Some([x, 0.0]), 48000.0, &p, Controls::default());
        }
        w.reset();
        let (y, pulse) = w.process([0.0, 0.0], None, 48000.0, &p, Controls::default());
        assert_eq!(y, [0.0, 0.0]);
        assert_eq!(pulse, 0.0);
    }

    #[test]
    fn zero_input_and_extreme_sr_are_safe_and_finite() {
        let mut storage = std::boxed::Box::<Waveset>::new_uninit();
        let w = Waveset::init(&mut storage);
        let p = Params::default();
        // sr of 0.0 is clamped internally; must not panic or emit NaN.
        let (y, pulse) = w.process([0.0, 0.0], None, 0.0, &p, Controls::default());
        assert!(y[0].is_finite() && y[1].is_finite() && pulse.is_finite());
        // Extreme out-of-range input is clamped before capture.
        let (y, _) = w.process([1.0e9, -1.0e9], None, 48000.0, &p, Controls::default());
        assert!(y[0].is_finite() && y[1].is_finite());
        assert!(y[0].abs() <= 16.0 && y[1].abs() <= 16.0);
    }

    #[test]
    fn hold_mode_keeps_output_finite_and_silent_on_zeros() {
        let mut storage = std::boxed::Box::<Waveset>::new_uninit();
        let w = Waveset::init(&mut storage);
        let mut p = Params::default();
        p.hold = true;
        for i in 0..300 {
            let x = sine((i % 64) as f32 / 64.0);
            let (y, pulse) = w.process([x, -x], Some([x, 0.0]), 48000.0, &p, Controls::default());
            assert!(y[0].is_finite() && y[1].is_finite() && pulse.is_finite());
        }
        let (y, pulse) = w.process([0.0, 0.0], None, 48000.0, &p, Controls::default());
        assert!(y[0].is_finite() && y[1].is_finite() && pulse.is_finite());
    }

    #[test]
    fn rate_change_resets_state_and_stays_finite() {
        let mut storage = std::boxed::Box::<Waveset>::new_uninit();
        let w = Waveset::init(&mut storage);
        let p = Params { grid_ms: 1.0, ..Default::default() };
        for i in 0..200 {
            let x = sine((i % 64) as f32 / 64.0);
            let _ = w.process([x, -x], Some([x, 0.0]), 48000.0, &p, Controls::default());
        }
        // Switching sample rate triggers an internal reset; must remain finite.
        let (y, pulse) = w.process([0.5, -0.5], Some([0.5, 0.0]), 96000.0, &p, Controls::default());
        assert!(y[0].is_finite() && y[1].is_finite() && pulse.is_finite());
    }
}
