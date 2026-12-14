// SPDX-License-Identifier: BSD-3-Clause
//! Stereo-linked, beat-referenced gain. Phase comes from the score rather
//! than an accumulating oscillator so seeking and tempo changes stay aligned.

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    /// Maximum linear attenuation. Zero bypasses the shaper.
    pub depth: f32,
    /// Cycle duration in twelfths of a quarter note (including exact triplets).
    pub ticks: u8,
    /// Delay the minimum by this fraction of a cycle.
    pub offset: f32,
    pub hold: f32,
    /// Phase at which the gain reaches unity.
    pub recovery: f32,
    /// Fraction of the end of the cycle spent falling into the next hit.
    pub lead: f32,
    /// Fraction of the recovery completed at its midpoint.
    pub bend: f32,
}

impl Default for Shape {
    fn default() -> Self { Self { depth: 0., ..Self::EXCHANGE } }
}

impl Shape {
    // Original normalized breakpoints: (0,.075), (.105,.08), (.32,.55),
    // (.53,1), (.91,1), (1,.075). Keep the small slope across the hold.
    pub const EXCHANGE: Self = Self {
        depth: 0.925, ticks: 12, offset: 0., hold: 0.105,
        recovery: 0.53, lead: 0.09, bend: 0.47 / 0.92,
    };

    pub fn valid(&self) -> bool {
        (0.0..=1.).contains(&self.depth)
            && (3..=96).contains(&self.ticks)
            && (0.0..=1.).contains(&self.offset)
            && (0.0..=0.75).contains(&self.hold)
            && (0.02..=0.5).contains(&self.lead)
            && self.recovery >= self.hold + 0.02
            && self.recovery <= 1. - self.lead
            && (0.0..=1.).contains(&self.bend)
    }

    /// Gain at normalized phase before offset. Used by the editor as well.
    pub fn gain(&self, phase: f32, depth: f32) -> f32 {
        let p = phase - self.offset;
        let p = if p < 0. { p + 1. } else { p };
        let shoulder = if self.hold > 0. { 0.005 / 0.925 } else { 0. };
        let rise = if p < self.hold {
            shoulder * (p / self.hold)
        } else if p < self.recovery {
            let t = (p - self.hold) / (self.recovery - self.hold);
            let knee = 0.215 / 0.425;
            let r = if t < knee {
                self.bend * (t / knee)
            } else {
                self.bend + (1. - self.bend) * ((t - knee) / (1. - knee))
            };
            shoulder + (1. - shoulder) * r
        } else {
            ((1. - p) / self.lead).clamp(0., 1.)
        };
        (1. - depth * (1. - rise)).clamp(0., 1.)
    }

    pub(crate) fn at_beat(&self, beat: f64, depth: f32) -> f32 {
        if depth == 0. || !beat.is_finite() || beat < 0. { return 1.; }
        let cycles = beat * 12. / f64::from(self.ticks);
        self.gain((cycles - (cycles as u64) as f64) as f32, depth)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exchange_matches_the_original_144_bpm_envelope_at_every_sample() {
        let s = Shape::EXCHANGE;
        let points = [(0., 0.075), (0.105, 0.08), (0.32, 0.55), (0.53, 1.), (0.91, 1.), (1., 0.075)];
        for n in 0..20_000 {
            let phase = n as f64 / 20_000.;
            let pair = points.windows(2).find(|p| phase < p[1].0).unwrap();
            let [(a, x), (b, y)] = [pair[0], pair[1]];
            let expected = x + (y - x) * (phase - a) / (b - a);
            let gain = s.at_beat(512. + phase, s.depth);
            assert!((gain - expected as f32).abs() < 1e-6);
            let partial = s.at_beat(phase, s.depth * 0.64);
            assert!((partial - (0.36 + 0.64 * gain)).abs() < 1e-6);
        }
    }

    #[test]
    fn delayed_triplets_seek_without_drift_and_invalid_settings_fail() {
        let s = Shape { ticks: 4, offset: 0.5, depth: 1., hold: 0., ..Shape::default() };
        assert!(s.valid());
        for cycle in [0., 1., 10000., 3.] {
            assert!(s.at_beat((cycle + 0.5) / 3., 1.) < 1e-5);
            assert_eq!(s.at_beat((cycle + 1.2) / 3., 1.), 1.);
        }
        assert_eq!(s.at_beat(f64::NAN, 1.), 1.);
        assert!(!Shape { recovery: 0.95, ..s }.valid());
        assert!(!Shape { bend: f32::NAN, ..s }.valid());
        assert!(!Shape { ticks: 0, ..s }.valid());
    }

    #[test]
    fn default_shape_is_valid_with_unity_depth() {
        let d = Shape::default();
        assert!(d.valid());
        assert_eq!(d.depth, 0.);
        assert_eq!(d.ticks, Shape::EXCHANGE.ticks);
        assert_eq!(d.offset, Shape::EXCHANGE.offset);
        assert_eq!(d.hold, Shape::EXCHANGE.hold);
        assert_eq!(d.recovery, Shape::EXCHANGE.recovery);
        assert_eq!(d.lead, Shape::EXCHANGE.lead);
        assert_eq!(d.bend, Shape::EXCHANGE.bend);
    }

    #[test]
    fn exchange_shape_is_valid() {
        assert!(Shape::EXCHANGE.valid());
    }

    #[test]
    fn valid_accepts_exact_boundary_values() {
        let base = Shape::EXCHANGE;
        assert!(Shape { depth: 0., ..base }.valid());
        assert!(Shape { depth: 1., ..base }.valid());
        assert!(Shape { ticks: 3, ..base }.valid());
        assert!(Shape { ticks: 96, ..base }.valid());
        assert!(Shape { offset: 0., ..base }.valid());
        assert!(Shape { offset: 1., ..base }.valid());
        assert!(Shape { hold: 0., ..base }.valid());
        assert!(Shape { lead: 0.02, ..base }.valid());
        assert!(Shape { lead: 0.5, recovery: 0.5, ..base }.valid());
        assert!(Shape { bend: 0., ..base }.valid());
        assert!(Shape { bend: 1., ..base }.valid());
        // recovery exactly at hold + 0.02 and at 1 - lead.
        assert!(Shape { hold: 0.1, recovery: 0.1 + 0.02, lead: 0.2, ..base }.valid());
        assert!(Shape { hold: 0.1, recovery: 1. - 0.2, lead: 0.2, ..base }.valid());
        // hold exactly at 0.75 with recovery in range.
        assert!(Shape { hold: 0.75, recovery: 0.77, lead: 0.2, ..base }.valid());
    }

    #[test]
    fn valid_rejects_out_of_range_fields() {
        let base = Shape::EXCHANGE;
        assert!(!Shape { depth: -0.01, ..base }.valid());
        assert!(!Shape { depth: 1.01, ..base }.valid());
        assert!(!Shape { ticks: 2, ..base }.valid());
        assert!(!Shape { ticks: 97, ..base }.valid());
        assert!(!Shape { offset: -0.01, ..base }.valid());
        assert!(!Shape { offset: 1.01, ..base }.valid());
        assert!(!Shape { hold: 0.751, recovery: 0.8, ..base }.valid());
        assert!(!Shape { lead: 0.019, ..base }.valid());
        assert!(!Shape { lead: 0.501, ..base }.valid());
        assert!(!Shape { bend: -0.01, ..base }.valid());
        assert!(!Shape { bend: 1.01, ..base }.valid());
        // recovery below hold + 0.02.
        assert!(!Shape { hold: 0.1, recovery: 0.119, ..base }.valid());
        // recovery above 1 - lead.
        assert!(!Shape { lead: 0.09, recovery: 0.92, ..base }.valid());
    }

    #[test]
    fn valid_rejects_nan_fields() {
        let base = Shape::EXCHANGE;
        assert!(!Shape { depth: f32::NAN, ..base }.valid());
        assert!(!Shape { offset: f32::NAN, ..base }.valid());
        assert!(!Shape { hold: f32::NAN, ..base }.valid());
        assert!(!Shape { recovery: f32::NAN, ..base }.valid());
        assert!(!Shape { lead: f32::NAN, ..base }.valid());
        assert!(!Shape { bend: f32::NAN, ..base }.valid());
    }

    #[test]
    fn gain_is_unity_when_depth_is_zero() {
        let s = Shape::EXCHANGE;
        for i in 0..64 {
            let phase = i as f32 / 64.;
            assert_eq!(s.gain(phase, 0.), 1.);
        }
    }

    #[test]
    fn gain_wraps_negative_phase_by_one_cycle() {
        let s = Shape::EXCHANGE;
        for i in 0..64 {
            let phase = i as f32 / 64.;
            let wrapped = s.gain(phase - 1., 0.9);
            assert!((wrapped - s.gain(phase, 0.9)).abs() < 1e-7);
        }
    }

    #[test]
    fn gain_stays_finite_and_within_unit_range() {
        let s = Shape::EXCHANGE;
        for i in 0..128 {
            let phase = i as f32 / 128.;
            for depth in [0.0, 0.37, 1.0] {
                let g = s.gain(phase, depth);
                assert!(g.is_finite(), "phase {phase} depth {depth}: {g}");
                assert!((0.0..=1.0).contains(&g), "phase {phase} depth {depth}: {g}");
            }
        }
    }

    #[test]
    fn gain_is_deterministic_for_same_inputs() {
        let s = Shape::EXCHANGE;
        for i in 0..64 {
            let phase = i as f32 / 64.;
            assert_eq!(s.gain(phase, 0.8), s.gain(phase, 0.8));
        }
    }

    #[test]
    fn at_beat_is_unity_for_zero_depth_and_non_finite_or_negative_beats() {
        let s = Shape::EXCHANGE;
        assert_eq!(s.at_beat(f64::NAN, 0.0), 1.);
        assert_eq!(s.at_beat(f64::INFINITY, 0.0), 1.);
        assert_eq!(s.at_beat(-5., 0.0), 1.);
        assert_eq!(s.at_beat(f64::NAN, 0.5), 1.);
        assert_eq!(s.at_beat(f64::INFINITY, 0.5), 1.);
        assert_eq!(s.at_beat(f64::NEG_INFINITY, 0.5), 1.);
        assert_eq!(s.at_beat(-0.001, 0.5), 1.);
    }

    #[test]
    fn at_beat_is_one_cycle_periodic() {
        let s = Shape::EXCHANGE;
        let cycle_len = f64::from(s.ticks) / 12.;
        for i in 0..32 {
            let beat = i as f64 / 32. * cycle_len;
            assert!((s.at_beat(beat, 0.9) - s.at_beat(beat + cycle_len, 0.9)).abs() < 1e-6);
        }
    }

    #[test]
    fn at_beat_outputs_are_finite_and_within_unit_range() {
        let s = Shape::EXCHANGE;
        for i in 0..256 {
            let beat = i as f64 / 256. * 4.;
            let g = s.at_beat(beat, s.depth);
            assert!(g.is_finite(), "beat {beat}: {g}");
            assert!((0.0..=1.0).contains(&g), "beat {beat}: {g}");
            assert_eq!(g, s.at_beat(beat, s.depth));
        }
    }

    #[test]
    fn at_beat_zero_beat_matches_gain_at_zero_phase() {
        let s = Shape::EXCHANGE;
        assert_eq!(s.at_beat(0.0, 0.9), s.gain(0.0, 0.9));
    }
}
