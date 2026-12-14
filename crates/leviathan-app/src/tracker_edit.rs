use std::collections::VecDeque;

use leviathan_core::{
    AutomationRow, NoteCell, Pattern, SoundLock, MAX_NUDGE, MAX_RETRIG, NUM_LANES,
    ROWS_PER_PATTERN,
};
use leviathan_dsp::MachineKind;
use serde::{Deserialize, Serialize};

pub const MAX_UNDO_STEPS: usize = 64;

/// A control clipboard carries its named binding. Pasting values from one
/// parameter into another must never accidentally change a different synth.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlClipboard {
    pub target: leviathan_core::control::ControlTarget,
    pub source: leviathan_core::control::ControlSource,
    pub cells: Vec<leviathan_core::control::ControlCell>,
}

const CONTROL_CLIPBOARD_FORMAT: &str = "leviathan-control-rows";
const MAX_CONTROL_CLIPBOARD_BYTES: usize = 64 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ControlClipboardDocument {
    format: String,
    version: u8,
    controls: ControlClipboard,
}

impl ControlClipboard {
    pub fn capture(pattern: &Pattern, lane: usize, first: usize, last: usize) -> Option<Self> {
        let control = pattern.controls.lanes.get(lane)?;
        if control.phrase.is_some() { return None; }
        let end = last.min(pattern.length.saturating_sub(1)).min(ROWS_PER_PATTERN - 1);
        if first > end || first >= pattern.length { return None; }
        Some(Self { target: control.target, source: control.source,
            cells: control.cells[first..=end].to_vec() })
    }

    fn is_valid(&self) -> bool {
        use leviathan_core::control::{ControlLane, ControlSource, ControlTarget};
        if self.cells.is_empty() || self.cells.len() > ROWS_PER_PATTERN
            || !self.target.is_valid()
            || matches!(self.source, ControlSource::Notes(lane) if usize::from(lane) >= NUM_LANES)
            || self.cells.iter().any(|cell| !cell.is_valid()) { return false; }
        let mut pattern = Pattern::default();
        let lane = &mut pattern.controls.lanes[0];
        *lane = ControlLane { target: self.target, source: self.source,
            enabled: self.target != ControlTarget::None, ..Default::default() };
        lane.cells[..self.cells.len()].copy_from_slice(&self.cells);
        crate::project::validate_pattern(&pattern).is_ok()
    }

    /// Use real clipboard data so native Ctrl+V also works when the OS clipboard
    /// was empty before copying. Instrument bindings remain part of the payload.
    pub fn to_text(&self) -> Option<String> {
        if !self.is_valid() { return None; }
        serde_json::to_string(&ControlClipboardDocument {
            format: CONTROL_CLIPBOARD_FORMAT.into(), version: 1, controls: self.clone(),
        }).ok().filter(|text| text.len() <= MAX_CONTROL_CLIPBOARD_BYTES)
    }

    pub fn from_text(text: &str) -> Option<Self> {
        if text.len() > MAX_CONTROL_CLIPBOARD_BYTES { return None; }
        let document: ControlClipboardDocument = serde_json::from_str(text).ok()?;
        (document.format == CONTROL_CLIPBOARD_FORMAT && document.version == 1
            && document.controls.is_valid()).then_some(document.controls)
    }

    pub fn paste(&self, pattern: &mut Pattern, lane: usize, row: usize) -> bool {
        use leviathan_core::control::ControlTarget;
        if lane >= pattern.controls.lanes.len() || row >= pattern.length || self.cells.is_empty()
            || self.cells.iter().any(|cell| !cell.is_valid()) { return false; }
        let old = pattern.controls.lanes[lane];
        if old.phrase.is_some() { return false; }
        if old.target != ControlTarget::None && old.target != self.target { return false; }
        let occupied = pattern.controls.lanes.iter().enumerate()
            .any(|(index, other)| index != lane && other.enabled && other.target == self.target);
        let target = &mut pattern.controls.lanes[lane];
        if target.target == ControlTarget::None {
            target.target = self.target;
            target.source = self.source;
            target.enabled = !occupied && self.target != ControlTarget::None;
        }
        let count = self.cells.len().min(pattern.length.min(ROWS_PER_PATTERN) - row);
        target.cells[row..row + count].copy_from_slice(&self.cells[..count]);
        *target != old
    }
}

pub fn clear_control_rows(pattern: &mut Pattern, lane: usize, first: usize, last: usize) -> bool {
    let length = pattern.length.min(ROWS_PER_PATTERN);
    let Some(control) = pattern.controls.lanes.get_mut(lane) else { return false; };
    if control.phrase.is_some() || first >= length || first > last { return false; }
    let mut changed = false;
    for cell in &mut control.cells[first..=last.min(length - 1)] {
        changed |= *cell != leviathan_core::control::ControlCell::default();
        *cell = leviathan_core::control::ControlCell::default();
    }
    changed
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockRect {
    pub min_lane: usize,
    pub max_lane: usize,
    pub min_row: usize,
    pub max_row: usize,
}

impl BlockRect {
    pub fn single(lane: usize, row: usize) -> Self {
        let l = lane.min(NUM_LANES - 1);
        let r = row.min(ROWS_PER_PATTERN - 1);
        Self {
            min_lane: l,
            max_lane: l,
            min_row: r,
            max_row: r,
        }
    }

    pub fn from_corners(a: (usize, usize), b: (usize, usize)) -> Self {
        let min_lane = a.0.min(b.0).min(NUM_LANES - 1);
        let max_lane = a.0.max(b.0).min(NUM_LANES - 1);
        let min_row = a.1.min(b.1).min(ROWS_PER_PATTERN - 1);
        let max_row = a.1.max(b.1).min(ROWS_PER_PATTERN - 1);
        Self {
            min_lane,
            max_lane,
            min_row,
            max_row,
        }
    }

    #[inline]
    pub fn contains(self, lane: usize, row: usize) -> bool {
        lane >= self.min_lane
            && lane <= self.max_lane
            && row >= self.min_row
            && row <= self.max_row
    }

    #[inline]
    pub fn is_multi_cell(self) -> bool {
        self.min_lane != self.max_lane || self.min_row != self.max_row
    }

    #[inline]
    pub fn dimensions(self) -> (usize, usize) {
        (
            self.max_lane - self.min_lane + 1,
            self.max_row - self.min_row + 1,
        )
    }

    pub fn available_steps(self, pattern_length: usize) -> usize {
        let end = if self.min_row == self.max_row {
            pattern_length
        } else {
            (self.max_row + 1).min(pattern_length)
        };
        end.min(ROWS_PER_PATTERN).saturating_sub(self.min_row)
    }

    /// Intersect a selection with the playable rows, leaving stored inactive rows untouched.
    pub fn within_pattern(self, pattern_length: usize) -> Option<Self> {
        let length = pattern_length.min(ROWS_PER_PATTERN);
        if self.min_lane > self.max_lane || self.min_lane >= NUM_LANES
            || self.min_row > self.max_row || self.min_row >= length
        {
            return None;
        }
        Some(Self {
            max_lane: self.max_lane.min(NUM_LANES - 1),
            max_row: self.max_row.min(length - 1),
            ..self
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlockClipboard {
    pub width_lanes: usize,
    pub height_rows: usize,
    pub cells: Vec<Vec<NoteCell>>,
}

const CLIPBOARD_FORMAT: &str = "leviathan-tracker-block";
const CLIPBOARD_VERSION: u8 = 1;
const MAX_CLIPBOARD_BYTES: usize = 512 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ClipboardDocument {
    format: String,
    version: u8,
    block: BlockClipboard,
}

impl BlockClipboard {
    pub fn capture(pattern: &Pattern, rect: BlockRect) -> Self {
        let Some(rect) = rect.within_pattern(pattern.length) else {
            return Self { width_lanes: 0, height_rows: 0, cells: Vec::new() };
        };
        let (width_lanes, height_rows) = rect.dimensions();
        let mut cells = Vec::with_capacity(width_lanes);
        for l in rect.min_lane..=rect.max_lane {
            let mut col = Vec::with_capacity(height_rows);
            for r in rect.min_row..=rect.max_row {
                col.push(pattern.lanes[l][r]);
            }
            cells.push(col);
        }
        Self {
            width_lanes,
            height_rows,
            cells,
        }
    }

    fn is_valid(&self) -> bool {
        (1..=NUM_LANES).contains(&self.width_lanes)
            && (1..=ROWS_PER_PATTERN).contains(&self.height_rows)
            && self.cells.len() == self.width_lanes
            && self.cells.iter().all(|lane| lane.len() == self.height_rows)
            // Keep clipboard imports subject to the same cell bounds as project loading.
            && self.cells.iter().flatten().all(|cell| {
                cell.midi <= 127 && cell.velocity <= 127 && cell.probability <= 100
                    && (0.0..=1.0).contains(&cell.gate_fraction)
                    && (-MAX_NUDGE..=MAX_NUDGE).contains(&cell.micro_offset)
                    && (1..=MAX_RETRIG).contains(&cell.retrig)
                    && MachineKind::is_step_lock_valid(cell.lock.machine)
                    && cell.lock.mask <= 0xff
                    && cell.lock.values.iter().all(|value| value.is_finite())
                    && cell.mix.is_valid()
            })
    }

    /// Real, versioned clipboard data also makes native Ctrl+V work with an initially empty
    /// OS clipboard: egui-winit emits Paste only when it can retrieve nonempty text.
    pub fn to_text(&self) -> Option<String> {
        if !self.is_valid() {
            return None;
        }
        serde_json::to_string(&ClipboardDocument {
            format: CLIPBOARD_FORMAT.into(),
            version: CLIPBOARD_VERSION,
            block: self.clone(),
        }).ok().filter(|text| text.len() <= MAX_CLIPBOARD_BYTES)
    }

    pub fn from_text(text: &str) -> Option<Self> {
        if text.len() > MAX_CLIPBOARD_BYTES {
            return None;
        }
        let document: ClipboardDocument = serde_json::from_str(text).ok()?;
        (document.format == CLIPBOARD_FORMAT && document.version == CLIPBOARD_VERSION
            && document.block.is_valid()).then_some(document.block)
    }

    pub fn paste(&self, pattern: &mut Pattern, dst_lane: usize, dst_row: usize) {
        let width = self.width_lanes.min(NUM_LANES.saturating_sub(dst_lane));
        let height = self.height_rows.min(pattern.length.min(ROWS_PER_PATTERN).saturating_sub(dst_row));
        for (dl, col) in self.cells.iter().take(width).enumerate() {
            for (dr, &cell) in col.iter().take(height).enumerate() {
                pattern.lanes[dst_lane + dl][dst_row + dr] = cell;
            }
        }
    }
}

pub fn clear_rect(pattern: &mut Pattern, rect: BlockRect, wipe_locks: bool) {
    let Some(rect) = rect.within_pattern(pattern.length) else { return };
    for l in rect.min_lane..=rect.max_lane {
        for r in rect.min_row..=rect.max_row {
            if wipe_locks {
                pattern.lanes[l][r] = NoteCell {
                    lock: SoundLock::default(),
                    ..NoteCell::default()
                };
            } else {
                pattern.lanes[l][r].active = false;
                pattern.lanes[l][r].air = false;
            }
        }
    }
}

pub fn transpose_rect(pattern: &mut Pattern, rect: BlockRect, semitones: i32) -> usize {
    let Some(rect) = rect.within_pattern(pattern.length) else { return 0 };
    let mut count = 0usize;
    for l in rect.min_lane..=rect.max_lane {
        for r in rect.min_row..=rect.max_row {
            let cell = &mut pattern.lanes[l][r];
            if cell.active && !cell.air {
                cell.midi = (cell.midi as i32 + semitones).clamp(12, 108) as u8;
                count += 1;
            }
        }
    }
    count
}

#[derive(Clone, Copy)]
pub struct EuclideanFill {
    pub pulses: usize,
    pub steps: usize,
    pub rotation: i32,
}

impl Default for EuclideanFill {
    fn default() -> Self {
        Self {
            pulses: 5,
            steps: 16,
            rotation: 0,
        }
    }
}

impl EuclideanFill {
    pub fn apply(self, pattern: &mut Pattern, rect: BlockRect) -> bool {
        let Some(rect) = rect.within_pattern(pattern.length) else { return false };
        let steps = self.steps.min(rect.available_steps(pattern.length));
        let rhythm = euclidean_rhythm(self.pulses.min(steps), steps, self.rotation);
        let mut changed = false;
        for lane in &mut pattern.lanes[rect.min_lane..=rect.max_lane] {
            let seed = lane[rect.min_row];
            for (cell, hit) in lane[rect.min_row..].iter_mut().zip(rhythm.iter().copied()) {
                let before = *cell;
                if hit && !cell.active {
                    cell.midi = seed.midi;
                    cell.velocity = seed.velocity;
                    cell.air = seed.air;
                }
                cell.active = hit;
                if !hit {
                    cell.air = false;
                }
                changed |= *cell != before;
            }
        }
        changed
    }
}

fn euclidean_rhythm(pulses: usize, steps: usize, rotation: i32) -> Vec<bool> {
    if pulses == 0 || pulses == steps {
        return vec![pulses != 0; steps];
    }

    // Bjorklund's Euclidean divisions describe how to join groups of hits and rests.
    let mut remainders = vec![pulses];
    let mut counts = Vec::new();
    let mut divisor = steps - pulses;
    let mut remainder = pulses;
    while remainder > 1 {
        counts.push(divisor / remainder);
        (divisor, remainder) = (remainder, divisor % remainder);
        remainders.push(remainder);
    }
    counts.push(divisor);

    fn build(level: isize, counts: &[usize], remainders: &[usize], rhythm: &mut Vec<bool>) {
        match level {
            -2 => rhythm.push(true),
            -1 => rhythm.push(false),
            _ => {
                for _ in 0..counts[level as usize] {
                    build(level - 1, counts, remainders, rhythm);
                }
                if remainders[level as usize] != 0 {
                    build(level - 2, counts, remainders, rhythm);
                }
            }
        }
    }

    let mut rhythm = Vec::with_capacity(steps);
    build(counts.len() as isize - 1, &counts, &remainders, &mut rhythm);
    let first_hit = rhythm.iter().position(|&hit| hit).unwrap();
    rhythm.rotate_left(first_hit);
    rhythm.rotate_right(rotation.rem_euclid(steps as i32) as usize);
    rhythm
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RampTarget {
    #[default]
    Velocity,
    Z,
    Roll,
    Feedback,
}

impl RampTarget {
    pub const ALL: [Self; 4] = [Self::Velocity, Self::Z, Self::Roll, Self::Feedback];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Velocity => "Velocity",
            Self::Z => "Z",
            Self::Roll => "Roll",
            Self::Feedback => "Feedback",
        }
    }

    fn automation(self, row: &mut AutomationRow) -> &mut f32 {
        match self {
            Self::Z => &mut row.z,
            Self::Roll => &mut row.roll,
            Self::Feedback => &mut row.feedback,
            Self::Velocity => unreachable!("velocity is stored per lane"),
        }
    }

    pub fn apply(self, pattern: &mut Pattern, rect: BlockRect) -> bool {
        let Some(rect) = rect.within_pattern(pattern.length) else { return false };
        let span = rect.max_row - rect.min_row;
        if span < 2 {
            return false;
        }
        let mut changed = false;
        let lerp =
            |from: f32, to: f32, offset: usize| from + (to - from) * offset as f32 / span as f32;
        if self == Self::Velocity {
            for lane in &mut pattern.lanes[rect.min_lane..=rect.max_lane] {
                let rows = &mut lane[rect.min_row..=rect.max_row];
                let from = f32::from(rows[0].velocity);
                let to = f32::from(rows[span].velocity);
                for (offset, cell) in rows.iter_mut().enumerate().skip(1).take(span - 1) {
                    let velocity = lerp(from, to, offset).round() as u8;
                    changed |= cell.velocity != velocity;
                    cell.velocity = velocity;
                }
            }
        } else {
            let rows = &mut pattern.automation[rect.min_row..=rect.max_row];
            let from = *self.automation(&mut rows[0]);
            let to = *self.automation(&mut rows[span]);
            for (offset, row) in rows.iter_mut().enumerate().skip(1).take(span - 1) {
                let field = self.automation(row);
                let value = lerp(from, to, offset);
                changed |= *field != value;
                *field = value;
            }
        }
        changed
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scale {
    #[default]
    Chromatic,
    Major,
    Minor,
    Dorian,
    Phrygian,
    MajorPentatonic,
    MinorPentatonic,
}

impl Scale {
    pub const ALL: [Self; 7] = [
        Self::Chromatic,
        Self::Major,
        Self::Minor,
        Self::Dorian,
        Self::Phrygian,
        Self::MajorPentatonic,
        Self::MinorPentatonic,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Chromatic => "Chromatic",
            Self::Major => "Major",
            Self::Minor => "Natural minor",
            Self::Dorian => "Dorian",
            Self::Phrygian => "Phrygian",
            Self::MajorPentatonic => "Major pentatonic",
            Self::MinorPentatonic => "Minor pentatonic",
        }
    }

    fn intervals(self) -> &'static [u8] {
        match self {
            Self::Chromatic => &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
            Self::Major => &[0, 2, 4, 5, 7, 9, 11],
            Self::Minor => &[0, 2, 3, 5, 7, 8, 10],
            Self::Dorian => &[0, 2, 3, 5, 7, 9, 10],
            Self::Phrygian => &[0, 1, 3, 5, 7, 8, 10],
            Self::MajorPentatonic => &[0, 2, 4, 7, 9],
            Self::MinorPentatonic => &[0, 3, 5, 7, 10],
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ScaleLock {
    pub root: u8,
    pub scale: Scale,
}

impl ScaleLock {
    pub fn quantize(self, midi: u8) -> u8 {
        if self.scale == Scale::Chromatic {
            return midi.min(127);
        }
        let root = self.root % 12;
        // Ascending candidates choose the lower pitch when two notes are equally close.
        (0_u8..=127)
            .filter(|&note| self.scale.intervals().contains(&((note + 12 - root) % 12)))
            .min_by_key(|note| note.abs_diff(midi))
            .unwrap_or(midi.min(127))
    }

    pub fn apply(self, pattern: &mut Pattern, rect: BlockRect) -> bool {
        let Some(rect) = rect.within_pattern(pattern.length) else { return false };
        let mut changed = false;
        for lane in &mut pattern.lanes[rect.min_lane..=rect.max_lane] {
            for cell in &mut lane[rect.min_row..=rect.max_row] {
                if cell.active && !cell.air {
                    let midi = self.quantize(cell.midi);
                    changed |= cell.midi != midi;
                    cell.midi = midi;
                }
            }
        }
        changed
    }
}

struct EditSnapshot {
    pattern: Box<Pattern>,
    bpm: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlEditOwner {
    Aligned,
    Floating,
}

#[derive(Default)]
pub struct EditHistory {
    undo_stack: VecDeque<EditSnapshot>,
    redo_stack: VecDeque<EditSnapshot>,
    control_gesture: Option<EditSnapshot>,
    control_gesture_changed: bool,
    control_owner: Option<ControlEditOwner>,
    control_owner_visible: bool,
    control_text_focus: Option<eframe::egui::Id>,
}

impl EditHistory {
    pub fn record_before_edit(&mut self, current: &Pattern) {
        self.record_before_import(current, None);
    }

    pub fn record_before_import(&mut self, current: &Pattern, bpm: Option<f64>) {
        self.finish_control_edit();
        Self::push_snapshot(&mut self.undo_stack, current.clone(), bpm);
        self.redo_stack.clear();
    }

    pub fn edit(
        &mut self,
        current: &mut Pattern,
        apply: impl FnOnce(&mut Pattern) -> bool,
    ) -> bool {
        let mut edited = current.clone();
        if !apply(&mut edited) {
            return false;
        }
        self.finish_control_edit();
        Self::push_snapshot(
            &mut self.undo_stack,
            std::mem::replace(current, edited),
            None,
        );
        self.redo_stack.clear();
        true
    }

    /// One lifecycle surrounds both control editors. A hidden or unrelated
    /// editor must not finish the other editor's drag or focused numeric edit.
    pub fn begin_control_frame(&mut self, ctx: &eframe::egui::Context) {
        let focused = Self::control_text_focus(ctx);
        if (self.control_text_focus.is_some() && self.control_text_focus != focused)
            || ctx.input(|input| input.pointer.any_pressed() || !input.focused)
        {
            self.finish_control_edit();
        }
        self.control_owner_visible = false;
    }

    pub fn show_control_editor(&mut self, owner: ControlEditOwner) {
        if self.control_owner == Some(owner) {
            self.control_owner_visible = true;
        }
    }

    pub fn end_control_frame(&mut self, ctx: &eframe::egui::Context) {
        let focused = Self::control_text_focus(ctx);
        if !self.control_owner_visible
            || !ctx.input(|input| input.focused)
            || !crate::editing_history::gesture_active(ctx)
            || (self.control_text_focus.is_some() && self.control_text_focus != focused)
        {
            self.finish_control_edit();
        }
        self.control_text_focus = focused;
    }

    fn control_text_focus(ctx: &eframe::egui::Context) -> Option<eframe::egui::Id> {
        if crate::tracker_focus::owns_keyboard(ctx) { None }
        else { ctx.memory(|memory| memory.focused()) }
    }

    /// Control gestures share the ordinary pattern history. Keep the original
    /// snapshot until release/focus loss, so a drag back to its origin is a
    /// no-op and does not discard a valid redo branch.
    pub fn observe_control_edit(&mut self, owner: ControlEditOwner, before: Pattern, current: &Pattern) {
        if before.controls != current.controls {
            if self.control_owner != Some(owner) {
                self.finish_control_edit();
            }
            if self.control_gesture.is_none() {
                self.control_gesture = Some(EditSnapshot { pattern: Box::new(before), bpm: None });
                self.control_owner = Some(owner);
            }
            self.control_owner_visible = true;
        }
        if self.control_owner == Some(owner) {
            if let Some(snapshot) = &self.control_gesture {
                self.control_gesture_changed = snapshot.pattern.controls != current.controls;
            }
        }
    }

    pub fn finish_control_edit(&mut self) {
        if let Some(snapshot) = self.control_gesture.take() {
            if self.control_gesture_changed {
                if self.undo_stack.len() >= MAX_UNDO_STEPS {
                    self.undo_stack.pop_front();
                }
                self.undo_stack.push_back(snapshot);
                self.redo_stack.clear();
            }
        }
        self.control_gesture_changed = false;
        self.control_owner = None;
        self.control_owner_visible = false;
        self.control_text_focus = None;
    }

    fn push_snapshot(stack: &mut VecDeque<EditSnapshot>, pattern: Pattern, bpm: Option<f64>) {
        if stack.len() >= MAX_UNDO_STEPS {
            stack.pop_front();
        }
        stack.push_back(EditSnapshot {
            pattern: Box::new(pattern),
            bpm,
        });
    }

    fn restore(
        from: &mut VecDeque<EditSnapshot>,
        to: &mut VecDeque<EditSnapshot>,
        current: &mut Pattern,
        bpm: &mut f64,
    ) -> bool {
        let Some(snapshot) = from.pop_back() else {
            return false;
        };
        let previous_bpm = snapshot.bpm.map(|value| std::mem::replace(bpm, value));
        Self::push_snapshot(
            to,
            std::mem::replace(current, *snapshot.pattern),
            previous_bpm,
        );
        true
    }

    pub fn undo(&mut self, current: &mut Pattern, bpm: &mut f64) -> bool {
        self.finish_control_edit();
        Self::restore(&mut self.undo_stack, &mut self.redo_stack, current, bpm)
    }

    pub fn redo(&mut self, current: &mut Pattern, bpm: &mut f64) -> bool {
        self.finish_control_edit();
        Self::restore(&mut self.redo_stack, &mut self.undo_stack, current, bpm)
    }

    pub fn undo_len(&self) -> usize {
        self.undo_stack.len() + usize::from(self.control_gesture_changed)
    }

    pub fn redo_len(&self) -> usize {
        if self.control_gesture_changed { 0 } else { self.redo_stack.len() }
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_clipboard_preserves_named_target_and_does_not_touch_notes() {
        use leviathan_core::control::{ControlCell, ControlOp, ControlTarget};
        let mut pattern = Pattern::default();
        let target = ControlTarget::Patch { node: 17, parameter: 0x105 };
        pattern.controls.lanes[0].target = target;
        pattern.controls.lanes[0].enabled = true;
        pattern.controls.lanes[0].cells[2] = ControlCell { op: ControlOp::Ramp, value: 0.7, beats: 2.0, ..Default::default() };
        let notes = pattern.lanes;
        let clipboard = ControlClipboard::capture(&pattern, 0, 2, 3).unwrap();
        assert!(clipboard.paste(&mut pattern, 0, 8));
        assert_eq!(pattern.controls.lanes[0].cells[8], clipboard.cells[0]);
        pattern.controls.lanes[1].target = ControlTarget::Visual { parameter: 1 };
        assert!(!clipboard.paste(&mut pattern, 1, 8));
        assert_eq!(pattern.controls.lanes[1].target, ControlTarget::Visual { parameter: 1 });
        assert!(clipboard.paste(&mut pattern, 2, 8));
        assert_eq!(pattern.controls.lanes[2].target, target);
        assert!(!pattern.controls.lanes[2].enabled, "A copied binding must not conflict with its enabled source");
        assert_eq!(pattern.lanes, notes);
        assert!(pattern.controls.is_valid());
    }

    #[test]
    fn control_clipboard_text_is_typed_bounded_and_project_validated() {
        use leviathan_core::control::{ControlCell, ControlOp, ControlSource, ControlTarget};
        let clipboard = ControlClipboard { target: ControlTarget::Visual { parameter: 1 },
            source: ControlSource::Rows,
            cells: vec![ControlCell { op: ControlOp::Ramp, value: 0.72, beats: 6.0, ..Default::default() }] };
        let text = clipboard.to_text().unwrap();
        assert_eq!(ControlClipboard::from_text(&text), Some(clipboard.clone()));
        assert!(ControlClipboard::from_text("a project filename").is_none());
        assert!(ControlClipboard::from_text(&" ".repeat(MAX_CONTROL_CLIPBOARD_BYTES + 1)).is_none());
        assert!(ControlClipboard::from_text(&text.replace("\"version\":1", "\"version\":2")).is_none());
        for invalid in [
            ControlClipboard { source: ControlSource::Notes(NUM_LANES as u8), ..clipboard.clone() },
            ControlClipboard { target: ControlTarget::Visual { parameter: 255 }, ..clipboard.clone() },
            ControlClipboard { cells: vec![ControlCell { op: ControlOp::Set, value: 2.0, beats: 1.0, ..Default::default() }], ..clipboard.clone() },
            ControlClipboard { cells: vec![ControlCell { op: ControlOp::Trigger, ..Default::default() }], ..clipboard.clone() },
            ControlClipboard { cells: vec![ControlCell::default(); ROWS_PER_PATTERN + 1], ..clipboard.clone() },
        ] {
            assert!(invalid.to_text().is_none());
            let raw = serde_json::to_string(&ControlClipboardDocument {
                format: CONTROL_CLIPBOARD_FORMAT.into(), version: 1, controls: invalid,
            }).unwrap();
            assert!(ControlClipboard::from_text(&raw).is_none());
        }
    }

    #[test]
    fn control_delete_and_undo_restore_exact_events_and_bindings() {
        use leviathan_core::control::{ControlCell, ControlOp, ControlSource, ControlTarget};
        let mut pattern = Pattern::default();
        pattern.length = 16;
        pattern.controls.lanes[3].target = ControlTarget::Voice { lane: 1, parameter: 0 };
        pattern.controls.lanes[3].source = ControlSource::Notes(1);
        pattern.controls.lanes[3].enabled = true;
        pattern.controls.lanes[3].cells[8] = ControlCell { op: ControlOp::Trigger, ..Default::default() };
        pattern.controls.lanes[3].cells[20] = ControlCell { op: ControlOp::Reset, ..Default::default() };
        let before = pattern.controls;
        let mut history = EditHistory::default();
        assert!(history.edit(&mut pattern, |pattern| clear_control_rows(pattern, 3, 0, 63)));
        assert_eq!(pattern.controls.lanes[3].cells[20], before.lanes[3].cells[20], "Inactive rows remain stored");
        assert_eq!(pattern.controls.lanes[3].target, before.lanes[3].target);
        assert!(history.undo(&mut pattern, &mut 120.0));
        assert_eq!(pattern.controls, before);
        assert!(history.redo(&mut pattern, &mut 120.0));
        assert_eq!(pattern.controls.lanes[3].cells[8].op, ControlOp::Empty);
    }

    #[test]
    fn copy_paste_and_bulk_edits_preserve_inactive_rows() {
        let mut pattern = Pattern { length: 8, ..Pattern::default() };
        for (row, cell) in pattern.lanes[0].iter_mut().enumerate() {
            *cell = NoteCell {
                active: true, midi: 61, velocity: (row + 20) as u8,
                lock: SoundLock { mask: 1, values: [0.25; 8], ..SoundLock::default() },
                ..NoteCell::default()
            };
        }
        let hidden = pattern.lanes[0][8..].to_vec();
        let automation = pattern.automation[8..].to_vec();
        let oversized = BlockRect::from_corners((0, 0), (0, 63));
        let clip = BlockClipboard::capture(&pattern, oversized);
        assert_eq!((clip.width_lanes, clip.height_rows), (1, 8));

        clip.paste(&mut pattern, 0, 6);
        assert_eq!(pattern.lanes[0][6].velocity, 20);
        assert_eq!(pattern.lanes[0][7].velocity, 21);
        transpose_rect(&mut pattern, oversized, 1);
        ScaleLock { root: 0, scale: Scale::Major }.apply(&mut pattern, oversized);
        RampTarget::Velocity.apply(&mut pattern, oversized);
        pattern.automation[7].z = 1.0;
        RampTarget::Z.apply(&mut pattern, oversized);
        EuclideanFill { pulses: 2, steps: 64, rotation: 0 }.apply(&mut pattern, oversized);
        clear_rect(&mut pattern, oversized, true);
        assert_eq!(&pattern.lanes[0][8..], hidden.as_slice());
        assert_eq!(&pattern.automation[8..], automation.as_slice());
        assert!(pattern.lanes[0][..8].iter().all(|cell| *cell == NoteCell::default()));

        // A wholly inactive selection is empty, rather than redirected to the last active row.
        let outside = BlockRect::from_corners((0, 8), (0, 63));
        let before = pattern.clone();
        clear_rect(&mut pattern, outside, true);
        assert_eq!(transpose_rect(&mut pattern, outside, 12), 0);
        assert!(!RampTarget::Velocity.apply(&mut pattern, outside));
        assert!(!ScaleLock::default().apply(&mut pattern, outside));
        assert!(!EuclideanFill::default().apply(&mut pattern, outside));
        clip.paste(&mut pattern, 0, 8);
        assert_eq!(pattern.lanes, before.lanes);
        assert_eq!(pattern.automation, before.automation);
        assert_eq!(BlockClipboard::capture(&pattern, outside).height_rows, 0);
    }

    #[test]
    fn structured_clipboard_roundtrips_all_note_fields_and_a_full_pattern() {
        let mut pattern = Pattern::default();
        pattern.lanes[5][63] = NoteCell {
            active: true, air: true, midi: 43, velocity: 117,
            gate_fraction: 0.1234567, probability: 73,
            fill: leviathan_core::FillCondition::WhenFill,
            lock: SoundLock { machine: 1, mask: 5, values: [0.1234567; 8] },
            mix: leviathan_core::MixerLock {
                pan: Some(-0.25), delay_send: Some(0.6), fx_send: Some(0.1),
            },
            micro_offset: -24, retrig: 4,
        };
        let clip = BlockClipboard::capture(&pattern, BlockRect::from_corners((0, 0), (5, 63)));
        let text = clip.to_text().unwrap();
        assert!(text.len() < MAX_CLIPBOARD_BYTES);
        assert!(text.contains(CLIPBOARD_FORMAT));
        let loaded = BlockClipboard::from_text(&text).unwrap();
        assert_eq!((loaded.width_lanes, loaded.height_rows), (6, 64));
        assert_eq!(loaded.cells, clip.cells);
    }

    #[test]
    fn clipboard_rejects_unrelated_oversized_malformed_and_invalid_data() {
        assert!(BlockClipboard::from_text("unrelated clipboard text").is_none());
        assert!(BlockClipboard::from_text(&" ".repeat(MAX_CLIPBOARD_BYTES + 1)).is_none());
        let clip = BlockClipboard::capture(&Pattern::default(), BlockRect::single(0, 0));
        let document: serde_json::Value = serde_json::from_str(&clip.to_text().unwrap()).unwrap();
        for (pointer, invalid) in [
            ("/format", serde_json::json!("another-app")),
            ("/version", serde_json::json!(2)),
            ("/block/width_lanes", serde_json::json!(7)),
            ("/block/height_rows", serde_json::json!(65)),
            ("/block/height_rows", serde_json::json!(2)),
            ("/block/cells/0/0/midi", serde_json::json!(255)),
            ("/block/cells/0/0/gate_fraction", serde_json::json!(1.1)),
            ("/block/cells/0/0/micro_offset", serde_json::json!(25)),
            ("/block/cells/0/0/retrig", serde_json::json!(0)),
            ("/block/cells/0/0/lock/machine", serde_json::json!(32767)),
            ("/block/cells/0/0/lock/mask", serde_json::json!(256)),
            ("/block/cells/0/0/mix", serde_json::json!({"pan": 2.0})),
        ] {
            let mut corrupt = document.clone();
            if pointer.ends_with("/mix") {
                corrupt["block"]["cells"][0][0]["mix"] = invalid;
            } else {
                *corrupt.pointer_mut(pointer).unwrap() = invalid;
            }
            assert!(BlockClipboard::from_text(&corrupt.to_string()).is_none(), "{pointer}");
        }
    }

    #[test]
    fn undo_and_redo_restore_exact_pattern_states() {
        let mut pat = Pattern::default();
        let mut hist = EditHistory::default();
        let mut bpm = 120.0;

        hist.record_before_edit(&pat);
        pat.lanes[0][0].active = true;
        pat.lanes[0][0].midi = 48;

        hist.record_before_edit(&pat);
        pat.lanes[0][0].midi = 60;

        assert_eq!(hist.undo_len(), 2);
        assert!(hist.undo(&mut pat, &mut bpm));
        assert_eq!(pat.lanes[0][0].midi, 48);
        assert!(hist.undo(&mut pat, &mut bpm));
        assert!(!pat.lanes[0][0].active);

        assert!(hist.redo(&mut pat, &mut bpm));
        assert!(pat.lanes[0][0].active);
        assert_eq!(pat.lanes[0][0].midi, 48);
    }

    #[test]
    fn control_gestures_coalesce_and_keep_note_edits_in_order() {
        use leviathan_core::control::{ControlOp, ControlTarget};
        let mut pattern = Pattern::default();
        let mut history = EditHistory::default();
        let mut bpm = 120.0;
        history.record_before_edit(&pattern);
        pattern.lanes[0][0].active = true;
        for value in [0.2, 0.4, 0.7] {
            let before = pattern.clone();
            let lane = &mut pattern.controls.lanes[0];
            lane.enabled = true;
            lane.target = ControlTarget::Visual { parameter: 3 };
            lane.cells[0].op = ControlOp::Set;
            lane.cells[0].value = value;
            history.observe_control_edit(ControlEditOwner::Floating, before, &pattern);
        }
        assert_eq!(history.undo_len(), 2, "one control gesture after the earlier note");
        // A normal note edit commits an unfinished control gesture first.
        history.record_before_edit(&pattern);
        pattern.lanes[0][1].active = true;
        assert_eq!(history.undo_len(), 3);
        assert!(history.undo(&mut pattern, &mut bpm));
        assert!(!pattern.lanes[0][1].active);
        assert_eq!(pattern.controls.lanes[0].cells[0].value, 0.7);
        assert!(history.undo(&mut pattern, &mut bpm));
        assert!(pattern.controls.is_empty());
        assert!(pattern.lanes[0][0].active, "control undo preserves the preceding note");
        assert!(history.redo(&mut pattern, &mut bpm));
        assert_eq!(pattern.controls.lanes[0].cells[0].value, 0.7);
        assert!(history.redo(&mut pattern, &mut bpm));
        assert!(pattern.lanes[0][1].active);
    }

    #[test]
    fn control_gesture_returning_to_origin_preserves_redo() {
        let mut pattern = Pattern::default();
        let mut history = EditHistory::default();
        let mut bpm = 120.0;
        history.record_before_edit(&pattern);
        pattern.lanes[0][0].active = true;
        history.undo(&mut pattern, &mut bpm);
        for value in [0.8, 0.4, 0.0] {
            let before = pattern.clone();
            pattern.controls.lanes[0].cells[0].value = value;
            history.observe_control_edit(ControlEditOwner::Aligned, before, &pattern);
        }
        history.finish_control_edit();
        assert_eq!(history.undo_len(), 0);
        assert_eq!(history.redo_len(), 1);
        assert!(history.redo(&mut pattern, &mut bpm));
        assert!(pattern.lanes[0][0].active);
    }

    #[test]
    fn control_edit_owners_keep_unfinished_transactions_separate() {
        let mut pattern = Pattern::default();
        let mut history = EditHistory::default();
        let mut bpm = 120.0;
        for (owner, value) in [
            (ControlEditOwner::Aligned, 0.25),
            (ControlEditOwner::Aligned, 0.5),
            (ControlEditOwner::Floating, 0.75),
            (ControlEditOwner::Floating, 1.0),
        ] {
            let before = pattern.clone();
            pattern.controls.lanes[0].cells[0].value = value;
            history.observe_control_edit(owner, before, &pattern);
        }
        assert_eq!(history.undo_len(), 2);
        assert!(history.undo(&mut pattern, &mut bpm));
        assert_eq!(pattern.controls.lanes[0].cells[0].value, 0.5);
        assert!(history.undo(&mut pattern, &mut bpm));
        assert_eq!(pattern.controls.lanes[0].cells[0].value, 0.0);
        assert!(history.redo(&mut pattern, &mut bpm));
        assert_eq!(pattern.controls.lanes[0].cells[0].value, 0.5);
        assert!(history.redo(&mut pattern, &mut bpm));
        assert_eq!(pattern.controls.lanes[0].cells[0].value, 1.0);
    }

    #[test]
    fn block_copy_cut_and_paste_preserve_notes_and_sound_locks() {
        let mut pat = Pattern::default();
        pat.lanes[1][2] = NoteCell {
            active: true,
            midi: 64,
            velocity: 112,
            lock: SoundLock {
                machine: 1,
                mask: 0b0101,
                values: [0.8, 0.0, 0.4, 0.0, 0.0, 0.0, 0.0, 0.0],
            },
            ..NoteCell::default()
        };

        let src = BlockRect::from_corners((2, 4), (1, 2));
        assert_eq!(src.min_lane, 1);
        assert_eq!(src.max_lane, 2);
        let clip = BlockClipboard::capture(&pat, src);
        clear_rect(&mut pat, src, true);
        assert!(!pat.lanes[1][2].active);

        clip.paste(&mut pat, 4, 62);
        assert!(pat.lanes[4][62].active);
        assert_eq!(pat.lanes[4][62].midi, 64);
        assert_eq!(pat.lanes[4][62].lock.mask, 0b0101);
    }

    #[test]
    fn semitone_and_octave_transpose_skip_inactive_and_air_cells() {
        let mut pat = Pattern::default();
        pat.lanes[0][0] = NoteCell {
            active: true,
            midi: 60,
            ..NoteCell::default()
        };
        pat.lanes[0][1] = NoteCell {
            active: true,
            air: true,
            midi: 60,
            ..NoteCell::default()
        };
        let rect = BlockRect::from_corners((0, 0), (0, 3));
        let changed = transpose_rect(&mut pat, rect, 12);
        assert_eq!(changed, 1);
        assert_eq!(pat.lanes[0][0].midi, 72);
        assert_eq!(pat.lanes[0][1].midi, 60);
    }

    #[test]
    fn bjorklund_distributes_hits_with_wrapped_rotation() {
        let hits = |pulses, steps, rotation| {
            euclidean_rhythm(pulses, steps, rotation)
                .into_iter()
                .enumerate()
                .filter_map(|(row, hit)| hit.then_some(row))
                .collect::<Vec<_>>()
        };
        assert_eq!(hits(3, 8, 0), [0, 3, 6]);
        assert_eq!(hits(3, 8, -1), [2, 5, 7]);
        assert_eq!(hits(5, 16, 2), [2, 5, 8, 11, 14]);
        for steps in 1..=ROWS_PER_PATTERN {
            for pulses in 0..=steps {
                let hits = hits(pulses, steps, 17);
                assert_eq!(hits.len(), pulses);
                if let [first, .., last] = hits.as_slice() {
                    let wrap = steps + first - last;
                    let (min, max) = hits.windows(2).fold((wrap, wrap), |(min, max), pair| {
                        let gap = pair[1] - pair[0];
                        (min.min(gap), max.max(gap))
                    });
                    assert!(max - min <= 1, "{pulses}/{steps}");
                }
            }
        }
    }

    #[test]
    fn euclidean_fill_preserves_locks_and_is_one_undoable_edit() {
        let mut pattern = Pattern {
            length: 8,
            ..Pattern::default()
        };
        pattern.lanes[3][1].midi = 42;
        pattern.lanes[3][1].velocity = 111;
        pattern.lanes[3][3].lock.mask = 4;
        pattern.lanes[3][7].active = true;
        let original = pattern.lanes[3];
        let rect = BlockRect::from_corners((3, 1), (3, 6));
        let fill = EuclideanFill {
            pulses: 3,
            steps: 16,
            rotation: 0,
        };
        let mut history = EditHistory::default();
        assert!(history.edit(&mut pattern, |pattern| fill.apply(pattern, rect)));
        let filled = pattern.lanes[3];
        for row in [1, 3, 5] {
            assert!(filled[row].active);
            assert_eq!((filled[row].midi, filled[row].velocity), (42, 111));
        }
        assert_eq!(filled[3].lock.mask, 4);
        assert_eq!(filled[7], original[7]);
        assert!(!history.edit(&mut pattern, |pattern| fill.apply(pattern, rect)));
        assert_eq!(history.undo_len(), 1);
        let mut bpm = 120.0;
        assert!(history.undo(&mut pattern, &mut bpm));
        assert_eq!(pattern.lanes[3], original);
        assert!(history.redo(&mut pattern, &mut bpm));
        assert_eq!(pattern.lanes[3], filled);
    }

    #[test]
    fn ramps_keep_endpoints_and_only_write_the_selected_field() {
        let mut pattern = Pattern::default();
        let rect = BlockRect::from_corners((0, 2), (1, 6));
        for (lane, from, to) in [(0, 10, 110), (1, 100, 20)] {
            pattern.lanes[lane][2].velocity = from;
            pattern.lanes[lane][6].velocity = to;
        }
        assert!(RampTarget::Velocity.apply(&mut pattern, rect));
        assert_eq!(
            pattern.lanes[0][2..=6]
                .iter()
                .map(|cell| cell.velocity)
                .collect::<Vec<_>>(),
            [10, 35, 60, 85, 110]
        );
        assert_eq!(
            pattern.lanes[1][2..=6]
                .iter()
                .map(|cell| cell.velocity)
                .collect::<Vec<_>>(),
            [100, 80, 60, 40, 20]
        );
        assert!(!pattern.lanes[0][4].active);
        assert_eq!(pattern.lanes[2][4].velocity, 100);

        pattern.automation[2] = AutomationRow {
            z: 0.125,
            roll: -0.5,
            feedback: 0.75,
            byte_word: 42,
            byte_override: true,
        };
        pattern.automation[6] = AutomationRow {
            z: 0.625,
            roll: 0.75,
            feedback: 0.25,
            byte_word: 21,
            byte_override: false,
        };
        let endpoints = (pattern.automation[2], pattern.automation[6]);
        let before = pattern.automation[4];
        assert!(RampTarget::Z.apply(&mut pattern, rect));
        assert_eq!(pattern.automation[4], AutomationRow { z: 0.375, ..before });
        assert!(RampTarget::Roll.apply(&mut pattern, rect));
        assert!(RampTarget::Feedback.apply(&mut pattern, rect));
        assert_eq!(
            (pattern.automation[4].roll, pattern.automation[4].feedback),
            (0.125, 0.5)
        );
        assert_eq!(pattern.automation[4].byte_word, before.byte_word);
        assert_eq!((pattern.automation[2], pattern.automation[6]), endpoints);
    }

    #[test]
    fn scale_lock_uses_the_nearest_in_range_pitch_and_preserves_air() {
        let c_major = ScaleLock {
            root: 0,
            scale: Scale::Major,
        };
        let d_major = ScaleLock {
            root: 2,
            scale: Scale::Major,
        };
        assert_eq!(c_major.quantize(61), 60);
        assert_eq!(c_major.quantize(66), 65);
        assert_eq!(d_major.quantize(66), 66);
        assert_eq!(d_major.quantize(0), 1);
        assert_eq!(c_major.quantize(127), 127);
        let mut pattern = Pattern::default();
        pattern.lanes[0][0] = NoteCell {
            active: true,
            midi: 61,
            ..NoteCell::default()
        };
        pattern.lanes[0][1] = NoteCell {
            air: true,
            ..pattern.lanes[0][0]
        };
        pattern.lanes[0][2] = NoteCell {
            active: false,
            ..pattern.lanes[0][0]
        };
        assert!(c_major.apply(&mut pattern, BlockRect::from_corners((0, 0), (0, 2))));
        assert_eq!(pattern.lanes[0][0].midi, 60);
        assert_eq!(pattern.lanes[0][1].midi, 61);
        assert_eq!(pattern.lanes[0][2].midi, 61);
    }
}
