// SPDX-License-Identifier: BSD-3-Clause
//! Entry-local process instructions. Slot identity prevents a recycled patch
//! ID from controlling another kind of instrument.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Instrument {
    Kinetic,
    Helix,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
pub enum Mode {
    #[default]
    Start,
    Resume,
    Freeze,
    Stop,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
pub enum Sweep {
    #[default]
    Off,
    Drive,
    Damping,
    Coupling,
    Reach,
    Rotation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
pub struct Clip {
    pub node: u16,
    pub mode: Mode,
    #[cfg_attr(feature = "serde", serde(default))]
    pub seed: u8,
    #[cfg_attr(feature = "serde", serde(default))]
    pub sweep: Sweep,
    #[cfg_attr(feature = "serde", serde(default))]
    pub from: u8,
    #[cfg_attr(feature = "serde", serde(default))]
    pub to: u8,
}
impl Clip {
    pub fn value(self, phase: f32) -> f32 {
        let a = self.from as f32;
        (a + (self.to as f32 - a) * phase.clamp(0., 1.)) * 0.01
    }
    fn valid(self, instrument: Instrument) -> bool {
        self.from <= 100
            && self.to <= 100
            && match self.sweep {
                Sweep::Off | Sweep::Coupling => true,
                Sweep::Drive | Sweep::Damping => instrument == Instrument::Kinetic,
                Sweep::Reach | Sweep::Rotation => instrument == Instrument::Helix,
            }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(default, deny_unknown_fields)
)]
pub struct Clips {
    pub kinetic: Option<Clip>,
    pub helix: Option<Clip>,
}
impl Clips {
    pub fn empty(&self) -> bool {
        self.kinetic.is_none() && self.helix.is_none()
    }
    pub fn valid(self) -> bool {
        self.kinetic.is_none_or(|c| c.valid(Instrument::Kinetic))
            && self.helix.is_none_or(|c| c.valid(Instrument::Helix))
    }
    pub fn get(self, kind: Instrument, node: u16) -> Option<Clip> {
        match kind {
            Instrument::Kinetic => self.kinetic,
            Instrument::Helix => self.helix,
        }
        .filter(|c| c.node == node)
    }
    pub fn slot(&mut self, kind: Instrument) -> &mut Option<Clip> {
        match kind {
            Instrument::Kinetic => &mut self.kinetic,
            Instrument::Helix => &mut self.helix,
        }
    }
}

/// Single-sample transition, never a level held across a pass.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Edge {
    #[default]
    None,
    Enter,
    Restart,
    Carry,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Frame {
    pub clips: Clips,
    pub edge: Edge,
}
impl Frame {
    pub fn restart(self, clip: Clip) -> bool {
        match self.edge {
            Edge::None => false,
            Edge::Enter => matches!(clip.mode, Mode::Start | Mode::Stop),
            Edge::Restart => true,
            Edge::Carry => clip.mode == Mode::Stop,
        }
    }
}

/// A zero-based position in the original score, independent of the input device.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Address {
    pub entry: usize,
    pub pass: usize,
    pub row: usize,
}

impl Address {
    /// Move a preview mark in score rows, clamping at both ends. Work is
    /// bounded by the chain length even for a large relative encoder delta.
    pub fn jog(
        self,
        patterns: &[crate::Pattern],
        chain: &crate::PatternChain,
        delta: i32,
    ) -> Option<Self> {
        let span = |i: usize| {
            let id = *chain.as_slice().get(i)?;
            let rows = patterns.get(usize::from(id))?.length;
            let passes = usize::from(chain.entry_overrides(i)?.repeats);
            (rows > 0 && rows <= crate::ROWS_PER_PATTERN).then_some((rows, passes))
        };
        let (rows, passes) = span(self.entry)?;
        if self.pass >= passes || self.row >= rows {
            return None;
        }
        let mut n = (self.pass * rows + self.row) as i64 + i64::from(delta);
        let mut entry = self.entry;
        while entry > 0 && n < 0 {
            entry -= 1;
            let (r, p) = span(entry)?;
            n += (r * p) as i64;
        }
        let mut offset = n.max(0) as usize;
        loop {
            let (r, p) = span(entry)?;
            if offset < r * p || entry + 1 == chain.as_slice().len() {
                offset = offset.min(r * p - 1);
                return Some(Self {
                    entry,
                    pass: offset / r,
                    row: offset % r,
                });
            }
            offset -= r * p;
            entry += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ChainOverrides, Pattern, PatternChain};
    #[test]
    fn process_jog_crosses_repeats_and_clamps_without_wrapping() {
        let p = [
            Pattern {
                length: 3,
                ..Default::default()
            },
            Pattern {
                length: 5,
                ..Default::default()
            },
        ];
        let mut chain = PatternChain::default();
        chain.push_with_overrides(
            0,
            ChainOverrides {
                repeats: 2,
                ..Default::default()
            },
        );
        chain.push(1);
        let a = Address::default();
        let b = Address {
            entry: 1,
            pass: 0,
            row: 0,
        };
        assert_eq!(a.jog(&p, &chain, 6), Some(b));
        assert_eq!(
            b.jog(&p, &chain, -1),
            Some(Address {
                entry: 0,
                pass: 1,
                row: 2
            })
        );
        assert_eq!(b.jog(&p, &chain, i32::MIN), Some(a));
        assert_eq!(a.jog(&p, &chain, i32::MAX), Some(Address { row: 4, ..b }));
    }
}
