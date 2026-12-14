// SPDX-License-Identifier: BSD-3-Clause
//! Shared automation reads authored rows directly. No expansion cache, heap or
//! recursive calls. Both the editor and the song player use the same mapping.
use crate::{
    control::{
        ControlCell, ControlLane, ControlOp, ControlSource, ControlTarget, MAX_CONTROL_LANES,
    },
    Pattern, ROWS_PER_PATTERN,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
pub struct Slice {
    pub pattern: u8,
    pub lane: u8,
    pub start: u8,
    pub length: u8,
}

impl Slice {
    pub fn valid(self) -> bool {
        usize::from(self.lane) < MAX_CONTROL_LANES
            && self.length > 0
            && usize::from(self.start) + usize::from(self.length) <= ROWS_PER_PATTERN
    }

    fn source(self, patterns: &[Pattern], target: ControlTarget) -> Option<&ControlLane> {
        let lane = patterns
            .get(usize::from(self.pattern))?
            .controls
            .lanes
            .get(usize::from(self.lane))?;
        (lane.target == target && lane.source == ControlSource::Rows && lane.phrase.is_none())
            .then_some(lane)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
pub struct Phrase {
    pub first: Slice,
    pub second: Option<Slice>,
    pub reverse: bool,
    /// Positive values advance the source, before stretching.
    pub rotate: u8,
    pub stretch: u8,
    pub repeat: bool,
    /// None follows swung pattern rows. Some uses straight transport ticks.
    #[cfg_attr(feature = "serde", serde(default, skip_serializing_if = "Option::is_none"))]
    pub ticks_per_beat: Option<u8>,
    pub scale: f32,
    pub offset: f32,
}

impl Phrase {
    pub fn new(first: Slice) -> Self {
        Self {
            first,
            second: None,
            reverse: false,
            rotate: 0,
            stretch: 1,
            repeat: true,
            ticks_per_beat: None,
            scale: 1.,
            offset: 0.,
        }
    }

    pub fn length(self) -> usize {
        usize::from(self.first.length) + self.second.map_or(0, |s| usize::from(s.length))
    }

    pub fn valid(self) -> bool {
        self.first.valid()
            && self.ticks_per_beat.is_none_or(|rate| (1..=16).contains(&rate))
            && self.second.is_none_or(Slice::valid)
            && (1..=8).contains(&self.stretch)
            && usize::from(self.rotate) < self.length()
            && (0.0..=16.0).contains(&self.scale)
            && self.offset.abs() <= 1e6
    }

    pub fn available(self, patterns: &[Pattern], target: ControlTarget) -> bool {
        self.valid()
            && self.first.source(patterns, target).is_some()
            && self
                .second
                .is_none_or(|s| s.source(patterns, target).is_some())
    }

    /// Sample the transport directly. A pattern change between ticks must
    /// neither replay an earlier trigger nor shift any future tick.
    pub(crate) fn transport_cell(
        &self, patterns: &[Pattern], target: ControlTarget, rate: u8,
        previous: Option<f64>, beat: f64,
    ) -> Option<ControlCell> {
        let position = beat * f64::from(rate);
        let tick = position as u64;
        if previous.map_or(position != tick as f64, |prev| {
            (prev * f64::from(rate)) as u64 == tick
        }) {
            return None;
        }
        // Bound before converting to usize, including on 32-bit hosts.
        let span = (self.length() as u64 * u64::from(self.stretch)).max(1);
        let index = if self.repeat { tick % span } else { tick.min(span) };
        Some(self.cell(patterns, target, index as usize))
    }

    fn cell(self, patterns: &[Pattern], target: ControlTarget, row: usize) -> ControlCell {
        let empty = ControlCell::default();
        // Release a stale overlay when a source has been removed or rebound.
        if !self.available(patterns, target) {
            return ControlCell {
                op: ControlOp::Return,
                ..empty
            };
        }
        let stretch = usize::from(self.stretch);
        let len = self.length();
        if row % stretch != 0 || (!self.repeat && row / stretch >= len) {
            return empty;
        }
        let mut i = (row / stretch + usize::from(self.rotate)) % len;
        if self.reverse {
            i = len - 1 - i;
        }
        let mut slice = self.first;
        if let Some(second) = self.second.filter(|_| i >= usize::from(slice.length)) {
            i -= usize::from(slice.length);
            slice = second;
        }
        let lane = &patterns[usize::from(slice.pattern)].controls.lanes[usize::from(slice.lane)];
        let mut c = lane.cells[usize::from(slice.start) + i];
        if c.op.uses_beats() {
            c.beats = (c.beats * f32::from(self.stretch)).min(256.);
        }
        match c.op {
            ControlOp::Set | ControlOp::Ramp => c.value = c.value * self.scale + self.offset,
            ControlOp::Lfo => {
                c.centre = c.centre * self.scale + self.offset;
                c.depth *= self.scale;
            }
            _ => {}
        }
        c
    }
}

impl ControlLane {
    pub fn event_at(&self, patterns: &[Pattern], row: usize) -> ControlCell {
        if row >= ROWS_PER_PATTERN {
            return ControlCell::default();
        }
        match self.phrase {
            Some(phrase) => phrase.cell(patterns, self.target, row),
            None => self.cells[row],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EngineConfig, LaunchTarget, SongPlayer};
    const TARGET: ControlTarget = ControlTarget::Visual { parameter: 1 };

    fn slice(start: u8, length: u8) -> Slice {
        Slice {
            pattern: 0,
            lane: 2,
            start,
            length,
        }
    }

    fn bank() -> [Pattern; 2] {
        let mut bank = [Pattern::default(), Pattern::default()];
        let src = &mut bank[0].controls.lanes[2];
        src.target = TARGET;
        for (i, c) in src.cells.iter_mut().enumerate() {
            c.op = ControlOp::Set;
            c.value = i as f32;
        }
        let dst = &mut bank[1].controls.lanes[0];
        dst.target = TARGET;
        dst.enabled = true;
        dst.phrase = Some(Phrase::new(slice(0, 4)));
        bank
    }

    #[test]
    fn chain_rotates_reverses_and_stretches_events_without_retriggering() {
        let mut patterns = bank();
        let lane = &mut patterns[1].controls.lanes[0];
        lane.phrase = Some(Phrase {
            second: Some(slice(9, 2)),
            reverse: true,
            rotate: 1,
            stretch: 2,
            scale: 2.,
            offset: 1.,
            ..Phrase::new(slice(2, 2))
        });
        let lane = *lane;
        assert_eq!(
            [0, 2, 4, 6, 8].map(|r| lane.event_at(&patterns, r).value),
            [19., 7., 5., 21., 19.]
        );
        assert_eq!(lane.event_at(&patterns, 1).op, ControlOp::Empty);
        let mut once = lane;
        once.phrase.as_mut().unwrap().repeat = false;
        assert_eq!(once.event_at(&patterns, 8).op, ControlOp::Empty);
        let src = &mut patterns[0].controls.lanes[2].cells;
        src[9] = ControlCell {
            op: ControlOp::Lfo,
            beats: 2.,
            centre: 3.,
            depth: 1.,
            ..Default::default()
        };
        src[3].op = ControlOp::Ramp;
        src[2].op = ControlOp::Trigger;
        let lfo = lane.event_at(&patterns, 0);
        assert_eq!((lfo.beats, lfo.centre, lfo.depth), (4., 7., 2.));
        assert_eq!(lane.event_at(&patterns, 2).beats, 2.);
        assert_eq!(lane.event_at(&patterns, 4).op, ControlOp::Trigger);
        assert_eq!(lane.event_at(&patterns, 5).op, ControlOp::Empty);
    }

    fn clocked(rate: u8) -> ([Pattern; 2], SongPlayer) {
        let mut patterns = bank();
        patterns[1].length = 3;
        patterns[1].swing = 0.7;
        patterns[1].controls.lanes[0].phrase.as_mut().unwrap().ticks_per_beat = Some(rate);
        let mut player = SongPlayer::new(EngineConfig {
            sample_rate: 48000.,
            bpm: 120.,
            ..Default::default()
        });
        player.launch(LaunchTarget::Pattern(1), 2);
        player.evaluator.playing = true;
        (patterns, player)
    }

    #[test]
    fn straight_ticks_cross_swung_loops_pause_tempo_and_restart() {
        let (patterns, mut player) = clocked(3);
        for i in 0..48000 {
            if i == 12000 {
                player.evaluator.playing = false;
                for _ in 0..100 {
                    assert_eq!(player.step_sample(&patterns).0.controls.apply(TARGET, -1.), 1.);
                }
                player.evaluator.playing = true;
                player.evaluator.config.bpm = 60.;
            }
            let expected = match i {
                0..8000 => 0.,
                8000..20000 => 1.,
                20000..36000 => 2.,
                _ => 3.,
            };
            assert_eq!(player.step_sample(&patterns).0.controls.apply(TARGET, -1.), expected, "{i}");
        }
        player.reset_transport(2);
        player.evaluator.playing = true;
        assert_eq!(player.step_sample(&patterns).0.controls.apply(TARGET, -1.), 0.);
    }

    #[test]
    fn queued_launch_between_ticks_never_replays_a_trigger() {
        use crate::control::ControlAction;
        let (mut patterns, mut player) = clocked(3);
        patterns[0].length = 1;
        for cell in &mut patterns[0].controls.lanes[2].cells {
            cell.op = ControlOp::Trigger;
        }
        player.evaluator.playing = false;
        player.launch(LaunchTarget::Pattern(0), 2);
        player.evaluator.playing = true;
        player.launch(LaunchTarget::Pattern(1), 2);
        for i in 0..48001 {
            let action = player.step_sample(&patterns).0.controls.values[0].action;
            assert_eq!(action == ControlAction::Trigger, i != 0 && i % 8000 == 0, "{i}");
        }
    }

    #[test]
    fn fast_clock_crosses_slice_boundary_and_once_stays_finished() {
        let (mut patterns, mut player) = clocked(16);
        let phrase = patterns[1].controls.lanes[0].phrase.as_mut().unwrap();
        phrase.first = slice(0, 64);
        phrase.second = Some(slice(20, 2));
        phrase.repeat = false;
        for i in 0..105000 {
            let value = player.step_sample(&patterns).0.controls.apply(TARGET, -1.);
            let tick = i / 1500;
            assert_eq!(value, match tick { 0..64 => tick as f32, 64 => 20., _ => 21. });
        }
    }

    #[test]
    fn song_reads_edits_from_an_unplayed_pattern_at_next_event() {
        let mut patterns = bank();
        let mut player = SongPlayer::new(EngineConfig {
            sample_rate: 48000.,
            bpm: 120.,
            ..Default::default()
        });
        player.launch(LaunchTarget::Pattern(1), 2);
        player.evaluator.playing = true;
        let mut next = |bank: &[Pattern]| player.step_sample(bank).0.controls.apply(TARGET, -1.);
        assert_eq!(next(&patterns), 0.);
        patterns[0].controls.lanes[2].cells[1].value = 19.;
        for _ in 1..5999 {
            assert_eq!(next(&patterns), 0.);
        }
        for _ in 0..5 {
            next(&patterns);
        }
        assert_eq!(next(&patterns), 19.);
    }

    #[test]
    fn invalid_or_nested_references_return_to_base_without_recursion() {
        let mut patterns = bank();
        let mut lane = patterns[1].controls.lanes[0];
        patterns[0].controls.lanes[2].phrase = lane.phrase;
        assert_eq!(lane.event_at(&patterns, 0).op, ControlOp::Return);
        for bad in [
            slice(63, 2),
            slice(0, 0),
            Slice {
                pattern: 100,
                ..slice(0, 1)
            },
            Slice {
                lane: 8,
                ..slice(0, 1)
            },
        ] {
            lane.phrase = Some(Phrase::new(bad));
            assert_eq!(lane.event_at(&patterns, 0).op, ControlOp::Return);
        }
        assert!(!Phrase {
            stretch: 0,
            ..Phrase::new(slice(0, 1))
        }
        .valid());
    }
}
