//! A bounded lookup plan for the active snapshot pair. Rebuild on bank/pair
//! changes, never scan eight stored snapshots on the per-sample path.
use crate::control::ControlTarget;
use crate::morph::{MorphBank, MorphEntry, MAX_SNAPSHOT_TARGETS};

/// Runtime target lookup shared by the reference bank and its compiled plan.
/// `affects` tests a domain/lane; the parameter is deliberately ignored.
pub trait MorphLookup {
    fn entries(&self, target: ControlTarget) -> (Option<MorphEntry>, Option<MorphEntry>);
    fn has_active_targets(&self) -> bool;
    fn affects(&self, domain: ControlTarget) -> bool;
    fn visit_targets(&self, visit: &mut dyn FnMut(ControlTarget));
    fn affects_native_voice(&self, lane: u8) -> bool {
        let mut found = false;
        self.visit_targets(&mut |target| found |= matches!(target,
            ControlTarget::Voice { lane: owner, parameter } if owner == lane && parameter > 8));
        found
    }
}

pub type MorphInput<'a> = Option<(&'a dyn MorphLookup, f32)>;

fn domain_key(target: ControlTarget) -> (u8, u16) {
    match target {
        ControlTarget::None => (0, 0),
        ControlTarget::Visual { .. } => (1, 0),
        ControlTarget::Patch { node, .. } => (2, node),
        ControlTarget::Voice { lane, .. } => (3, u16::from(lane)),
        ControlTarget::Mixer { lane, .. } => (4, u16::from(lane)),
        ControlTarget::LaneInsert { lane, .. } => (5, u16::from(lane)),
        ControlTarget::Master { .. } => (6, 0),
        ControlTarget::Optical { .. } => (7, 0),
        ControlTarget::Performance { .. } => (8, 0),
    }
}
fn target_key(target: ControlTarget) -> (u8, u16, u16) {
    let (group, owner) = domain_key(target);
    (group, owner, target.parameter())
}

impl MorphLookup for MorphBank {
    fn entries(&self, target: ControlTarget) -> (Option<MorphEntry>, Option<MorphEntry>) {
        MorphBank::entries(self, target)
    }
    fn has_active_targets(&self) -> bool { MorphBank::has_active_targets(self) }
    fn affects(&self, domain: ControlTarget) -> bool {
        let mut found = false;
        self.visit_targets(&mut |target| found |= domain_key(target) == domain_key(domain));
        found
    }
    fn visit_targets(&self, visit: &mut dyn FnMut(ControlTarget)) {
        for (side, index) in [self.active_a, self.active_b].iter().enumerate() {
            if let Some(snapshot) = self.snapshots.get(usize::from(*index)) {
                for (position, entry) in snapshot.entries.iter().enumerate() {
                    if entry.inert() || snapshot.entries[..position].iter().any(|prior| prior.target == entry.target && !prior.inert()) { continue; }
                    if side == 1 && self.snapshots.get(usize::from(self.active_a)).and_then(|a| a.entry(entry.target)).is_some() { continue; }
                    visit(entry.target);
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct TargetPair {
    target: ControlTarget,
    a: Option<MorphEntry>,
    b: Option<MorphEntry>,
}

/// Host-owned, fixed-capacity plan. At most 64 distinct targets can be present
/// across two 32-entry snapshots. The sorted table supports logarithmic lookup;
/// per-domain/lane masks skip unrelated rendering work in constant time.
#[derive(Clone, Debug)]
pub struct CompiledMorph {
    targets: [TargetPair; MAX_SNAPSHOT_TARGETS * 2],
    len: usize,
    domains: u16,
    voice_lanes: u8,
    native_voice_lanes: u8,
    mixer_lanes: u8,
    insert_lanes: u8,
}
impl Default for CompiledMorph {
    fn default() -> Self {
        Self { targets: [TargetPair::default(); MAX_SNAPSHOT_TARGETS * 2], len: 0,
            domains: 0, voice_lanes: 0, native_voice_lanes: 0, mixer_lanes: 0, insert_lanes: 0 }
    }
}
impl CompiledMorph {
    pub fn new(bank: &MorphBank) -> Self {
        let mut plan = Self::default();
        plan.rebuild(bank);
        plan
    }
    /// In-place rebuild; no allocation and no ownership transfer on the callback.
    pub fn rebuild(&mut self, bank: &MorphBank) {
        self.len = 0;
        self.domains = 0;
        self.voice_lanes = 0;
        self.native_voice_lanes = 0;
        self.mixer_lanes = 0;
        self.insert_lanes = 0;
        bank.visit_targets(&mut |target| {
            if self.targets[..self.len].iter().any(|entry| entry.target == target) { return; }
            let (a, b) = bank.entries(target);
            self.targets[self.len] = TargetPair { target, a, b };
            self.len += 1;
            self.domains |= 1 << domain_key(target).0;
            match target {
                ControlTarget::Voice { lane, parameter } if lane < 8 => {
                    self.voice_lanes |= 1 << lane;
                    if parameter > 8 { self.native_voice_lanes |= 1 << lane; }
                },
                ControlTarget::Mixer { lane, .. } if lane < 8 => self.mixer_lanes |= 1 << lane,
                ControlTarget::LaneInsert { lane, .. } if lane < 8 => self.insert_lanes |= 1 << lane,
                _ => {},
            }
        });
        self.targets[..self.len].sort_unstable_by_key(|entry| target_key(entry.target));
    }
}
impl MorphLookup for CompiledMorph {
    fn entries(&self, target: ControlTarget) -> (Option<MorphEntry>, Option<MorphEntry>) {
        self.targets[..self.len].binary_search_by_key(&target_key(target), |entry| target_key(entry.target))
            .map(|index| { let pair = self.targets[index]; (pair.a, pair.b) })
            .unwrap_or((None, None))
    }
    fn has_active_targets(&self) -> bool { self.len != 0 }
    fn affects(&self, domain: ControlTarget) -> bool {
        match domain {
            ControlTarget::None => false,
            ControlTarget::Voice { lane, .. } => lane < 8 && self.voice_lanes & (1 << lane) != 0,
            ControlTarget::Mixer { lane, .. } => lane < 8 && self.mixer_lanes & (1 << lane) != 0,
            ControlTarget::LaneInsert { lane, .. } => lane < 8 && self.insert_lanes & (1 << lane) != 0,
            // Patch IDs are sparse: find the first target owned by this node.
            ControlTarget::Patch { .. } => self.targets[..self.len]
                .binary_search_by(|entry| domain_key(entry.target).cmp(&domain_key(domain))).is_ok(),
            _ => self.domains & (1 << domain_key(domain).0) != 0,
        }
    }
    fn affects_native_voice(&self, lane: u8) -> bool {
        lane < 8 && self.native_voice_lanes & (1 << lane) != 0
    }
    fn visit_targets(&self, visit: &mut dyn FnMut(ControlTarget)) {
        for entry in &self.targets[..self.len] { visit(entry.target); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::morph::resolve;

    #[test]
    fn empty_bank_produces_empty_plan() {
        let bank = MorphBank::default();
        let plan = CompiledMorph::new(&bank);
        let target = ControlTarget::Patch { node: 1, parameter: 0 };
        assert_eq!(plan.entries(target), (None, None));
        assert_eq!(plan.entries(ControlTarget::None), (None, None));
        let mut visited = 0usize;
        plan.visit_targets(&mut |_| visited += 1);
        assert_eq!(visited, 0);
        assert!(!plan.affects_native_voice(0));
    }

    #[test]
    fn out_of_range_snapshot_indices_yield_empty_plan() {
        let mut bank = MorphBank { active_a: 7, active_b: 9, ..Default::default() };
        bank.snapshots[0].entries[0] = MorphEntry {
            target: ControlTarget::Patch { node: 1, parameter: 1 }, value: 0.5, depth: 1.0,
        };
        let plan = CompiledMorph::new(&bank);
        assert_eq!(plan.entries(ControlTarget::Patch { node: 1, parameter: 1 }), (None, None));
        let mut visited = 0usize;
        plan.visit_targets(&mut |_| visited += 1);
        assert_eq!(visited, 0);
    }

    #[test]
    fn inert_entries_are_skipped() {
        let mut bank = MorphBank { active_a: 0, active_b: 1, ..Default::default() };
        bank.snapshots[0].entries[0] = MorphEntry { target: ControlTarget::None, value: 0.5, depth: 1.0 };
        bank.snapshots[0].entries[1] = MorphEntry { target: ControlTarget::Patch { node: 1, parameter: 1 }, value: 0.5, depth: 0.0 };
        bank.snapshots[1].entries[0] = MorphEntry { target: ControlTarget::Patch { node: 2, parameter: 1 }, value: 0.5, depth: -1.0 };
        let plan = CompiledMorph::new(&bank);
        let mut visited = 0usize;
        plan.visit_targets(&mut |_| visited += 1);
        assert_eq!(visited, 0);
        assert_eq!(plan.entries(ControlTarget::Patch { node: 1, parameter: 1 }), (None, None));
    }

    #[test]
    fn voice_lane_masks_track_parameter_and_lane_bounds() {
        let mut bank = MorphBank { active_a: 0, active_b: 1, ..Default::default() };
        bank.snapshots[0].entries[0] = MorphEntry {
            target: ControlTarget::Voice { lane: 3, parameter: 5 }, value: 0.5, depth: 1.0,
        };
        bank.snapshots[0].entries[1] = MorphEntry {
            target: ControlTarget::Voice { lane: 4, parameter: 9 }, value: 0.5, depth: 1.0,
        };
        bank.snapshots[0].entries[2] = MorphEntry {
            target: ControlTarget::Voice { lane: 8, parameter: 9 }, value: 0.5, depth: 1.0,
        };
        let plan = CompiledMorph::new(&bank);
        // lane 8 is out of the native mask range entirely (lane >= 8 never native).
        assert!(!plan.affects_native_voice(8));
        assert_eq!(plan.entries(ControlTarget::Voice { lane: 3, parameter: 5 }), (Some(MorphEntry {
            target: ControlTarget::Voice { lane: 3, parameter: 5 }, value: 0.5, depth: 1.0,
        }), None));
        assert_eq!(plan.entries(ControlTarget::Voice { lane: 3, parameter: 6 }), (None, None));
        assert!(!plan.affects_native_voice(7));
    }

    #[test]
    fn rebuild_clears_stale_masks_from_previous_bank() {
        let mut bank = MorphBank { active_a: 0, active_b: 1, ..Default::default() };
        bank.snapshots[0].entries[0] = MorphEntry {
            target: ControlTarget::Mixer { lane: 2, parameter: 0x800 }, value: 0.5, depth: 1.0,
        };
        let mut plan = CompiledMorph::new(&bank);
        let mut visited = 0usize;
        plan.visit_targets(&mut |_| visited += 1);
        assert_eq!(visited, 1);
        bank.snapshots[0].entries[0] = MorphEntry::default();
        plan.rebuild(&bank);
        let mut visited_after = 0usize;
        plan.visit_targets(&mut |_| visited_after += 1);
        assert_eq!(visited_after, 0);
        assert_eq!(plan.entries(ControlTarget::Mixer { lane: 2, parameter: 0x800 }), (None, None));
    }

    #[test]
    fn compiled_entries_are_deterministic_and_match_bank_entries() {
        let mut bank = MorphBank { active_a: 0, active_b: 1, ..Default::default() };
        bank.snapshots[0].entries[0] = MorphEntry {
            target: ControlTarget::Patch { node: 1, parameter: 0x100 }, value: 0.25, depth: 0.5,
        };
        bank.snapshots[1].entries[0] = MorphEntry {
            target: ControlTarget::Patch { node: 1, parameter: 0x100 }, value: 0.75, depth: 0.5,
        };
        let plan = CompiledMorph::new(&bank);
        let target = ControlTarget::Patch { node: 1, parameter: 0x100 };
        let (a, b) = plan.entries(target);
        let (ra, rb) = bank.entries(target);
        assert_eq!(a, ra);
        assert_eq!(b, rb);
        let plan2 = CompiledMorph::new(&bank);
        assert_eq!(plan.entries(target), plan2.entries(target));
        assert_eq!(a.map(|e| e.value), Some(0.25));
        assert_eq!(b.map(|e| e.value), Some(0.75));
    }

    #[test]
    fn absent_target_returns_none_after_inert_targets_present() {
        let mut bank = MorphBank { active_a: 0, active_b: 1, ..Default::default() };
        bank.snapshots[0].entries[0] = MorphEntry {
            target: ControlTarget::Mixer { lane: 1, parameter: 0x800 }, value: 0.5, depth: 1.0,
        };
        let plan = CompiledMorph::new(&bank);
        assert_eq!(plan.entries(ControlTarget::Mixer { lane: 1, parameter: 0x801 }), (None, None));
        assert_eq!(plan.entries(ControlTarget::Mixer { lane: 2, parameter: 0x800 }), (None, None));
        let mut visited = 0usize;
        plan.visit_targets(&mut |_| visited += 1);
        assert_eq!(visited, 1);
    }
    #[test]
    fn compiled_lookup_matches_reference_for_full_disjoint_and_overlapping_pairs() {
        let mut bank = MorphBank { active_a: 0, active_b: 1, ..Default::default() };
        for side in 0..2 {
            for index in 0..MAX_SNAPSHOT_TARGETS {
                bank.snapshots[side].entries[index] = MorphEntry {
                    target: ControlTarget::Patch { node: 1 + side as u16, parameter: 0x100 + index as u16 },
                    value: index as f32 / 32.0, depth: (1 + index % 3) as f32 / 3.0,
                };
            }
        }
        for overlap in [false, true] {
            if overlap { bank.snapshots[1] = bank.snapshots[0]; }
            let plan = CompiledMorph::new(&bank);
            for node in 1..=3 {
                for parameter in 0x100..0x130 {
                    let target = ControlTarget::Patch { node, parameter };
                    assert_eq!(plan.entries(target), bank.entries(target));
                    for m in [0.0, 0.2, 0.5, 0.93, 1.0] {
                        let (a, b) = plan.entries(target);
                        let (ra, rb) = bank.entries(target);
                        assert_eq!(resolve(0.3, a, b, m), resolve(0.3, ra, rb, m));
                    }
                }
            }
        }
    }

    #[test]
    fn rebuild_replaces_masks_and_pair_without_stale_targets() {
        let mut bank = MorphBank { active_a: 0, active_b: 1, ..Default::default() };
        bank.snapshots[1].entries[0] = MorphEntry {
            target: ControlTarget::Mixer { lane: 2, parameter: 0x800 }, value: 0.2, depth: 1.0,
        };
        let mut plan = CompiledMorph::new(&bank);
        assert!(plan.affects(ControlTarget::Mixer { lane: 2, parameter: 0 }));
        assert!(!plan.affects(ControlTarget::Voice { lane: 2, parameter: 0 }));
        assert!(!plan.affects(ControlTarget::Mixer { lane: 1, parameter: 0 }));
        bank.active_b = 7;
        plan.rebuild(&bank);
        assert!(!plan.has_active_targets());
        assert!(!plan.affects(ControlTarget::Mixer { lane: 2, parameter: 0 }));
        assert_eq!(plan.entries(bank.snapshots[1].entries[0].target), (None, None));
    }
}
