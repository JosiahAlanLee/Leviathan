use leviathan_core::modulation::ModulationShape;

/// A sweep over the transport clock, independent of note attacks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LaneSweep {
    pub bars: f32,
    pub phase: f32,
    pub shape: ModulationShape,
    pub cutoff_hz: Option<[f32; 2]>,
    pub level: Option<[f32; 2]>,
}

impl Default for LaneSweep {
    fn default() -> Self {
        Self { bars: 1.0, phase: 0.0, shape: ModulationShape::Triangle, cutoff_hz: None, level: None }
    }
}

impl LaneSweep {
    pub fn is_valid(self) -> bool {
        (1.0 / 16.0..=32.0).contains(&self.bars)
            && (-1.0..=1.0).contains(&self.phase)
            && self.cutoff_hz.is_none_or(|ends| ends.iter().all(|f| (20.0..=20_000.0).contains(f)))
            && self.level.is_none_or(|ends| ends.iter().all(|gain| (0.0..=2.0).contains(gain)))
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct SweepState {
    turns: f64,
    low_pass: [f32; 2],
}

impl SweepState {
    pub(crate) fn step(&mut self, mut signal: [f32; 2], sweep: LaneSweep, beat: Option<f64>, rate: f32) -> [f32; 2] {
        if let Some(beat) = beat {
            self.turns = beat / (4.0 * f64::from(sweep.bars));
        }
        let amount = sweep.shape.value(self.turns + f64::from(sweep.phase));
        let interpolate = |[first, second]: [f32; 2]| first + amount * (second - first);
        if let Some(ends) = sweep.cutoff_hz {
            let cutoff = interpolate(ends);
            let a = cutoff / (cutoff + rate / core::f32::consts::TAU);
            for (sample, state) in signal.iter_mut().zip(&mut self.low_pass) {
                *state = a * *sample + (1.0 - a) * *state;
                *sample = *state;
            }
        }
        if let Some(ends) = sweep.level {
            signal = signal.map(|sample| sample * interpolate(ends));
        }
        signal
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fractional_period_and_phase_use_the_transport_beat() {
        let mut state = SweepState::default();
        let sweep = LaneSweep {
            bars: 0.75,
            phase: 0.25,
            shape: ModulationShape::SawUp,
            level: Some([0.0, 2.0]),
            ..Default::default()
        };
        assert_eq!(state.step([1.0; 2], sweep, Some(0.0), 48_000.0), [0.5; 2]);
        assert_eq!(state.step([1.0; 2], sweep, Some(1.5), 48_000.0), [1.5; 2]);
        assert_eq!(state.step([1.0; 2], sweep, None, 48_000.0), [1.5; 2]);
        assert_eq!(state.step([1.0; 2], sweep, Some(3.0), 48_000.0), [0.5; 2]);
    }

    fn approx(a: f32, b: f32) -> bool {
        (a - b).abs() <= 1.0e-4 * b.abs().max(1.0)
    }

    #[test]
    fn default_lane_sweep_is_valid() {
        assert!(LaneSweep::default().is_valid());
    }

    #[test]
    fn is_valid_accepts_boundary_values() {
        let sweep = LaneSweep {
            bars: 1.0 / 16.0,
            phase: -1.0,
            shape: ModulationShape::Triangle,
            cutoff_hz: Some([20.0, 20_000.0]),
            level: Some([0.0, 2.0]),
        };
        assert!(sweep.is_valid());
        let sweep = LaneSweep { bars: 32.0, phase: 1.0, ..sweep };
        assert!(sweep.is_valid());
    }

    #[test]
    fn is_valid_rejects_out_of_range_bars_phase_cutoff_and_level() {
        assert!(!LaneSweep { bars: 1.0 / 16.0 - 0.001, ..Default::default() }.is_valid());
        assert!(!LaneSweep { bars: 32.0 + 0.001, ..Default::default() }.is_valid());
        assert!(!LaneSweep { phase: -1.0 - 0.001, ..Default::default() }.is_valid());
        assert!(!LaneSweep { phase: 1.0 + 0.001, ..Default::default() }.is_valid());
        assert!(!LaneSweep { cutoff_hz: Some([19.9, 1_000.0]), ..Default::default() }.is_valid());
        assert!(!LaneSweep { cutoff_hz: Some([1_000.0, 20_000.1]), ..Default::default() }.is_valid());
        assert!(!LaneSweep { level: Some([-0.001, 1.0]), ..Default::default() }.is_valid());
        assert!(!LaneSweep { level: Some([1.0, 2.001]), ..Default::default() }.is_valid());
    }

    #[test]
    fn is_valid_accepts_none_ends() {
        let sweep = LaneSweep { cutoff_hz: None, level: None, ..Default::default() };
        assert!(sweep.is_valid());
    }

    #[test]
    fn step_without_cutoff_or_level_passes_signal_through() {
        let mut state = SweepState::default();
        let sweep = LaneSweep { bars: 2.0, phase: 0.5, shape: ModulationShape::Sine, ..Default::default() };
        let out = state.step([0.25, -0.5], sweep, Some(3.0), 48_000.0);
        assert_eq!(out, [0.25, -0.5]);
    }

    #[test]
    fn step_level_interpolate_scales_both_channels() {
        let mut state = SweepState::default();
        let sweep = LaneSweep {
            bars: 1.0,
            phase: 0.0,
            shape: ModulationShape::SawUp,
            level: Some([1.0, 3.0]),
            ..Default::default()
        };
        // beat 2.0 -> turns 0.5 -> SawUp amount 0.5 -> scale 2.0
        let out = state.step([0.5; 2], sweep, Some(2.0), 48_000.0);
        assert!(approx(out[0], 1.0) && approx(out[1], 1.0));
    }

    #[test]
    fn step_with_beat_resets_turns_to_transport_value() {
        let mut state = SweepState::default();
        let sweep = LaneSweep { bars: 2.0, phase: 0.0, shape: ModulationShape::SawUp, level: Some([0.0, 2.0]), ..Default::default() };
        // beat 8.0 -> turns 1.0 -> SawUp amount 0.0 -> level 0.0
        assert_eq!(state.step([1.0; 2], sweep, Some(8.0), 48_000.0), [0.0; 2]);
        // beat 4.0 -> turns 0.5 -> level 1.0
        assert_eq!(state.step([1.0; 2], sweep, Some(4.0), 48_000.0), [1.0; 2]);
    }

    #[test]
    fn step_without_beat_keeps_previous_turns() {
        let mut state = SweepState::default();
        let sweep = LaneSweep { bars: 1.0, phase: 0.0, shape: ModulationShape::SawUp, level: Some([0.0, 2.0]), ..Default::default() };
        // beat 2.0 -> turns 0.5 -> level 1.0
        assert_eq!(state.step([1.0; 2], sweep, Some(2.0), 48_000.0), [1.0; 2]);
        // no beat: turns stay 0.5 -> level 1.0 again
        assert_eq!(state.step([1.0; 2], sweep, None, 48_000.0), [1.0; 2]);
    }

    #[test]
    fn step_is_deterministic_for_same_inputs() {
        let sweep = LaneSweep {
            bars: 0.75,
            phase: 0.25,
            shape: ModulationShape::Square,
            cutoff_hz: Some([1_000.0, 8_000.0]),
            level: Some([0.5, 1.5]),
        };
        let mut a = SweepState::default();
        let mut b = SweepState::default();
        for i in 0..64 {
            let beat = Some(f64::from(i));
            assert_eq!(a.step([0.3, -0.2], sweep, beat, 96_000.0), b.step([0.3, -0.2], sweep, beat, 96_000.0));
        }
    }

    #[test]
    fn step_low_pass_converges_toward_constant_input() {
        let mut state = SweepState::default();
        let sweep = LaneSweep {
            bars: 1.0,
            phase: 0.0,
            shape: ModulationShape::SawUp,
            cutoff_hz: Some([4_000.0, 4_000.0]),
            ..Default::default()
        };
        let mut out = [0.0; 2];
        for _ in 0..10_000 {
            out = state.step([0.8; 2], sweep, None, 48_000.0);
        }
        assert!(approx(out[0], 0.8) && approx(out[1], 0.8));
    }

    #[test]
    fn step_output_is_finite_across_valid_range() {
        for shape in ModulationShape::ALL {
            let mut state = SweepState::default();
            let sweep = LaneSweep {
                bars: 1.0 / 16.0,
                phase: 1.0,
                shape,
                cutoff_hz: Some([20.0, 20_000.0]),
                level: Some([0.0, 2.0]),
            };
            for i in 0..32 {
                let out = state.step([0.5, -0.5], sweep, Some(f64::from(i)), 96_000.0);
                assert!(out.iter().all(|s| s.is_finite()), "shape {shape:?} step {i} produced non-finite output");
            }
        }
    }

    #[test]
    fn step_with_zero_rate_passes_signal_through_with_valid_cutoff() {
        let mut state = SweepState::default();
        let sweep = LaneSweep {
            bars: 1.0,
            phase: 0.0,
            shape: ModulationShape::SawUp,
            cutoff_hz: Some([1_000.0, 1_000.0]),
            ..Default::default()
        };
        let out = state.step([0.5; 2], sweep, Some(0.0), 0.0);
        assert!(out.iter().all(|s| s.is_finite()));
        assert!(approx(out[0], 0.5) && approx(out[1], 0.5));
    }

    #[test]
    fn step_low_pass_state_persists_across_calls_and_fresh_state_matches_first_step() {
        let sweep = LaneSweep {
            bars: 1.0,
            phase: 0.0,
            shape: ModulationShape::SawUp,
            cutoff_hz: Some([200.0, 200.0]),
            ..Default::default()
        };
        let mut state = SweepState::default();
        let first = state.step([1.0; 2], sweep, Some(0.0), 48_000.0);
        let second = state.step([1.0; 2], sweep, Some(0.0), 48_000.0);
        assert_ne!(first, second, "filter state should move the second step");
        let mut fresh = SweepState::default();
        assert_eq!(fresh.step([1.0; 2], sweep, Some(0.0), 48_000.0), first);
    }
}
