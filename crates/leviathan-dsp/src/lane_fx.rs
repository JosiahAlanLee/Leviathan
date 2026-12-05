// SPDX-License-Identifier: BSD-3-Clause
// Original clean-room per-lane insert effects: chorus, phaser and ring mod.
//
// Assembled from first principles only. No code or data is derived from any
// Machinemodule, Monomodule, VCV Rack, HydraPy or Elektron source; see
// CLEANROOM.md. The effects are mono processors; the wet signal is blended with
// the dry stereo pair so a lane keeps its pan image.
use crate::voice::{phase_step, sine};
use crate::{fast_tanh, wrap_turns};

/// Samples of modulated delay the chorus keeps. Small enough to stay inside
/// `SynthRack`'s bounded budget, long enough for a clear thickening sweep.
pub const CHORUS_DELAY: usize = 128;
const PHASER_STAGES: usize = 4;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InsertKind {
    #[default]
    Off,
    Chorus,
    Phaser,
    RingMod,
}

impl InsertKind {
    pub const ALL: [Self; 4] = [Self::Off, Self::Chorus, Self::Phaser, Self::RingMod];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Chorus => "Chorus",
            Self::Phaser => "Phaser",
            Self::RingMod => "Ring",
        }
    }
}

/// A lane insert's settings. Parameter meanings depend on `kind`:
/// `rate` is the LFO rate (chorus/phaser) or carrier frequency (ring mod);
/// `depth` is the modulation depth; `mix` is dry/wet (0 = dry, 1 = wet).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LaneInsert {
    pub kind: InsertKind,
    pub mix: f32,
    pub rate: f32,
    pub depth: f32,
    pub tone: f32,
}

impl Default for LaneInsert {
    fn default() -> Self {
        Self {
            kind: InsertKind::Off,
            mix: 0.5,
            rate: 0.3,
            depth: 0.5,
            tone: 0.5,
        }
    }
}

impl LaneInsert {
    #[inline]
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    #[inline]
    pub fn is_valid(&self) -> bool {
        [self.mix, self.rate, self.depth, self.tone]
            .into_iter()
            .all(|v| v.is_finite() && (0.0..=1.0).contains(&v))
    }

    #[inline]
    pub fn sanitized(mut self) -> Self {
        for value in [&mut self.mix, &mut self.rate, &mut self.depth, &mut self.tone] {
            if !value.is_finite() {
                *value = 0.5;
            } else {
                *value = value.clamp(0.0, 1.0);
            }
        }
        self
    }
}

#[derive(Debug)]
pub(super) struct InsertFx {
    lfo_phase: f32,
    ring_phase: f32,
    // Phaser one-pole allpass state: [previous input, previous output] per stage.
    allpass: [[f32; 2]; PHASER_STAGES],
    delay: [f32; CHORUS_DELAY],
    cursor: usize,
}

impl Default for InsertFx {
    fn default() -> Self {
        Self {
            lfo_phase: 0.0,
            ring_phase: 0.0,
            allpass: [[0.0; 2]; PHASER_STAGES],
            delay: [0.0; CHORUS_DELAY],
            cursor: 0,
        }
    }
}

impl InsertFx {
    #[inline]
    pub(super) fn step(&mut self, input: [f32; 2], insert: LaneInsert, sample_rate: f32) -> [f32; 2] {
        let in_l = if input[0].is_finite() { input[0].clamp(-4.0, 4.0) } else { 0.0 };
        let in_r = if input[1].is_finite() { input[1].clamp(-4.0, 4.0) } else { 0.0 };
        if insert.kind == InsertKind::Off {
            return [in_l, in_r];
        }
        let sr = if sample_rate.is_finite() && sample_rate > 1_000.0 {
            sample_rate
        } else {
            48_000.0
        };
        let insert = insert.sanitized();
        let mono = 0.5 * (in_l + in_r);
        let lfo_step = phase_step(0.05 + 8.0 * insert.rate, sr);
        self.lfo_phase = wrap_turns(self.lfo_phase + lfo_step);
        let lfo = sine(self.lfo_phase);
        let wet = match insert.kind {
            InsertKind::Chorus => self.chorus(mono, lfo, insert.depth),
            InsertKind::Phaser => self.phaser(mono, lfo, insert.depth, insert.tone),
            InsertKind::RingMod => self.ring_mod(mono, insert.rate, sr),
            InsertKind::Off => mono,
        };
        let dry = 1.0 - insert.mix;
        [
            fast_tanh(in_l * dry + wet * insert.mix).clamp(-1.0, 1.0),
            fast_tanh(in_r * dry + wet * insert.mix).clamp(-1.0, 1.0),
        ]
    }

    #[inline]
    fn chorus(&mut self, mono: f32, lfo: f32, depth: f32) -> f32 {
        self.delay[self.cursor] = mono;
        let delay_len = CHORUS_DELAY as f32;
        let mut read = self.cursor as f32 - delay_len * (0.5 + 0.4 * lfo * depth);
        while read < 0.0 {
            read += delay_len;
        }
        while read >= delay_len {
            read -= delay_len;
        }
        let base = (read as usize) % CHORUS_DELAY;
        let next = (base + 1) % CHORUS_DELAY;
        let frac = (read - base as f32).clamp(0.0, 1.0);
        let wet = self.delay[base] * (1.0 - frac) + self.delay[next] * frac;
        self.cursor = (self.cursor + 1) % CHORUS_DELAY;
        wet
    }

    #[inline]
    fn phaser(&mut self, mono: f32, lfo: f32, depth: f32, tone: f32) -> f32 {
        let g = ((0.2 + 0.8 * tone) * (0.1 + 0.9 * depth * lfo)).clamp(-0.95, 0.95);
        let mut sample = mono;
        for stage in &mut self.allpass {
            let [prev_in, prev_out] = *stage;
            let mut out = -g * sample + prev_in + g * prev_out;
            if out.abs() < 1e-15 {
                out = 0.0;
            }
            *stage = [sample, out];
            sample = out;
        }
        sample
    }

    #[inline]
    fn ring_mod(&mut self, mono: f32, rate: f32, sample_rate: f32) -> f32 {
        let frequency = 20.0 + 4000.0 * rate * rate;
        self.ring_phase = wrap_turns(self.ring_phase + phase_step(frequency, sample_rate));
        mono * sine(self.ring_phase)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_is_identity() {
        let mut fx = InsertFx::default();
        let insert = LaneInsert::default();
        assert_eq!(fx.step([0.25, -0.5], insert, 48_000.0), [0.25, -0.5]);
    }

    #[test]
    fn chorus_is_bounded_and_changes_the_wave() {
        let mut fx = InsertFx::default();
        let insert = LaneInsert {
            kind: InsertKind::Chorus,
            mix: 0.8,
            rate: 0.4,
            depth: 0.9,
            tone: 0.5,
        };
        let mut peak = 0.0_f32;
        let mut changed = false;
        for i in 0..2048 {
            let t = i as f32 / 48_000.0;
            let input = [0.4 * (t * 220.0 * core::f32::consts::TAU).sin(), input_r(t)];
            let output = fx.step(input, insert, 48_000.0);
            peak = peak.max(output[0].abs()).max(output[1].abs());
            changed |= output != input;
        }
        assert!(peak <= 1.0);
        assert!(changed);
    }

    fn input_r(t: f32) -> f32 {
        0.3 * (t * 330.0 * core::f32::consts::TAU).sin()
    }

    #[test]
    fn phaser_and_ring_mod_are_bounded_and_deterministic() {
        for kind in [InsertKind::Phaser, InsertKind::RingMod] {
            let insert = LaneInsert {
                kind,
                mix: 0.7,
                rate: 0.5,
                depth: 0.8,
                tone: 0.6,
            };
            let run = || {
                let mut fx = InsertFx::default();
                core::array::from_fn::<_, 1024, _>(|i| {
                    let t = i as f32 / 48_000.0;
                    fx.step([(t * 200.0).sin(), (t * 180.0).sin()], insert, 48_000.0)
                })
            };
            let first = run();
            let second = run();
            assert_eq!(first, second);
            assert!(first.iter().flatten().all(|sample| (-1.0..=1.0).contains(sample)));
        }
    }

    #[test]
    fn non_finite_inputs_and_params_stay_finite() {
        for kind in InsertKind::ALL {
            let mut fx = InsertFx::default();
            let insert = LaneInsert {
                kind,
                mix: f32::NAN,
                rate: f32::INFINITY,
                depth: -2.0,
                tone: f32::NEG_INFINITY,
            };
            let out = fx.step([f32::NAN, f32::INFINITY], insert, f32::NAN);
            assert!(out[0].is_finite() && out[1].is_finite());
        }
    }
}
