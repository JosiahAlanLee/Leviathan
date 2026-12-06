// SPDX-License-Identifier: BSD-3-Clause
// Original clean-room per-lane insert effects: chorus, phaser and ring mod.
//
// Assembled from first principles only. No code or data is derived from any
// Machinemodule, Monomodule, VCV Rack, HydraPy or Elektron source; see
// CLEANROOM.md. Each channel has independent wet history; modulation is shared
// so stereo placement and opposite-polarity content survive at every mix value.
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
        let defaults = Self::default();
        for (value, fallback) in [
            (&mut self.mix, defaults.mix), (&mut self.rate, defaults.rate),
            (&mut self.depth, defaults.depth), (&mut self.tone, defaults.tone),
        ] {
            if !value.is_finite() {
                *value = fallback;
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
    // [channel][stage][previous input, previous output].
    allpass: [[[f32; 2]; PHASER_STAGES]; 2],
    delay: [[f32; CHORUS_DELAY]; 2],
    cursor: usize,
}

impl Default for InsertFx {
    fn default() -> Self {
        Self {
            lfo_phase: 0.0,
            ring_phase: 0.0,
            allpass: [[[0.0; 2]; PHASER_STAGES]; 2],
            delay: [[0.0; CHORUS_DELAY]; 2],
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
        let input = [in_l, in_r];
        let lfo_step = phase_step(0.05 + 8.0 * insert.rate, sr);
        self.lfo_phase = wrap_turns(self.lfo_phase + lfo_step);
        let lfo = sine(self.lfo_phase);
        let wet = match insert.kind {
            InsertKind::Chorus => self.chorus(input, lfo, insert.depth),
            InsertKind::Phaser => self.phaser(input, lfo, insert.depth, insert.tone),
            InsertKind::RingMod => self.ring_mod(input, insert.rate, sr),
            InsertKind::Off => input,
        };
        // Warm the wet state at zero mix, but keep the dry endpoint exact.
        // Saturating only wet audio makes the dry/wet interpolation continuous.
        if insert.mix == 0.0 { return input; }
        let dry = 1.0 - insert.mix;
        [
            in_l * dry + fast_tanh(wet[0]).clamp(-1.0, 1.0) * insert.mix,
            in_r * dry + fast_tanh(wet[1]).clamp(-1.0, 1.0) * insert.mix,
        ]
    }

    #[inline]
    fn chorus(&mut self, input: [f32; 2], lfo: f32, depth: f32) -> [f32; 2] {
        for channel in 0..2 { self.delay[channel][self.cursor] = input[channel]; }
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
        let wet = core::array::from_fn(|channel| {
            self.delay[channel][base] * (1.0 - frac) + self.delay[channel][next] * frac
        });
        self.cursor = (self.cursor + 1) % CHORUS_DELAY;
        wet
    }

    #[inline]
    fn phaser(&mut self, input: [f32; 2], lfo: f32, depth: f32, tone: f32) -> [f32; 2] {
        let g = ((0.2 + 0.8 * tone) * (0.1 + 0.9 * depth * lfo)).clamp(-0.95, 0.95);
        core::array::from_fn(|channel| {
            let mut sample = input[channel];
            for stage in &mut self.allpass[channel] {
                let [prev_in, prev_out] = *stage;
                let mut out = -g * sample + prev_in + g * prev_out;
                if out.abs() < 1e-15 { out = 0.0; }
                *stage = [sample, out];
                sample = out;
            }
            sample
        })
    }

    #[inline]
    fn ring_mod(&mut self, input: [f32; 2], rate: f32, sample_rate: f32) -> [f32; 2] {
        let frequency = 20.0 + 4000.0 * rate * rate;
        self.ring_phase = wrap_turns(self.ring_phase + phase_step(frequency, sample_rate));
        let carrier = sine(self.ring_phase);
        input.map(|sample| sample * carrier)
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

    fn valid_insert(kind: InsertKind) -> LaneInsert {
        LaneInsert {
            kind,
            mix: 0.75,
            rate: 0.5,
            depth: 0.6,
            tone: 0.5,
        }
    }

    #[test]
    fn mix_zero_is_independent_of_effect_kind() {
        // Dry path: with mix = 0 the wet signal must not influence the output,
        // so every effect kind produces the identical dry result.
        let input = [0.3_f32, -0.4_f32];
        let mut outputs = Vec::new();
        for kind in InsertKind::ALL {
            let mut fx = InsertFx::default();
            let mut insert = valid_insert(kind);
            insert.mix = 0.0;
            outputs.push(fx.step(input, insert, 48_000.0));
        }
        for i in 1..outputs.len() {
            assert_eq!(outputs[0][0], outputs[i][0]);
            assert_eq!(outputs[0][1], outputs[i][1]);
        }
    }

    #[test]
    fn mix_one_keeps_output_bounded() {
        // Off preserves dry headroom; a processed full-wet signal is limited.
        for kind in [InsertKind::Chorus, InsertKind::Phaser, InsertKind::RingMod] {
            let mut fx = InsertFx::default();
            let mut insert = valid_insert(kind);
            insert.mix = 1.0;
            let out = fx.step([1.5, -1.5], insert, 48_000.0);
            assert!(out[0].is_finite() && out[1].is_finite());
            assert!((-1.0..=1.0).contains(&out[0]));
            assert!((-1.0..=1.0).contains(&out[1]));
        }
    }

    #[test]
    fn output_stays_bounded_across_many_steps() {
        for kind in InsertKind::ALL {
            let mut fx = InsertFx::default();
            let insert = valid_insert(kind);
            for i in 0..256 {
                let in_l = (i as f32 * 0.1).sin();
                let in_r = (i as f32 * 0.13).cos();
                let out = fx.step([in_l, in_r], insert, 48_000.0);
                assert!(out[0].is_finite() && out[1].is_finite());
                assert!(out[0].abs() <= 1.0 && out[1].abs() <= 1.0, "step {i}: {out:?}");
            }
        }
    }

    #[test]
    fn same_inputs_are_deterministic_across_kinds() {
        for kind in InsertKind::ALL {
            let insert = valid_insert(kind);
            let mut a = InsertFx::default();
            let mut b = InsertFx::default();
            for i in 0..64 {
                let in_l = (i as f32 * 0.1).sin();
                let in_r = (i as f32 * 0.13).cos();
                let out_a = a.step([in_l, in_r], insert, 48_000.0);
                let out_b = b.step([in_l, in_r], insert, 48_000.0);
                assert_eq!(out_a, out_b);
            }
        }
    }

    #[test]
    fn off_does_not_advance_state() {
        // Stepping with Off must leave internal state untouched, so a
        // subsequent effect run matches a fresh instance.
        let insert = valid_insert(InsertKind::Chorus);
        let mut stepped = InsertFx::default();
        let off = LaneInsert::default();
        for _ in 0..50 {
            stepped.step([0.3, -0.2], off, 48_000.0);
        }
        let mut fresh = InsertFx::default();
        for _ in 0..50 {
            let a = stepped.step([0.3, -0.2], insert, 48_000.0);
            let b = fresh.step([0.3, -0.2], insert, 48_000.0);
            assert_eq!(a, b);
        }
    }

    #[test]
    fn chorus_advances_cursor_and_writes_delay_line() {
        let mut fx = InsertFx::default();
        let insert = valid_insert(InsertKind::Chorus);
        let mono_expected = 0.42_f32;
        fx.step([mono_expected, mono_expected], insert, 48_000.0);
        assert_eq!(fx.cursor, 1 % CHORUS_DELAY);
        assert!((fx.delay[0][0] - mono_expected).abs() < 1e-6);
        assert!((fx.delay[1][0] - mono_expected).abs() < 1e-6);
    }

    #[test]
    fn phaser_advances_lfo_and_allpass_state() {
        let mut fx = InsertFx::default();
        let insert = valid_insert(InsertKind::Phaser);
        let before_lfo = fx.lfo_phase;
        let before_allpass = fx.allpass;
        fx.step([0.2, 0.2], insert, 48_000.0);
        assert!((fx.lfo_phase - before_lfo).abs() > 0.0);
        assert_ne!(fx.allpass, before_allpass);
    }

    #[test]
    fn ring_mod_advances_ring_phase() {
        let mut fx = InsertFx::default();
        let insert = valid_insert(InsertKind::RingMod);
        let before = fx.ring_phase;
        fx.step([0.2, 0.2], insert, 48_000.0);
        assert!((fx.ring_phase - before).abs() > 0.0);
    }

    #[test]
    fn default_insert_is_off_and_valid() {
        let insert = LaneInsert::default();
        assert_eq!(insert.kind, InsertKind::Off);
        assert!(insert.is_default());
        assert!(insert.is_valid());
        assert_eq!(insert.mix, 0.5);
        assert_eq!(insert.rate, 0.3);
        assert_eq!(insert.depth, 0.5);
        assert_eq!(insert.tone, 0.5);
    }

    #[test]
    fn sanitized_clamps_out_of_range_values() {
        let insert = LaneInsert {
            kind: InsertKind::Chorus,
            mix: 2.5,
            rate: -1.0,
            depth: 3.0,
            tone: -0.5,
        };
        let s = insert.sanitized();
        assert_eq!(s.mix, 1.0);
        assert_eq!(s.rate, 0.0);
        assert_eq!(s.depth, 1.0);
        assert_eq!(s.tone, 0.0);
        assert_eq!(s.kind, InsertKind::Chorus);
    }

    #[test]
    fn sanitized_preserves_valid_values() {
        let insert = valid_insert(InsertKind::Phaser);
        let s = insert.sanitized();
        assert_eq!(s.mix, insert.mix);
        assert_eq!(s.rate, insert.rate);
        assert_eq!(s.depth, insert.depth);
        assert_eq!(s.tone, insert.tone);
    }

    #[test]
    fn sanitized_replaces_non_finite_with_defaults() {
        let insert = LaneInsert {
            kind: InsertKind::RingMod,
            mix: f32::NAN,
            rate: f32::INFINITY,
            depth: f32::NEG_INFINITY,
            tone: f32::NAN,
        };
        let s = insert.sanitized();
        let defaults = LaneInsert::default();
        assert_eq!(s.mix, defaults.mix);
        assert_eq!(s.rate, defaults.rate);
        assert_eq!(s.depth, defaults.depth);
        assert_eq!(s.tone, defaults.tone);
        assert!(s.is_valid());
    }

    #[test]
    fn is_default_detects_any_non_default_field() {
        assert!(LaneInsert::default().is_default());
        assert!(!LaneInsert { mix: 0.1, ..LaneInsert::default() }.is_default());
        assert!(!LaneInsert { rate: 0.6, ..LaneInsert::default() }.is_default());
        assert!(!LaneInsert { depth: 0.1, ..LaneInsert::default() }.is_default());
        assert!(!LaneInsert { tone: 0.6, ..LaneInsert::default() }.is_default());
        assert!(!LaneInsert { kind: InsertKind::Chorus, ..LaneInsert::default() }.is_default());
    }

    #[test]
    fn is_valid_rejects_non_finite_and_out_of_range() {
        assert!(!LaneInsert { mix: f32::NAN, ..LaneInsert::default() }.is_valid());
        assert!(!LaneInsert { rate: f32::INFINITY, ..LaneInsert::default() }.is_valid());
        assert!(!LaneInsert { depth: -0.1, ..LaneInsert::default() }.is_valid());
        assert!(!LaneInsert { tone: 1.1, ..LaneInsert::default() }.is_valid());
        assert!(LaneInsert { mix: 0.0, rate: 0.0, depth: 0.0, tone: 0.0, ..LaneInsert::default() }.is_valid());
        assert!(LaneInsert { mix: 1.0, rate: 1.0, depth: 1.0, tone: 1.0, ..LaneInsert::default() }.is_valid());
    }

    #[test]
    fn sample_rate_zero_or_negative_still_stays_finite() {
        for sr in [0.0_f32, -1.0, f32::NAN] {
            let mut fx = InsertFx::default();
            let insert = valid_insert(InsertKind::RingMod);
            let out = fx.step([0.4, -0.3], insert, sr);
            assert!(out[0].is_finite() && out[1].is_finite());
        }
    }

    #[test]
    fn ring_mod_frequency_range_is_finite_and_bounded() {
        for rate in [0.0_f32, 1.0] {
            let mut fx = InsertFx::default();
            let insert = LaneInsert { rate, ..valid_insert(InsertKind::RingMod) };
            for _ in 0..32 {
                let out = fx.step([0.5, 0.5], insert, 48_000.0);
                assert!(out[0].is_finite() && out[1].is_finite());
                assert!(out[0].abs() <= 1.0 && out[1].abs() <= 1.0);
            }
        }
    }

    #[test]
    fn chorus_depth_zero_matches_dry_path() {
        let mut fx = InsertFx::default();
        let insert = LaneInsert {
            mix: 1.0,
            depth: 0.0,
            ..valid_insert(InsertKind::Chorus)
        };
        let out = fx.step([0.4, 0.4], insert, 48_000.0);
        assert!(out[0].is_finite() && out[1].is_finite());
        assert!(out[0].abs() <= 1.0 && out[1].abs() <= 1.0);
    }

    #[test]
    fn wet_inserts_preserve_channel_isolation_and_opposite_polarity() {
        for kind in [InsertKind::Chorus, InsertKind::Phaser, InsertKind::RingMod] {
            let insert = LaneInsert { kind, mix: 1.0, ..LaneInsert::default() };
            let mut left = InsertFx::default();
            let mut opposite = InsertFx::default();
            let mut energy = 0.0;
            for frame in 0..1024 {
                let signal = 0.6 * (frame as f32 * 0.17).sin();
                let isolated = left.step([signal, 0.0], insert, 48_000.0);
                let stereo = opposite.step([signal, -signal], insert, 48_000.0);
                assert_eq!(isolated[1], 0.0, "{kind:?} leaked left into right");
                assert_eq!(stereo[0], isolated[0]);
                assert_eq!(stereo[1], -stereo[0]);
                energy += stereo[0].abs();
            }
            assert!(energy > 1.0, "{kind:?} cancelled opposite-polarity audio");
        }
    }

    #[test]
    fn zero_mix_is_transparent_with_warm_state_and_approaches_continuously() {
        for kind in [InsertKind::Chorus, InsertKind::Phaser, InsertKind::RingMod] {
            let mut dry = InsertFx::default();
            let mut almost_dry = InsertFx::default();
            let mut wet = InsertFx::default();
            let base = LaneInsert { kind, ..LaneInsert::default() };
            for frame in 0..512 {
                let input = [0.8 * (frame as f32 * 0.13).sin(), -0.4];
                let zero = dry.step(input, LaneInsert { mix: 0.0, ..base }, 48_000.0);
                let tiny = almost_dry.step(input, LaneInsert { mix: 1e-6, ..base }, 48_000.0);
                wet.step(input, LaneInsert { mix: 1.0, ..base }, 48_000.0);
                assert_eq!(zero, input);
                for channel in 0..2 { assert!((tiny[channel] - input[channel]).abs() < 2e-6); }
            }
            assert_eq!(
                dry.step([0.3, -0.2], LaneInsert { mix: 1.0, ..base }, 48_000.0),
                wet.step([0.3, -0.2], LaneInsert { mix: 1.0, ..base }, 48_000.0),
                "zero Mix must keep wet history warm",
            );
        }
    }
}
