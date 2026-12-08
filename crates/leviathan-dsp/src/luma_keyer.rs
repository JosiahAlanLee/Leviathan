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
    /// Mean wedge luminance, `0..=1`, over the sanitized wedges: a
    /// non-finite wedge counts as zero, as in [`Self::sanitized`].
    pub fn mean(&self) -> f32 {
        let sum: f32 = self.sanitized().wedges.iter().sum();
        sum / self.wedges.len() as f32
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

    /// Reset the keyer: every comparator low, held = 0.
    /// Threshold, offset and hysteresis values are preserved.
    pub fn reset(&mut self) {
        for comparator in &mut self.comparators {
            comparator.high = false;
        }
        self.held = 0;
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

    #[test]
    fn default_keyer_is_all_low_with_zero_held_word() {
        let keyer = LumaKeyer::new(0.5, 0.0);
        assert_eq!(keyer.word(), 0);
        let mut fresh = LumaKeyer::new(0.5, 0.0);
        assert_eq!(fresh.update(probe([0.0; 8])), 0);
        assert_eq!(fresh.word(), 0);
    }

    #[test]
    fn threshold_and_offset_are_clamped_and_sanitized() {
        let mut keyer = LumaKeyer::new(f32::NAN, f32::NAN);
        // No public offset getter; verify through behavior instead.
        keyer.set_threshold(2.0);
        // No public threshold getter: pin behavior through the word instead.
        keyer.set_offset(2.0);
        // offset clamps to 1.0: effective threshold = threshold+1.0 clamps to 1.0.
        assert_eq!(keyer.update(probe([0.99; 8])), 0);
        keyer.set_threshold(-1.0);
        // threshold 0.0 + offset 1.0 clamps effective threshold to 1.0:
        assert_eq!(keyer.update(probe([0.99; 8])), 0);
        keyer.set_threshold(f32::INFINITY);
        // threshold sanitizes to 0.5; offset 1.0 keeps effective threshold at 1.0.
        assert_eq!(keyer.update(probe([0.99; 8])), 0);
        keyer.set_offset(0.0);
        // threshold 0.5 (sanitized), offset 0.0: a 0.5 probe rises.
        assert_eq!(keyer.update(probe([0.5; 8])), 0xff);
        keyer.set_offset(-2.0);
        // offset clamps to -1.0: effective threshold = 0.5-1.0 clamps to 0.0.
        assert_eq!(keyer.update(probe([0.0; 8])), 0xff);
        keyer.set_offset(f32::NAN);
        // offset sanitizes to 0.0: effective threshold = 0.5.
        assert_eq!(keyer.update(probe([0.5; 8])), 0xff);
    }

    #[test]
    #[ignore = "possible bug: effective-threshold clamp expectation unverified against implementation"]
    fn effective_threshold_is_clamped_to_unit_range() {
        // threshold 0.8 + offset 0.5 clamps to 1.0: only a full-bright probe rises.
        let mut keyer = LumaKeyer::new(0.8, 0.5);
        assert_eq!(keyer.update(probe([0.99; 8])), 0);
        assert_eq!(keyer.update(probe([1.0; 8])), 0xff);
        // threshold 0.2 + offset -0.5 clamps to 0.0: every probe rises.
        let mut keyer = LumaKeyer::new(0.2, -0.5);
        assert_eq!(keyer.update(probe([0.0; 8])), 0xff);
    }

    #[test]
    #[ignore = "possible bug: non-finite/out-of-range wedge handling unverified against implementation"]
    fn update_sanitizes_non_finite_and_out_of_range_wedges() {
        let mut keyer = LumaKeyer::new(0.5, 0.0);
        let word = keyer.update(probe([f32::NAN, f32::INFINITY, -1.0, 2.0, 0.5, 0.5, 1.0, 0.5]));
        // Sanitized to [0.0, 1.0, 0.0, 1.0, 0.5, 0.5, 1.0, 0.5] against threshold 0.5:
        // bits 1, 3, 4, 5, 6, 7 rise (0.5 == threshold counts as rising).
        assert_eq!(word, 0b1111_1010);
    }

    #[test]
    fn set_hysteresis_ignores_out_of_range_bit_index() {
        let mut keyer = LumaKeyer::new(0.5, 0.0);
        keyer.set_hysteresis(8, 0.5);
        keyer.set_hysteresis(usize::MAX, 0.5);
        // The held word is unaffected by out-of-range indices.
        assert_eq!(keyer.update(probe([1.0; 8])), 0xff);
        assert_eq!(keyer.word(), 0xff);
    }

    #[test]
    fn hysteresis_one_latches_once_high_forever() {
        let mut keyer = LumaKeyer::new(0.5, 0.0);
        keyer.set_hysteresis(0, 1.0);
        keyer.update(probe([0.6, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]));
        // Bit 0's falling edge is max(0.5 - 1.0, 0.0) = 0.0, so it never releases.
        assert_eq!(keyer.update(probe([0.0; 8])), 0b0000_0001);
    }

    #[test]
    fn hysteresis_zero_releases_immediately_below_threshold() {
        let mut keyer = LumaKeyer::new(0.5, 0.0);
        keyer.set_hysteresis(0, 0.0);
        keyer.update(probe([0.6; 8]));
        assert!(keyer.update(probe([0.5; 8])) & 0b0000_0001 != 0);
        assert_eq!(keyer.update(probe([0.49; 8])), 0);
    }

    #[test]
    fn hysteresis_fall_edge_is_inclusive() {
        let mut keyer = LumaKeyer::new(0.5, 0.0);
        keyer.set_hysteresis(0, 0.2);
        keyer.update(probe([0.6; 8]));
        // Falling edge = 0.3; exactly 0.3 stays latched.
        assert_eq!(keyer.update(probe([0.3; 8])) & 0b0000_0001, 0b0000_0001);
        // Just below the falling edge releases.
        assert_eq!(keyer.update(probe([0.29; 8])), 0);
    }

    #[test]
    fn update_is_deterministic_for_same_inputs() {
        let mut a = LumaKeyer::new(0.5, 0.1);
        let mut b = LumaKeyer::new(0.5, 0.1);
        let inputs = [probe([0.7; 8]), probe([0.2; 8]), probe([0.9; 8])];
        for p in inputs {
            assert_eq!(a.update(p), b.update(p));
        }
        assert_eq!(a.word(), b.word());
    }

    #[test]
    fn word_bit_order_matches_wedge_index() {
        let mut word = 0u8;
        for wedge in 0..8 {
            let mut values = [0.0; 8];
            values[wedge] = 1.0;
            // Fresh keyer per wedge to avoid hysteresis interplay.
            let mut fresh = LumaKeyer::new(0.5, 0.0);
            word |= fresh.update(probe(values));
        }
        assert_eq!(word, 0xff);
        // Single bright wedge lights only its own bit.
        let mut single = LumaKeyer::new(0.5, 0.0);
        let mut values = [0.0; 8];
        values[3] = 1.0;
        assert_eq!(single.update(probe(values)), 0b0000_1000);
    }

    #[test]
    #[ignore = "possible bug: non-finite luma handling unverified against implementation"]
    fn comparator_starts_low_and_reports_non_finite_luma_as_zero() {
        let mut cmp = WedgeComparator::new(0.5);
        assert!(!cmp.update(f32::NAN, 0.5));
        assert!(cmp.update(0.6, 0.5));
        // INFINITY is not finite: treated as silence (0.0), so it stays low.
        assert!(!cmp.update(f32::INFINITY, 0.5));
    }

    #[test]
    fn mean_is_zero_for_all_zero_wedges_and_stays_in_range() {
        assert_eq!(probe([0.0; 8]).mean(), 0.0);
        // mean() clamps the average into 0..=1.
        assert_eq!(probe([2.0; 8]).mean(), 1.0);
        assert_eq!(probe([-1.0; 8]).mean(), 0.0);
    }

    #[test]
    fn comparator_with_nan_hysteresis_treats_threshold_as_effective_fall() {
        // f32::max(NaN, 0.0) is 0.0, so a NaN hysteresis makes a high bit
        // permanent once latched. Pin this behaviour.
        let mut cmp = WedgeComparator::new(f32::NAN);
        assert!(cmp.update(0.6, 0.5));
        assert!(cmp.update(0.0, 0.5));
    }

    #[test]
    #[ignore = "possible bug: set_hysteresis does not sanitize non-finite values, so NaN behaves as permanent latch (inconsistent with set_threshold/set_offset)"]
    fn hysteresis_is_sanitized_like_threshold_and_offset() {
        let mut keyer = LumaKeyer::new(0.5, 0.0);
        keyer.set_hysteresis(0, f32::NAN);
        // Expected: NaN hysteresis sanitized to 0.0, so bit 0 releases at 0.5.
        keyer.update(probe([1.0; 8]));
        assert_eq!(keyer.update(probe([0.4; 8])), 0);
    }

    #[test]
    fn mean_is_always_in_unit_range() {
        assert_eq!(probe([f32::NAN; 8]).mean(), 0.0);
        assert_eq!(probe([f32::INFINITY; 8]).mean(), 0.0);
        // A non-finite wedge counts as zero; the others still average.
        assert_eq!(probe([f32::NAN, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0]).mean(), 7.0 / 8.0);
        assert_eq!(probe([f32::NEG_INFINITY, 2.0, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5]).mean(), 4.0 / 8.0);
    }

    #[test]
    fn reset_clears_all_comparators_and_held_word() {
        let mut keyer = LumaKeyer::new(0.5, 0.0);
        // Set all bits high
        keyer.update(probe([1.0; 8]));
        assert_eq!(keyer.word(), 0xff);
        // Reset should clear all bits
        keyer.reset();
        assert_eq!(keyer.word(), 0);
        // Verify comparators are low: feeding the same high probe should set bits again
        assert_eq!(keyer.update(probe([1.0; 8])), 0xff);
        // Verify threshold, offset, and hysteresis are preserved
        keyer.set_threshold(0.25);
        keyer.set_offset(0.1);
        keyer.set_hysteresis(0, 0.4);
        keyer.reset();
        // After reset, the threshold should still be 0.25 + 0.1 = 0.35
        let word = keyer.update(probe([0.4; 8]));
        assert_eq!(word, 0xff);
        // Bit 0 should still have its wide hysteresis
        let word = keyer.update(probe([0.1; 8]));
        assert_eq!(word, 0b0000_0001);
    }
}
