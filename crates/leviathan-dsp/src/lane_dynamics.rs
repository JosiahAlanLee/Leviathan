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
