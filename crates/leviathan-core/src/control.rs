//! Bounded, allocation-free score control, separate from the SoundLink ABI.
use crate::{modulation::ModulationShape, NUM_LANES, ROWS_PER_PATTERN};

pub const MAX_CONTROL_LANES: usize = 8;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum RunMode {
    #[default]
    Free,
    Composition,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum ControlTarget {
    #[default]
    None,
    Visual { parameter: u16 },
    Patch { node: u16, parameter: u16 },
    Voice { lane: u8, parameter: u16 },
    Mixer { lane: u8, parameter: u16 },
    LaneInsert { lane: u8, parameter: u16 },
    Master { parameter: u16 },
    Optical { parameter: u16 },
    Performance { parameter: u16 },
}

impl ControlTarget {
    pub const fn parameter(self) -> u16 {
        match self {
            Self::None => 0,
            Self::Visual { parameter } | Self::Patch { parameter, .. }
            | Self::Voice { parameter, .. } | Self::Mixer { parameter, .. }
            | Self::LaneInsert { parameter, .. } | Self::Master { parameter }
            | Self::Optical { parameter } | Self::Performance { parameter } => parameter,
        }
    }
    pub const fn is_valid(self) -> bool {
        match self {
            Self::None => true,
            Self::Visual { parameter } => parameter < 256,
            Self::Master { .. } | Self::Optical { .. } | Self::Performance { .. } => true,
            Self::Patch { node, .. } => node > 0,
            Self::Voice { lane, .. } | Self::Mixer { lane, .. }
            | Self::LaneInsert { lane, .. } => (lane as usize) < NUM_LANES,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum ControlSource {
    #[default]
    Rows,
    Notes(u8),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum ControlOp {
    #[default]
    Empty,
    Set,
    Ramp,
    Lfo,
    Return,
    Trigger,
    Reset,
}

impl ControlOp {
    pub const fn has_value(self) -> bool {
        matches!(self, Self::Set | Self::Ramp | Self::Lfo)
    }

    pub const fn uses_beats(self) -> bool {
        matches!(self, Self::Ramp | Self::Lfo)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default, deny_unknown_fields))]
pub struct ControlCell {
    pub op: ControlOp,
    pub value: f32,
    /// Ramp duration or LFO period in quarter-note beats.
    pub beats: f32,
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "is_default"))]
    pub shape: ModulationShape,
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "is_default"))]
    pub centre: f32,
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "is_default"))]
    pub depth: f32,
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "is_default"))]
    pub phase: f32,
}

#[cfg(feature = "serde")]
fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

impl Default for ControlCell {
    fn default() -> Self {
        Self {
            op: ControlOp::Empty, value: 0.0, beats: 1.0, shape: ModulationShape::Triangle,
            centre: 0.0, depth: 0.0, phase: 0.0,
        }
    }
}
impl ControlCell {
    pub fn is_valid(self) -> bool {
        self.value.is_finite() && self.value.abs() <= 1.0e8
            && self.beats.is_finite() && (0.0..=256.0).contains(&self.beats)
            && (!self.op.uses_beats() || self.beats > 0.0)
            && self.centre.is_finite() && self.centre.abs() <= 1.0e8
            && (0.0..=1.0e8).contains(&self.depth)
            && (-1.0..=1.0).contains(&self.phase)
    }

    pub fn value_range(self) -> Option<[f32; 2]> {
        match self.op {
            ControlOp::Set | ControlOp::Ramp => Some([self.value; 2]),
            ControlOp::Lfo => Some([self.centre - self.depth, self.centre + self.depth]),
            _ => None,
        }
    }

    pub fn clamp_values(&mut self, min: f32, max: f32) {
        match self.op {
            ControlOp::Set | ControlOp::Ramp => self.value = self.value.clamp(min, max),
            ControlOp::Lfo => {
                self.centre = self.centre.clamp(min, max);
                self.depth = self.depth.clamp(0.0, (self.centre - min).min(max - self.centre));
            }
            _ => {}
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default, deny_unknown_fields))]
pub struct ControlLane {
    pub enabled: bool,
    pub target: ControlTarget,
    pub source: ControlSource,
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub phrase: Option<crate::phrase::Phrase>,
    #[cfg_attr(feature = "serde", serde(with = "crate::pattern_serde::controls"))]
    pub cells: [ControlCell; ROWS_PER_PATTERN],
}
impl Default for ControlLane {
    fn default() -> Self {
        Self { enabled: false, target: ControlTarget::None, source: ControlSource::Rows, phrase: None,
            cells: [ControlCell::default(); ROWS_PER_PATTERN] }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct ControlProgram {
    pub lanes: [ControlLane; MAX_CONTROL_LANES],
}

impl ControlProgram {
    pub fn is_empty(&self) -> bool { self.lanes.iter().all(|lane| !lane.enabled && lane.target == ControlTarget::None
        && lane.source == ControlSource::Rows && lane.phrase.is_none() && lane.cells.iter().all(|cell| *cell == ControlCell::default())) }
    pub fn is_valid(&self) -> bool {
        self.lanes.iter().enumerate().all(|(i, lane)| {
            lane.target.is_valid()
                && (!lane.enabled || lane.target != ControlTarget::None)
                && match lane.source { ControlSource::Rows => true, ControlSource::Notes(n) => usize::from(n) < NUM_LANES }
                && lane.phrase.is_none_or(|p| p.valid() && lane.source == ControlSource::Rows && lane.target != ControlTarget::None)
                && lane.cells.iter().all(|cell| cell.is_valid())
                && (!lane.enabled || self.lanes[..i].iter().all(|other| !other.enabled || other.target != lane.target))
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ControlAction { #[default] None, Trigger, Reset }

/// An affine overlay: preserves the authored base and supports a first ramp
/// from that base without copying it into the score or allocating a resolver.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ControlValue {
    pub target: ControlTarget,
    pub base_mix: f32,
    pub offset: f32,
    pub action: ControlAction,
}
impl Default for ControlValue {
    fn default() -> Self { Self { target: ControlTarget::None, base_mix: 1.0, offset: 0.0, action: ControlAction::None } }
}
impl ControlValue {
    #[inline]
    pub fn apply(self, base: f32) -> f32 { base * self.base_mix + self.offset }
    pub fn is_identity(self) -> bool {
        self.target == ControlTarget::None || (self.base_mix == 1.0 && self.offset == 0.0 && self.action == ControlAction::None)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ControlFrame { pub values: [ControlValue; MAX_CONTROL_LANES] }
impl ControlFrame {
    #[inline]
    pub fn is_empty(&self) -> bool { self.values.iter().all(|value| value.is_identity()) }
    pub fn apply(&self, target: ControlTarget, base: f32) -> f32 {
        self.values.iter().find(|value| value.target == target).map_or(base, |value| value.apply(base))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct EventKey { pub start: u64, pub pattern: usize, pub cycle: u32, pub row: usize }

#[derive(Clone, Copy, Debug, Default)]
enum Motion {
    #[default]
    Hold,
    Ramp { start: f64, duration: f64, from_mix: f32, from_offset: f32, to: f32 },
    Lfo { start: f64, period: f64, shape: ModulationShape, centre: f32, depth: f32, phase: f32 },
}

#[derive(Clone, Copy, Debug, Default)]
struct LaneState {
    value: ControlValue,
    source: ControlSource,
    last: Option<EventKey>,
    last_pulse: Option<(EventKey, u8)>,
    motion: Motion,
}
fn action(op: ControlOp) -> ControlAction {
    match op {
        ControlOp::Trigger => ControlAction::Trigger,
        ControlOp::Reset => ControlAction::Reset,
        _ => ControlAction::None,
    }
}
impl LaneState {
    fn advance(&mut self, beat: f64) {
        match self.motion {
            Motion::Hold => {}
            Motion::Ramp { start, duration, from_mix, from_offset, to } => {
                let t = ((beat - start) / duration).clamp(0.0, 1.0) as f32;
                self.value.base_mix = from_mix * (1.0 - t);
                self.value.offset = from_offset + (to - from_offset) * t;
                if t >= 1.0 {
                    self.motion = Motion::Hold;
                }
            }
            Motion::Lfo { start, period, shape, centre, depth, phase } => {
                let turns = (beat - start) / period + f64::from(phase);
                self.value.base_mix = 0.0;
                self.value.offset = centre + depth * (2.0 * shape.value(turns) - 1.0);
            }
        }
    }

    fn event(&mut self, cell: ControlCell, beat: f64, note: bool) {
        match cell.op {
            ControlOp::Set => {
                self.value.base_mix = 0.0;
                self.value.offset = cell.value;
                self.motion = Motion::Hold;
            }
            ControlOp::Ramp => self.motion = Motion::Ramp {
                start: beat, duration: f64::from(cell.beats.max(0.000_001)),
                from_mix: self.value.base_mix, from_offset: self.value.offset, to: cell.value,
            },
            ControlOp::Lfo => {
                self.motion = Motion::Lfo {
                    start: beat, period: f64::from(cell.beats.max(0.000_001)),
                    shape: cell.shape, centre: cell.centre, depth: cell.depth, phase: cell.phase,
                };
                self.advance(beat);
            }
            ControlOp::Return | ControlOp::Empty
                if cell.op == ControlOp::Return || (note && !matches!(self.motion, Motion::Lfo { .. })) =>
            {
                self.value.base_mix = 1.0;
                self.value.offset = 0.0;
                self.motion = Motion::Hold;
            }
            _ => {}
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ControlState {
    lanes: [LaneState; MAX_CONTROL_LANES],
    previous_beat: Option<f64>,
}
impl ControlState {
    pub fn held(&mut self, program: &ControlProgram) -> ControlFrame {
        self.reconcile(program);
        for lane in &mut self.lanes { lane.value.action = ControlAction::None; }
        ControlFrame { values: self.lanes.map(|lane| lane.value) }
    }

    fn reconcile(&mut self, program: &ControlProgram) {
        // Reconcile by stable target, so reordering control columns does not move
        // a held value to an unrelated module. All storage is fixed capacity.
        let changed = self.lanes.iter().zip(&program.lanes).any(|(state, lane)| {
            state.value.target != if lane.enabled { lane.target } else { ControlTarget::None }
                || state.source != lane.source
        });
        if changed {
            let previous = self.lanes;
            for (state, lane) in self.lanes.iter_mut().zip(&program.lanes) {
                let target = if lane.enabled { lane.target } else { ControlTarget::None };
                *state = previous.iter().find(|old| target != ControlTarget::None && old.value.target == target
                    && old.source == lane.source).copied().unwrap_or_default();
                state.value.target = target;
                state.source = lane.source;
            }
        }
    }

    pub fn step(&mut self, patterns: &[crate::Pattern], program: &ControlProgram, key: EventKey, beat: f64,
        notes: [Option<usize>; NUM_LANES], pulses: [Option<(usize, u8)>; NUM_LANES]) -> ControlFrame {
        self.reconcile(program);
        let previous = self.previous_beat.replace(beat);
        for (state, lane) in self.lanes.iter_mut().zip(&program.lanes) {
            state.value.action = ControlAction::None;
            if state.value.target == ControlTarget::None { continue; }
            state.advance(beat);
            if let Some(phrase) = lane.phrase.as_ref() {
                if let Some(rate) = phrase.ticks_per_beat {
                    state.last = None;
                    state.last_pulse = None;
                    if let Some(cell) = phrase.transport_cell(patterns, lane.target, rate, previous, beat) {
                        state.event(cell, beat, false);
                        state.value.action = action(cell.op);
                    }
                    continue;
                }
            }
            let (row, pulse) = match lane.source {
                ControlSource::Rows => (Some(key.row), Some(0)),
                ControlSource::Notes(n) => {
                    let n = usize::from(n);
                    (notes.get(n).copied().flatten(), pulses.get(n).copied().flatten().map(|(_, pulse)| pulse))
                }
            };
            let Some(row) = row.filter(|row| *row < ROWS_PER_PATTERN) else { continue; };
            let event = EventKey { row, ..key };
            // A repeated sample needs no lookup, even with two linked slices.
            if state.last == Some(event) && pulse.is_none_or(|p| state.last_pulse == Some((event, p))) {
                continue;
            }
            let cell = lane.event_at(patterns, row);
            if state.last != Some(event) {
                state.last = Some(event);
                state.event(cell, beat, matches!(lane.source, ControlSource::Notes(_)));
            }
            if let Some(pulse) = pulse {
                if state.last_pulse != Some((event, pulse)) {
                    state.last_pulse = Some((event, pulse));
                    state.value.action = action(cell.op);
                }
            }
        }
        ControlFrame { values: self.lanes.map(|lane| lane.value) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn program() -> ControlProgram {
        let mut p = ControlProgram::default();
        p.lanes[0].enabled = true;
        p.lanes[0].target = ControlTarget::Visual { parameter: 1 };
        p
    }
    fn step(s: &mut ControlState, p: &ControlProgram, row: usize, beat: f64) -> ControlValue {
        s.step(&[], p, EventKey { row, ..Default::default() }, beat, [None; NUM_LANES], [None; NUM_LANES]).values[0]
    }
    #[test]
    fn lfo_tracks_fractional_beats_until_replaced() {
        let mut p = program();
        p.lanes[0].cells[1] = ControlCell {
            op: ControlOp::Lfo, beats: 0.75, shape: ModulationShape::SawUp,
            centre: 0.5, depth: 0.25, phase: 0.25, ..Default::default()
        };
        p.lanes[0].cells[3] = ControlCell {
            op: ControlOp::Ramp, value: 0.0, beats: 0.5, ..Default::default()
        };
        p.lanes[0].cells[4].op = ControlOp::Return;
        let mut state = ControlState::default();
        assert_eq!(step(&mut state, &p, 1, 1.0).apply(0.9), 0.375);
        assert_eq!(step(&mut state, &p, 2, 1.375).apply(0.9), 0.625);
        assert_eq!(step(&mut state, &p, 3, 1.75).apply(0.9), 0.375);
        assert_eq!(step(&mut state, &p, 3, 2.0).apply(0.9), 0.1875);
        assert_eq!(step(&mut state, &p, 4, 2.125).apply(0.9), 0.9);
    }

    #[test]
    fn first_ramp_uses_live_base_then_holds_and_returns_without_mutating_it() {
        let mut p = program(); let mut s = ControlState::default();
        p.lanes[0].cells[0] = ControlCell { op: ControlOp::Ramp, value: 0.8, beats: 2.0, ..Default::default() };
        assert_eq!(step(&mut s, &p, 0, 0.0).apply(0.2), 0.2);
        assert!((step(&mut s, &p, 1, 1.0).apply(0.2) - 0.5).abs() < 1e-6);
        assert_eq!(step(&mut s, &p, 2, 2.0).apply(0.2), 0.8);
        assert_eq!(step(&mut s, &p, 3, 3.0).apply(0.2), 0.8);
        p.lanes[0].cells[4].op = ControlOp::Return;
        assert_eq!(step(&mut s, &p, 4, 4.0).apply(0.35), 0.35);
    }
    #[test]
    fn an_action_is_one_sample_and_reordering_keeps_target_state() {
        let mut p = program(); let mut s = ControlState::default();
        p.lanes[0].cells[0].op = ControlOp::Trigger;
        assert_eq!(step(&mut s, &p, 0, 0.0).action, ControlAction::Trigger);
        assert_eq!(step(&mut s, &p, 0, 0.001).action, ControlAction::None);
        p.lanes[0].cells[1] = ControlCell { op: ControlOp::Set, value: 0.7, ..Default::default() };
        step(&mut s, &p, 1, 1.0);
        p.lanes.swap(0, 1);
        let frame = s.step(&[], &p, EventKey { row: 2, ..Default::default() }, 2.0, [None; NUM_LANES], [None; NUM_LANES]);
        assert_eq!(frame.values[1].apply(0.0), 0.7);
        assert_eq!(frame.values[0].target, ControlTarget::None);
    }
    #[test]
    fn duplicate_targets_and_invalid_note_sources_are_rejected() {
        let mut p = program(); assert!(p.is_valid());
        p.lanes[1] = p.lanes[0]; assert!(!p.is_valid());
        p.lanes[1] = ControlLane::default();
        p.lanes[0].source = ControlSource::Notes(NUM_LANES as u8);
        assert!(!p.is_valid());
    }

    #[test]
    fn paused_binding_edits_release_old_targets_without_advancing_or_triggering() {
        let mut p = program(); let mut s = ControlState::default();
        p.lanes[0].cells[0] = ControlCell { op: ControlOp::Set, value: 0.7, ..Default::default() };
        step(&mut s, &p, 0, 0.0);
        assert_eq!(s.held(&p).values[0].apply(0.2), 0.7);
        p.lanes[0].enabled = false;
        assert!(s.held(&p).is_empty());
        p.lanes[0].enabled = true;
        p.lanes[0].target = ControlTarget::Visual { parameter: 2 };
        p.lanes[0].cells[0].op = ControlOp::Reset;
        let frame = s.held(&p);
        assert_eq!(frame.values[0].apply(0.3), 0.3);
        assert_eq!(frame.values[0].action, ControlAction::None);
    }

    #[test]
    fn silent_visual_lane_obeys_swing_and_pause_keeps_transport_and_ramp() {
        use crate::{EngineConfig, Pattern, TrackerEvaluator};
        let mut pattern = Pattern { swing: 0.75, ..Default::default() };
        pattern.controls = program();
        pattern.controls.lanes[0].cells[1] = ControlCell { op: ControlOp::Ramp, value: 1.0, beats: 1.0, ..Default::default() };
        let mut evaluator = TrackerEvaluator::new(EngineConfig { bpm: 120.0, sample_rate: 1000.0, ..Default::default() });
        evaluator.playing = true;
        for _ in 0..188 { assert!(evaluator.step_sample(&pattern).controls.is_empty()); }
        let start = evaluator.step_sample(&pattern);
        assert_eq!(start.sample_position, 188);
        assert_eq!(start.row, 1);
        for _ in 0..50 { evaluator.step_sample(&pattern); }
        evaluator.playing = false;
        let held = evaluator.step_sample(&pattern);
        for _ in 0..100 {
            let paused = evaluator.step_sample(&pattern);
            assert_eq!(paused.beat, held.beat);
            assert_eq!(paused.sample_position, held.sample_position);
            assert_eq!(paused.controls, held.controls);
        }
        evaluator.playing = true;
        let resumed = evaluator.step_sample(&pattern);
        assert_eq!(resumed.sample_position, held.sample_position);
        assert!(resumed.controls.values[0].apply(0.0) > 0.0);
        evaluator.reset_transport();
        let restarted = evaluator.step_sample(&pattern);
        assert_eq!(restarted.sample_position, 0);
        assert_ne!(restarted.transport_epoch, held.transport_epoch);
        assert!(restarted.controls.is_empty());
    }

    #[test]
    fn note_locks_follow_probability_nudge_and_empty_next_note_restores_base() {
        use crate::{EngineConfig, Pattern, TrackerEvaluator, NoteCell};
        let mut pattern = Pattern::default();
        pattern.controls = program();
        pattern.controls.lanes[0].source = ControlSource::Notes(0);
        pattern.controls.lanes[0].cells[0] = ControlCell { op: ControlOp::Set, value: 0.9, ..Default::default() };
        pattern.controls.lanes[0].cells[1] = ControlCell { op: ControlOp::Set, value: 0.6, ..Default::default() };
        pattern.lanes[0][0] = NoteCell { active: true, probability: 0, ..Default::default() };
        pattern.lanes[0][1] = NoteCell { active: true, micro_offset: -12, gate_fraction: 0.1, ..Default::default() };
        pattern.lanes[0][3] = NoteCell { active: true, ..Default::default() };
        let mut evaluator = TrackerEvaluator::new(EngineConfig { bpm: 120.0, sample_rate: 1000.0, ..Default::default() });
        evaluator.playing = true;
        for n in 0..500 {
            let frame = evaluator.step_sample(&pattern);
            let expected = if (94..375).contains(&n) { 0.6 } else { 0.2 };
            assert!((frame.controls.values[0].apply(0.2) - expected).abs() < 1e-6, "sample {n}");
        }
    }

    #[test]
    fn note_trigger_events_follow_ratchets_once_per_actual_pulse() {
        use crate::{EngineConfig, Pattern, TrackerEvaluator, NoteCell};
        let mut pattern = Pattern::default();
        pattern.controls = program();
        pattern.controls.lanes[0].target = ControlTarget::Patch { node: 7, parameter: 0 };
        pattern.controls.lanes[0].source = ControlSource::Notes(0);
        pattern.controls.lanes[0].cells[0].op = ControlOp::Trigger;
        pattern.lanes[0][0] = NoteCell { active: true, retrig: 4, ..Default::default() };
        let mut evaluator = TrackerEvaluator::new(EngineConfig { bpm: 120.0, sample_rate: 48000.0, ..Default::default() });
        evaluator.playing = true;
        let mut triggers = 0;
        for _ in 0..12000 {
            if evaluator.step_sample(&pattern).controls.values[0].action == ControlAction::Trigger { triggers += 1; }
        }
        assert_eq!(triggers, 4);
    }
}
