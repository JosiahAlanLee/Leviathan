/// One triangle sweep measured in four-beat bars. Endpoints are reached at
/// the start and midpoint of the cycle, independent of note attacks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LaneSweep {
    pub bars: u8,
    pub cutoff_hz: Option<[f32; 2]>,
    pub level: Option<[f32; 2]>,
}

impl LaneSweep {
    pub fn is_valid(self) -> bool {
        (1..=32).contains(&self.bars)
            && self.cutoff_hz.is_none_or(|ends| ends.iter().all(|f| (20.0..=20_000.0).contains(f)))
            && self.level.is_none_or(|ends| ends.iter().all(|gain| (0.0..=2.0).contains(gain)))
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct SweepState {
    phase: f32,
    low_pass: [f32; 2],
}

impl SweepState {
    pub(crate) fn step(&mut self, mut signal: [f32; 2], sweep: LaneSweep, beat: Option<f64>, rate: f32) -> [f32; 2] {
        if let Some(beat) = beat {
            let cycles = beat / (4.0 * f64::from(sweep.bars));
            self.phase = (cycles % 1.0) as f32;
        }
        let triangle = 1.0 - (2.0 * self.phase - 1.0).abs();
        let interpolate = |[first, second]: [f32; 2]| first + triangle * (second - first);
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
