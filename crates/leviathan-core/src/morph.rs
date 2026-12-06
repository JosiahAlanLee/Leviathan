//! Fixed-capacity, allocation-free performance morph snapshots and resolution.
//!
//! Pure math and storage; no `std`. Snapshot labels are UI-only and live outside
//! this model. See `docs/PERFORMANCE_MORPH.md` for the ratified design.
use crate::control::ControlTarget;

pub const MAX_MORPH_SNAPSHOTS: usize = 8;
pub const MAX_SNAPSHOT_TARGETS: usize = 32;

/// One assigned `(target, value, depth)` entry. `depth = 0` (or `target =
/// None`) means the entry is inert and leaves the live base untouched.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct MorphEntry {
    pub target: ControlTarget,
    pub value: f32,
    pub depth: f32,
}

impl MorphEntry {
    pub fn inert(self) -> bool {
        self.target == ControlTarget::None || self.depth <= 0.0
    }

    pub fn sanitized(self) -> Self {
        let valid = self.target != ControlTarget::None
            && self.depth.is_finite()
            && self.depth > 0.0
            && self.value.is_finite();
        if valid {
            Self { target: self.target, value: self.value, depth: self.depth.clamp(0.0, 1.0) }
        } else {
            Self { target: self.target, value: 0.0, depth: 0.0 }
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct MorphSnapshot {
    pub entries: [MorphEntry; MAX_SNAPSHOT_TARGETS],
}

impl MorphSnapshot {
    pub fn is_empty(&self) -> bool {
        self.entries.iter().all(|entry| entry.inert())
    }

    pub fn entry(&self, target: ControlTarget) -> Option<MorphEntry> {
        self.entries.iter().copied().find(|entry| entry.target == target && !entry.inert())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct MorphBank {
    pub snapshots: [MorphSnapshot; MAX_MORPH_SNAPSHOTS],
    pub active_a: u8,
    pub active_b: u8,
}

impl MorphBank {
    pub fn has_active_targets(&self) -> bool {
        self.snapshot(self.active_a).is_some_and(|snapshot| !snapshot.is_empty())
            || self.snapshot(self.active_b).is_some_and(|snapshot| !snapshot.is_empty())
    }

    fn snapshot(&self, index: u8) -> Option<&MorphSnapshot> {
        self.snapshots.get(usize::from(index))
    }

    pub fn entries(&self, target: ControlTarget) -> (Option<MorphEntry>, Option<MorphEntry>) {
        let a = self.snapshot(self.active_a).and_then(|snapshot| snapshot.entry(target));
        let b = self.snapshot(self.active_b).and_then(|snapshot| snapshot.entry(target));
        (a, b)
    }
}

/// Effective value of one snapshot side relative to the live `base`.
#[inline]
pub fn effective(base: f32, entry: Option<MorphEntry>) -> f32 {
    match entry {
        None => base,
        Some(entry) => {
            let entry = entry.sanitized();
            if entry.inert() { base } else if entry.depth == 1.0 { entry.value } else { base + (entry.value - base) * entry.depth }
        }
    }
}

/// Blend snapshot A and B at morph `m` over a live base. Non-finite inputs fall
/// back to `base` (the inert side), and `m` clamps to `0..=1`.
#[inline]
pub fn resolve(base: f32, a: Option<MorphEntry>, b: Option<MorphEntry>, m: f32) -> f32 {
    let m = if m.is_finite() { m.clamp(0.0, 1.0) } else { 0.0 };
    let eff_a = effective(base, a);
    let eff_b = effective(base, b);
    // An unassigned/neutral target must remain bit-exact at every fader value.
    if eff_a == eff_b || m == 0.0 { return eff_a; }
    if m == 1.0 { return eff_b; }
    eff_a * (1.0 - m) + eff_b * m
}

/// Stepped variant for boolean/switch targets: threshold the blend at 0.5.
#[inline]
pub fn resolve_stepped(base: f32, a: Option<MorphEntry>, b: Option<MorphEntry>, m: f32) -> bool {
    resolve(base, a, b, m) >= 0.5
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(value: f32, depth: f32) -> MorphEntry {
        MorphEntry { target: ControlTarget::Mixer { lane: 0, parameter: 1 }, value, depth }
    }

    #[test]
    fn depth_zero_is_an_exact_no_op() {
        assert_eq!(resolve(0.5, Some(entry(1.0, 0.0)), Some(entry(0.0, 0.0)), 0.7), 0.5);
    }

    #[test]
    fn unassigned_neutral_and_full_depth_endpoints_are_bit_exact() {
        for base in [0.1, 0.3, -0.17, 123.456] {
            for m in [0.0, 0.13, 0.5, 0.93, 1.0] {
                assert_eq!(resolve(base, None, None, m), base);
                assert_eq!(resolve(base, Some(entry(base, 0.7)), Some(entry(base, 1.0)), m), base);
            }
            assert_eq!(effective(base, Some(entry(0.1, 1.0))), 0.1);
            assert_eq!(resolve(base, Some(entry(0.1, 1.0)), Some(entry(0.7, 1.0)), 0.0), 0.1);
            assert_eq!(resolve(base, Some(entry(0.1, 1.0)), Some(entry(0.7, 1.0)), 1.0), 0.7);
        }
    }

    #[test]
    fn endpoints_are_the_sides_not_base() {
        let a = Some(entry(0.8, 1.0));
        let b = Some(entry(0.2, 1.0));
        assert!((resolve(0.0, a, b, 0.0) - 0.8).abs() < 1e-6);
        assert!((resolve(0.0, a, b, 1.0) - 0.2).abs() < 1e-6);
        assert!((resolve(0.0, a, b, 0.5) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn single_sided_assignment_is_a_dry_to_wet_sweep() {
        let b = Some(entry(1.0, 1.0));
        assert!((resolve(0.25, None, b, 0.0) - 0.25).abs() < 1e-6);
        assert!((resolve(0.25, None, b, 1.0) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn non_finite_inputs_fall_back_to_base() {
        let bad = MorphEntry { target: ControlTarget::Mixer { lane: 0, parameter: 1 }, value: f32::NAN, depth: 1.0 };
        assert_eq!(resolve(0.4, Some(bad), None, f32::NAN), 0.4);
        assert_eq!(effective(0.4, Some(MorphEntry { value: 1.0, depth: f32::INFINITY, ..bad })), 0.4);
    }

    #[test]
    fn stepped_target_thresholds_at_half() {
        let a = Some(entry(0.0, 1.0));
        let b = Some(entry(1.0, 1.0));
        assert!(!resolve_stepped(0.5, a, b, 0.49));
        assert!(resolve_stepped(0.5, a, b, 0.51));
    }

    #[test]
    fn bank_lookup_and_active_targets() {
        let mut bank = MorphBank::default();
        bank.active_a = 0;
        bank.active_b = 1;
        bank.snapshots[1].entries[0] = entry(0.9, 1.0);
        assert!(bank.has_active_targets());
        let (a, b) = bank.entries(ControlTarget::Mixer { lane: 0, parameter: 1 });
        assert!(a.is_none());
        assert!(b.is_some_and(|e| (e.value - 0.9).abs() < 1e-6));
    }

    #[test]
    fn fixed_capacity_constants_are_eight_snapshots_of_thirty_two_targets() {
        assert_eq!(MAX_MORPH_SNAPSHOTS, 8);
        assert_eq!(MAX_SNAPSHOT_TARGETS, 32);
        assert_eq!(core::mem::size_of::<MorphSnapshot>(), 32 * core::mem::size_of::<MorphEntry>());
    }

    #[test]
    fn inert_entry_with_none_target_is_inert() {
        let e = MorphEntry { target: ControlTarget::None, value: 1.0, depth: 1.0 };
        assert!(e.inert());
        assert!(e.sanitized().inert());
    }

    #[test]
    fn inert_entry_with_zero_or_negative_depth_is_inert() {
        assert!(entry(1.0, 0.0).inert());
        assert!(entry(1.0, -0.5).inert());
        assert!(!entry(1.0, 0.5).inert());
    }

    #[test]
    fn sanitized_clamps_depth_above_one() {
        let s = entry(0.7, 2.5).sanitized();
        assert!((s.value - 0.7).abs() < 1e-7);
        assert!((s.depth - 1.0).abs() < 1e-7);
    }

    #[test]
    fn sanitized_zeroes_invalid_entries() {
        let nan_depth = entry(1.0, f32::NAN).sanitized();
        assert_eq!(nan_depth.value, 0.0);
        assert_eq!(nan_depth.depth, 0.0);
        assert!(nan_depth.inert());

        let inf_value = entry(f32::INFINITY, 0.5).sanitized();
        assert_eq!(inf_value.value, 0.0);
        assert_eq!(inf_value.depth, 0.0);
        assert!(inf_value.inert());

        let neg_depth = entry(1.0, -1.0).sanitized();
        assert!(neg_depth.inert());

        let none_target = MorphEntry { target: ControlTarget::None, value: 1.0, depth: 1.0 }.sanitized();
        assert_eq!(none_target.value, 0.0);
        assert_eq!(none_target.depth, 0.0);
        assert!(none_target.inert());
    }

    #[test]
    fn snapshot_is_empty_when_no_live_entries() {
        let snap = MorphSnapshot::default();
        assert!(snap.is_empty());

        let mut snap = MorphSnapshot::default();
        snap.entries[3] = entry(0.5, 0.0);
        assert!(snap.is_empty());

        snap.entries[3] = entry(0.5, 0.5);
        assert!(!snap.is_empty());
    }

    #[test]
    fn snapshot_entry_skips_inert_duplicates_and_missing_targets() {
        let target = ControlTarget::Mixer { lane: 0, parameter: 1 };
        let mut snap = MorphSnapshot::default();
        snap.entries[0] = MorphEntry { target, value: 1.0, depth: 0.0 };
        snap.entries[1] = MorphEntry { target, value: 0.5, depth: 1.0 };
        let found = snap.entry(target);
        assert!(found.is_some_and(|e| (e.value - 0.5).abs() < 1e-6));
        assert!(snap.entry(ControlTarget::Master { parameter: 9 }).is_none());
    }

    #[test]
    fn bank_entries_handle_out_of_range_active_indices() {
        let bank = MorphBank { active_a: 255, active_b: 200, ..MorphBank::default() };
        assert!(!bank.has_active_targets());
        let (a, b) = bank.entries(ControlTarget::Mixer { lane: 0, parameter: 1 });
        assert!(a.is_none() && b.is_none());
    }

    #[test]
    fn bank_has_active_targets_requires_nonempty_active_snapshot() {
        let mut bank = MorphBank::default();
        bank.active_a = 2;
        bank.active_b = 3;
        assert!(!bank.has_active_targets());
        bank.snapshots[3].entries[0] = entry(0.3, 0.5);
        assert!(bank.has_active_targets());
        bank.snapshots[3].entries[0] = entry(0.3, 0.0);
        assert!(!bank.has_active_targets());
    }

    #[test]
    fn effective_applies_depth_and_clamps_depth_above_one() {
        assert!((effective(0.2, Some(entry(1.0, 0.5))) - 0.6).abs() < 1e-6);
        assert!((effective(0.2, Some(entry(1.0, 4.0))) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn effective_none_and_inert_return_base() {
        assert_eq!(effective(0.42, None), 0.42);
        assert_eq!(effective(0.42, Some(entry(1.0, 0.0))), 0.42);
        assert_eq!(effective(0.42, Some(entry(f32::NAN, 1.0))), 0.42);
        assert_eq!(effective(0.42, Some(MorphEntry { target: ControlTarget::None, value: 1.0, depth: 1.0 })), 0.42);
    }

    #[test]
    fn resolve_clamps_morph_factor_and_handles_non_finite_morph() {
        let a = Some(entry(0.0, 1.0));
        let b = Some(entry(1.0, 1.0));
        assert!((resolve(0.5, a, b, -1.0) - 0.0).abs() < 1e-6);
        assert!((resolve(0.5, a, b, 2.0) - 1.0).abs() < 1e-6);
        assert!((resolve(0.5, a, b, f32::INFINITY) - 0.0).abs() < 1e-6);
        assert!((resolve(0.5, a, b, f32::NAN) - 0.0).abs() < 1e-6);
    }

    #[test]
    fn resolve_both_sides_none_returns_base() {
        assert_eq!(resolve(0.33, None, None, 0.7), 0.33);
    }

    #[test]
    fn resolve_is_deterministic_for_same_inputs() {
        let a = Some(entry(0.8, 0.7));
        let b = Some(entry(0.1, 0.9));
        let r1 = resolve(0.4, a, b, 0.3);
        let r2 = resolve(0.4, a, b, 0.3);
        assert_eq!(r1, r2);
    }

    #[test]
    fn resolve_stepped_exact_half_is_true() {
        let a = Some(entry(0.0, 1.0));
        let b = Some(entry(1.0, 1.0));
        assert!(resolve_stepped(0.5, a, b, 0.5));
    }

    #[test]
    fn resolve_stepped_non_finite_morph_uses_zero_side() {
        let a = Some(entry(1.0, 1.0));
        let b = Some(entry(0.0, 1.0));
        assert!(resolve_stepped(0.5, a, b, f32::NAN));
    }
}
