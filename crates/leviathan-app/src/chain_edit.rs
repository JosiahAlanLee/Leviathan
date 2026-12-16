// SPDX-License-Identifier: BSD-3-Clause
//! UI-side, bounded edits of a chain's pattern references and entry overrides.

use leviathan_core::{ChainOverrides, PatternChain, MAX_CHAIN_ENTRIES};

#[derive(Clone, Copy, Debug)]
pub enum Edit {
    Relink { at: usize, pattern: u8 },
    Insert { at: usize, pattern: u8 },
    Duplicate(usize),
    Remove(usize),
    Move { from: usize, to: usize },
    Clear,
    Overrides(usize, ChainOverrides),
}

/// A reorder changes at least two positions. Only a single reference change
/// should move the tracker to the restored pattern during chain undo or redo.
pub fn relinked_entry(before: &PatternChain, after: &PatternChain) -> Option<usize> {
    let (a, b) = (before.as_slice(), after.as_slice());
    if a.len() != b.len() { return None; }
    let mut changed = a.iter().zip(b).enumerate().filter(|(_, (x, y))| x != y);
    let (entry, _) = changed.next()?;
    changed.next().is_none().then_some(entry)
}

impl Edit {
    pub fn label(self) -> String {
        match self {
            Self::Relink { at, pattern } => format!("Link entry {} to P{pattern:02X}", at + 1),
            Self::Insert { at, pattern } => format!("Insert pattern {pattern:02X} at entry {}", at + 1),
            Self::Duplicate(at) => format!("Duplicate entry {}", at + 1),
            Self::Remove(at) => format!("Remove entry {}", at + 1),
            Self::Move { from, to } => format!("Move entry {} to {}", from + 1, to + 1),
            Self::Clear => "Clear chain".into(),
            Self::Overrides(at, _) => format!("Entry {} settings", at + 1),
        }
    }

    pub fn apply(self, before: PatternChain) -> Option<PatternChain> {
        let mut entries: Vec<_> = before.as_slice().iter().enumerate()
            .map(|(i, &pattern)| (pattern, before.entry_overrides(i).unwrap_or_default())).collect();
        match self {
            Self::Relink { at, pattern } if at < entries.len() => entries[at].0 = pattern,
            Self::Insert { at, pattern } if at <= entries.len() && entries.len() < MAX_CHAIN_ENTRIES => {
                entries.insert(at, (pattern, ChainOverrides::default()));
            }
            Self::Duplicate(at) if at < entries.len() && entries.len() < MAX_CHAIN_ENTRIES => {
                entries.insert(at + 1, entries[at]);
            }
            Self::Remove(at) if at < entries.len() => { entries.remove(at); }
            Self::Move { from, to } if from < entries.len() && to < entries.len() && from != to => {
                let entry = entries.remove(from);
                entries.insert(to, entry);
            }
            Self::Clear => entries.clear(),
            Self::Overrides(at, overrides) if at < entries.len() && overrides.is_valid() => {
                entries[at].1 = overrides;
            }
            _ => return None,
        }
        let mut after = PatternChain::default();
        for (pattern, overrides) in entries {
            if !after.push_with_overrides(pattern, overrides) { return None; }
        }
        (after != before).then_some(after)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves_duplicates_and_removals_keep_entry_overrides() {
        let mut chain = PatternChain::default();
        for pattern in 0..4 {
            chain.push_with_overrides(pattern, ChainOverrides { mute_mask: 1 << pattern, transpose: pattern as i8 * 7, repeats: pattern + 1, fill_last: true, ..Default::default() });
        }
        let original = chain;
        chain = Edit::Move { from: 0, to: 3 }.apply(chain).unwrap();
        assert_eq!(chain.as_slice(), &[1, 2, 3, 0]);
        assert_eq!(chain.entry_overrides(3), original.entry_overrides(0));
        chain = Edit::Duplicate(1).apply(chain).unwrap();
        assert_eq!(chain.as_slice(), &[1, 2, 2, 3, 0]);
        assert_eq!(chain.entry_overrides(1), chain.entry_overrides(2));
        chain = Edit::Remove(3).apply(chain).unwrap();
        chain = Edit::Insert { at: 2, pattern: 9 }.apply(chain).unwrap();
        assert_eq!(chain.as_slice(), &[1, 2, 9, 2, 0]);
        assert_eq!(chain.entry_overrides(2), Some(ChainOverrides::default()));
        assert_eq!(chain.entry_overrides(3), original.entry_overrides(2));
    }

    #[test]
    fn invalid_or_full_edits_are_no_ops() {
        let empty = PatternChain::default();
        assert!(Edit::Remove(0).apply(empty).is_none());
        assert!(Edit::Insert { at: 1, pattern: 0 }.apply(empty).is_none());
        let mut full = PatternChain::default();
        for _ in 0..MAX_CHAIN_ENTRIES { full.push(0); }
        assert!(Edit::Duplicate(0).apply(full).is_none());
        assert!(Edit::Insert { at: 0, pattern: 1 }.apply(full).is_none());
        assert!(Edit::Move { from: 0, to: MAX_CHAIN_ENTRIES }.apply(full).is_none());
        assert!(Edit::Overrides(0, ChainOverrides { mute_mask: 255, transpose: 49, ..Default::default() }).apply(full).is_none());
    }
}
