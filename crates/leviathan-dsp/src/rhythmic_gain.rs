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
}
