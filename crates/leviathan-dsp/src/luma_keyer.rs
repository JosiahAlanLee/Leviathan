// SPDX-License-Identifier: BSD-3-Clause
//! No_std radial luma comparator for the LumaKeyer (`LMK`) patch node.
//!
//! See `docs/LUMA_KEYER.md`. This module owns the decision logic only: the
//! per-frame luma probe, eight per-wedge comparators with individual
//! hysteresis, and the held 8-bit word. Transport, patch ports and the GPU
//! probe are wired elsewhere.

/// Per-frame luma probe: the mean luminance of eight radial wedges, clockwise
/// from the top of the frame. Each value is `0..=1`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LumaProbe {
    pub wedges: [f32; 8],
}

impl LumaProbe {
    /// Mean wedge luminance, `0..=1`.
    pub fn mean(&self) -> f32 {
        let sum: f32 = self.wedges.iter().sum();
        (sum / self.wedges.len() as f32).clamp(0.0, 1.0)
    }

    /// Clamp every wedge to `0..=1` and drop non-finite values to zero.
    pub fn sanitized(mut self) -> Self {
        for value in &mut self.wedges {
            *value = if value.is_finite() { value.clamp(0.0, 1.0) } else { 0.0 };
        }
        self
    }
}

/// One wedge comparator with its own hysteresis.
#[derive(Clone, Copy, Debug)]
pub struct WedgeComparator {
    high: bool,
    hysteresis: f32,
}

impl WedgeComparator {
    pub fn new(hysteresis: f32) -> Self {
        Self { high: false, hysteresis: hysteresis.clamp(0.0, 1.0) }
    }

    pub fn set_hysteresis(&mut self, hysteresis: f32) {
        self.hysteresis = hysteresis.clamp(0.0, 1.0);
    }

    pub fn is_high(&self) -> bool {
        self.high
    }

    /// Update from a sanitized luma against a threshold. Rising edges cross at
    /// `threshold`; falling edges cross at `threshold - hysteresis`, so a bit
    /// cannot chatter around its threshold.
    pub fn update(&mut self, luma: f32, threshold: f32) -> bool {
        let luma = if luma.is_finite() { luma.clamp(0.0, 1.0) } else { 0.0 };
        let threshold = if threshold.is_finite() { threshold.clamp(0.0, 1.0) } else { 0.5 };
        let fall = (threshold - self.hysteresis).max(0.0);
        self.high = if self.high { luma >= fall } else { luma >= threshold };
        self.high
    }
}

/// The LumaKeyer's held byte: eight comparators against a shared threshold,
/// with a CV-style threshold offset and hold-last-word semantics.
#[derive(Clone, Debug)]
pub struct LumaKeyer {
    comparators: [WedgeComparator; 8],
    threshold: f32,
    offset: f32,
    held: u8,
}

impl Default for LumaKeyer {
    fn default() -> Self {
        Self {
            comparators: core::array::from_fn(|_| WedgeComparator::new(0.02)),
            threshold: 0.5,
            offset: 0.0,
            held: 0,
        }
    }
}

impl LumaKeyer {
    pub fn new(threshold: f32, hysteresis: f32) -> Self {
        let mut keyer = Self::default();
        keyer.set_threshold(threshold);
        for bit in 0..8 {
            keyer.set_hysteresis(bit, hysteresis);
        }
        keyer
    }

    pub fn set_threshold(&mut self, threshold: f32) {
        self.threshold = if threshold.is_finite() { threshold.clamp(0.0, 1.0) } else { 0.5 };
    }

    pub fn set_offset(&mut self, offset: f32) {
        self.offset = if offset.is_finite() { offset.clamp(-1.0, 1.0) } else { 0.0 };
    }

    pub fn set_hysteresis(&mut self, bit: usize, hysteresis: f32) {
        if bit < self.comparators.len() {
            self.comparators[bit].set_hysteresis(hysteresis);
        }
    }

    /// The last latched word. When no new probe arrives, this keeps its value
    /// (hold-last-word), so a stopped visual source never clears the byte.
    pub fn word(&self) -> u8 {
        self.held
    }

    /// Latch a new probe and return the resulting byte.
    pub fn update(&mut self, probe: LumaProbe) -> u8 {
        let probe = probe.sanitized();
        let threshold = (self.threshold + self.offset).clamp(0.0, 1.0);
        let mut word = 0u8;
        for (bit, &luma) in probe.wedges.iter().enumerate() {
            if self.comparators[bit].update(luma, threshold) {
                word |= 1 << bit;
            }
        }
        self.held = word;
        word
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn probe(values: [f32; 8]) -> LumaProbe {
        LumaProbe { wedges: values }
    }

    #[test]
    fn probe_mean_is_the_wedge_average_clamped() {
        assert_eq!(probe([0.5; 8]).mean(), 0.5);
        assert_eq!(probe([1.0; 8]).mean(), 1.0);
        assert_eq!(probe([0.0; 8]).mean(), 0.0);
        assert_eq!(probe([0.25, 0.75, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]).mean(), 0.125);
    }

    #[test]
    fn probe_sanitizes_non_finite_and_out_of_range() {
        let clean = probe([-1.0, 2.0, f32::NAN, f32::INFINITY, 0.0, 0.5, 1.0, f32::NEG_INFINITY])
            .sanitized();
        assert_eq!(clean.wedges, [0.0, 1.0, 0.0, 0.0, 0.0, 0.5, 1.0, 0.0]);
    }

    #[test]
    fn comparator_rises_at_threshold_and_falls_below_hysteresis() {
        let mut cmp = WedgeComparator::new(0.1);
        assert!(!cmp.update(0.49, 0.5));
        assert!(cmp.update(0.5, 0.5));
        // Above the falling edge, the bit stays latched.
        assert!(cmp.update(0.41, 0.5));
        // Below the falling edge, it releases.
        assert!(!cmp.update(0.39, 0.5));
    }

    #[test]
    fn keyer_latches_a_radial_word_from_the_shared_threshold() {
        let mut keyer = LumaKeyer::new(0.5, 0.0);
        let word = keyer.update(probe([0.0, 0.25, 0.5, 0.75, 1.0, 0.0, 0.0, 0.0]));
        assert_eq!(word, 0b0001_1100);
    }

    #[test]
    fn threshold_offset_moves_the_whole_ladder() {
        let mut keyer = LumaKeyer::new(0.5, 0.0);
        let dim = probe([0.4; 8]);
        assert_eq!(keyer.update(dim), 0);
        keyer.set_offset(-0.2);
        assert_eq!(keyer.update(dim), 0xff);
    }

    #[test]
    fn per_bit_hysteresis_is_independent() {
        let mut keyer = LumaKeyer::new(0.5, 0.0);
        keyer.set_hysteresis(0, 0.4);
        assert_eq!(keyer.update(probe([1.0; 8])), 0xff);
        // A dip below the shared threshold releases every bit except bit 0,
        // whose wide hysteresis keeps it latched down to 0.1.
        let dip = probe([0.2; 8]);
        assert_eq!(keyer.update(dip), 0b0000_0001);
        // Below bit 0's falling edge it releases too.
        assert_eq!(keyer.update(probe([0.05; 8])), 0);
    }

    #[test]
    fn stopped_source_holds_the_last_word() {
        let mut keyer = LumaKeyer::new(0.5, 0.0);
        keyer.update(probe([1.0; 8]));
        assert_eq!(keyer.word(), 0xff);
        // No further probe: the held byte is unchanged.
        assert_eq!(keyer.word(), 0xff);
    }
}
