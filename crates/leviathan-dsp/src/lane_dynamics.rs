// SPDX-License-Identifier: BSD-3-Clause
//! Settings and per-lane state for the mixer dynamics stages.
use crate::dynamics::{
    Compressor, CompressorParams, HighPass, HighPassParams, Stereo, StereoParams,
};
use leviathan_core::NUM_LANES;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LaneDynamics {
    pub high_pass: HighPassParams,
    pub compressor: CompressorParams,
    pub width: StereoParams,
    /// Zero-based external detector lane. None uses the lane's own signal.
    pub sidechain_from_lane: Option<u8>,
}

impl LaneDynamics {
    pub fn is_valid(self, lane: usize) -> bool {
        self.invalid_field(lane).is_none()
    }

    pub fn invalid_field(self, lane: usize) -> Option<&'static str> {
        self.high_pass
            .invalid_field()
            .or_else(|| self.compressor.invalid_field())
            .or_else(|| self.width.invalid_field())
            .or_else(|| {
                self.sidechain_from_lane
                    .map(usize::from)
                    .filter(|&source| source >= NUM_LANES || source == lane)
                    .map(|_| "sidechain_from_lane")
            })
    }

    pub fn is_enabled(self) -> bool {
        self.high_pass.enabled || self.compressor.enabled || self.width.enabled
    }
}

#[derive(Default)]
pub(crate) struct LaneDynamicsProcessor {
    pub high_pass: HighPass,
    pub compressor: Compressor,
    pub width: Stereo,
    pub sidechain_index: Option<usize>,
}

impl LaneDynamicsProcessor {
    pub fn configure(&mut self, settings: LaneDynamics, rate: f32) {
        let sidechain_index = settings.sidechain_from_lane.map(usize::from);
        if self.sidechain_index != sidechain_index {
            self.sidechain_index = sidechain_index;
            self.compressor.reset();
        }
        self.compressor.configure(settings.compressor, rate);
        self.high_pass.configure(settings.high_pass, rate);
        self.width.configure(settings.width, rate);
    }

    pub fn reset(&mut self) {
        self.high_pass.reset();
        self.compressor.reset();
        self.width.reset();
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn default_lane_dynamics_disables_all_stages() {
        let d = LaneDynamics::default();
        assert!(!d.high_pass.enabled);
        assert!(!d.compressor.enabled);
        assert!(!d.width.enabled);
    }

    #[test]
    fn default_lane_dynamics_uses_documented_defaults() {
        let d = LaneDynamics::default();
        assert_eq!(d.high_pass.frequency_hz, 30.0);
        assert_eq!(d.high_pass.slope_db_per_octave, 12);
        assert_eq!(d.compressor.threshold_dbfs, -12.0);
        assert_eq!(d.compressor.ratio, 2.0);
        assert_eq!(d.width.width_pct, 100.0);
        assert!(!d.width.bass_mono);
        assert_eq!(d.width.crossover_hz, 120.0);
    }

    #[test]
    fn default_lane_dynamics_is_self_equal() {
        assert_eq!(LaneDynamics::default(), LaneDynamics::default());
    }

    #[test]
    fn default_lane_dynamics_passes_validity_checks() {
        let d = LaneDynamics::default();
        assert!(d.high_pass.is_valid());
        assert!(d.width.is_valid());
    }

    #[test]
    fn high_pass_params_accepts_documented_range() {
        let mut p = HighPassParams {
            enabled: true,
            frequency_hz: 10.0,
            slope_db_per_octave: 12,
        };
        assert!(p.is_valid());
        p.frequency_hz = 22_000.0;
        assert!(p.is_valid());
    }

    #[test]
    fn high_pass_params_rejects_out_of_range_inputs() {
        let mut p = HighPassParams {
            enabled: true,
            frequency_hz: 9.99_f32,
            slope_db_per_octave: 12,
        };
        assert!(!p.is_valid());
        p.frequency_hz = 22_000.1_f32;
        assert!(!p.is_valid());
        p.frequency_hz = 100.0;
        assert!(p.is_valid());
    }

    #[test]
    fn stereo_params_accepts_documented_range() {
        let mut p = StereoParams {
            enabled: true,
            width_pct: 0.0,
            bass_mono: false,
            crossover_hz: 20.0,
        };
        assert!(p.is_valid());
        p.width_pct = 200.0;
        p.crossover_hz = 500.0;
        assert!(p.is_valid());
    }

    #[test]
    fn stereo_params_rejects_out_of_range_inputs() {
        let mut p = StereoParams {
            enabled: true,
            width_pct: 200.1_f32,
            bass_mono: false,
            crossover_hz: 20.0,
        };
        assert!(!p.is_valid());
        p.width_pct = 100.0;
        p.crossover_hz = 19.9_f32;
        assert!(!p.is_valid());
        p.crossover_hz = 500.1_f32;
        assert!(!p.is_valid());
        p.crossover_hz = 120.0;
        p.width_pct = -0.1_f32;
        assert!(!p.is_valid());
    }
}
