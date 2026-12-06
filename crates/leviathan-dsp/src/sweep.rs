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
}
