//! Tempo-synced waveforms shared by score controls and lane sweeps.
use core::f32::consts::PI;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum ModulationShape {
    #[default]
    Triangle,
    Sine,
    SawUp,
    SawDown,
    Square,
}

impl ModulationShape {
    pub const ALL: [Self; 5] = [Self::Triangle, Self::Sine, Self::SawUp, Self::SawDown, Self::Square];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Triangle => "Triangle",
            Self::Sine => "Sine",
            Self::SawUp => "Saw up",
            Self::SawDown => "Saw down",
            Self::Square => "Square (smoothed)",
        }
    }

    /// Evaluate a unipolar wave at an absolute phase in turns.
    #[inline]
    pub fn value(self, turns: f64) -> f32 {
        let phase = (turns % 1.0) as f32;
        let phase = if phase < 0.0 { phase + 1.0 } else { phase };
        match self {
            Self::Triangle => 1.0 - (2.0 * phase - 1.0).abs(),
            Self::Sine => 0.5 - 0.5 * sine_cycle((phase + 0.25) % 1.0) / sine_cycle(0.25),
            Self::SawUp => phase,
            Self::SawDown => 1.0 - phase,
            Self::Square => 0.5 + 0.5 * (8.0 * sine_cycle(phase)).clamp(-1.0, 1.0),
        }
    }
}

/// Approximate sine for a phase already wrapped into one turn.
#[inline]
pub const fn sine_cycle(phase: f32) -> f32 {
    let turns = if phase <= 0.25 {
        phase
    } else if phase <= 0.75 {
        0.5 - phase
    } else {
        phase - 1.0
    };
    let x = turns * (2.0 * PI);
    let x2 = x * x;
    x * (1.0 + x2 * (-1.0 / 6.0 + x2 * (1.0 / 120.0 - x2 / 5040.0)))
}
