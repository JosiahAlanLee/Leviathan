use eframe::egui::{self, Key, Modifiers};
use leviathan_core::{NoteCell, Pattern, NUM_LANES, ROWS_PER_PATTERN};

use crate::lane_mix::{LaneMix, LaneMixAction};
use crate::tracker_edit::{
    clear_rect, transpose_rect, BlockClipboard, BlockRect, EditHistory, EuclideanFill, RampTarget,
    ScaleLock,
};

const CMD_ONLY: Modifiers = Modifiers {
    alt: false,
    ctrl: false,
    shift: false,
    mac_cmd: false,
    command: true,
};

const CMD_SHIFT: Modifiers = Modifiers {
    alt: false,
    ctrl: false,
    shift: true,
    mac_cmd: false,
    command: true,
};

const CTRL_ONLY: Modifiers = Modifiers {
    alt: false,
    ctrl: true,
    shift: false,
    mac_cmd: false,
    command: false,
};

const CTRL_SHIFT: Modifiers = Modifiers {
    alt: false,
    ctrl: true,
    shift: true,
    mac_cmd: false,
    command: false,
};

pub fn apply_lane_mix_shortcuts(ctx: &egui::Context, mix: &mut LaneMix) {
    const DIGITS: [Key; NUM_LANES] = [
        Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8,
    ];
    ctx.input_mut(|input| {
        input.events.retain(|event| {
            let egui::Event::Key {
                key, physical_key, pressed: true, repeat, modifiers,
            } = event
            else {
                return true;
            };
            if !modifiers.alt || modifiers.ctrl || modifiers.command || modifiers.mac_cmd {
                return true;
            }
            let action = if !modifiers.shift
                && (*key == Key::Num0 || *physical_key == Some(Key::Num0))
            {
                LaneMixAction::Clear
            } else if let Some(lane) = DIGITS
                .iter()
                .position(|&digit| digit == *key)
                .or_else(|| DIGITS.iter().position(|&digit| Some(digit) == *physical_key))
            {
                if modifiers.shift {
                    LaneMixAction::Solo(lane)
                } else {
                    LaneMixAction::Mute(lane)
                }
            } else {
                return true;
            };
            if !*repeat {
                mix.apply(action);
            }
            false
        });
    });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubColumn {
    Note,
    Velocity,
}

impl SubColumn {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Note => "NOTE",
            Self::Velocity => "VEL",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct CellUpdate {
    pub lane: usize,
    pub row: usize,
    pub cell: NoteCell,
}

#[derive(Clone, Debug)]
pub enum PatternSync {
    None,
    Single(CellUpdate),
    NoteEntry(CellUpdate),
    FullPattern,
    Undo,
    Redo,
}

#[derive(Clone, Copy)]
pub enum GeneratorAction {
    Euclidean(EuclideanFill),
    Ramp,
    Quantize,
}

#[derive(Clone, Debug)]
pub struct TrackerCursor {
    pub lane: usize,
    pub row: usize,
    pub column: SubColumn,
    pub base_octave: i32,
    pub edit_step: usize,
    pub vel_high_nibble: bool,
    pub moved_this_frame: bool,
    pub anchor: Option<(usize, usize)>,
    pub clipboard: Option<BlockClipboard>,
    pub ramp_target: RampTarget,
    pub scale_lock: ScaleLock,
    pub last_edit_msg: String,
}

impl Default for TrackerCursor {
    fn default() -> Self {
        Self {
            lane: 0,
            row: 0,
            column: SubColumn::Note,
            base_octave: 4,
            edit_step: 1,
            vel_high_nibble: true,
            moved_this_frame: false,
            anchor: None,
            clipboard: None,
            ramp_target: RampTarget::default(),
            scale_lock: ScaleLock::default(),
            last_edit_msg: "Ready".to_string(),
        }
    }
}

const PIANO_BINDINGS: [(Key, i32); 29] = [
    (Key::Z, 0),
    (Key::S, 1),
    (Key::X, 2),
    (Key::D, 3),
    (Key::C, 4),
    (Key::V, 5),
    (Key::G, 6),
    (Key::B, 7),
    (Key::H, 8),
    (Key::N, 9),
    (Key::J, 10),
    (Key::M, 11),
    (Key::Comma, 12),
    (Key::L, 13),
    (Key::Period, 14),
    (Key::Semicolon, 15),
    (Key::Slash, 16),
    (Key::Q, 12),
    (Key::Num2, 13),
    (Key::W, 14),
    (Key::Num3, 15),
    (Key::E, 16),
    (Key::R, 17),
    (Key::Num5, 18),
    (Key::T, 19),
    (Key::Num6, 20),
    (Key::Y, 21),
    (Key::Num7, 22),
    (Key::U, 23),
];

const UPPER_EXT_BINDINGS: [(Key, i32); 5] = [
    (Key::I, 24),
    (Key::Num9, 25),
    (Key::O, 26),
    (Key::Num0, 27),
    (Key::P, 28),
];

const HEX_BINDINGS: [(Key, u8); 16] = [
    (Key::Num0, 0x0),
    (Key::Num1, 0x1),
    (Key::Num2, 0x2),
    (Key::Num3, 0x3),
    (Key::Num4, 0x4),
    (Key::Num5, 0x5),
    (Key::Num6, 0x6),
    (Key::Num7, 0x7),
    (Key::Num8, 0x8),
    (Key::Num9, 0x9),
    (Key::A, 0xA),
    (Key::B, 0xB),
    (Key::C, 0xC),
    (Key::D, 0xD),
    (Key::E, 0xE),
    (Key::F, 0xF),
];

pub fn midi_for_piano_key(key: Key, base_octave: i32) -> Option<u8> {
    for &(k, semi) in PIANO_BINDINGS.iter().chain(UPPER_EXT_BINDINGS.iter()) {
        if k == key {
            let midi = ((base_octave + 1) * 12 + semi).clamp(12, 108);
            return Some(midi as u8);
        }
    }
    None
}

#[cfg(test)]
pub fn hex_key_to_nibble(key: Key) -> Option<u8> {
    for &(k, nib) in &HEX_BINDINGS {
        if k == key {
            return Some(nib);
        }
    }
    None
}

pub fn apply_hex_nibble(current_vel: u8, nib: u8, high_nibble: &mut bool) -> (u8, bool) {
    if *high_nibble {
        let merged = ((nib << 4) | (current_vel & 0x0F)).clamp(1, 127);
        *high_nibble = false;
        (merged, false)
    } else {
        let merged = ((current_vel & 0xF0) | (nib & 0x0F)).clamp(1, 127);
        *high_nibble = true;
        (merged, true)
    }
}

fn consume_cmd(i: &mut egui::InputState, shift: bool, key: Key) -> bool {
    if shift {
        i.consume_key(CMD_SHIFT, key) || i.consume_key(CTRL_SHIFT, key)
    } else {
        i.consume_key(CMD_ONLY, key) || i.consume_key(CTRL_ONLY, key)
    }
}

impl TrackerCursor {
    /// Keep both ends of a selection valid after changing patterns or shortening one.
    pub fn clamp_to_pattern(&mut self, pattern_length: usize) {
        let last_row = pattern_length.clamp(1, ROWS_PER_PATTERN) - 1;
        let before = (self.lane, self.row, self.anchor);
        self.lane = self.lane.min(NUM_LANES - 1);
        self.row = self.row.min(last_row);
        self.anchor = self.anchor.map(|(lane, row)| (lane.min(NUM_LANES - 1), row.min(last_row)));
        if before != (self.lane, self.row, self.anchor) {
            self.vel_high_nibble = true;
            self.moved_this_frame = true;
        }
    }

    pub fn select(&mut self, lane: usize, row: usize, col: SubColumn, extend_block: bool) {
        if extend_block {
            if self.anchor.is_none() {
                self.anchor = Some((self.lane, self.row));
            }
        } else {
            self.anchor = None;
        }
        self.lane = lane.min(NUM_LANES - 1);
        self.row = row.min(ROWS_PER_PATTERN - 1);
        self.column = col;
        self.vel_high_nibble = true;
    }

    pub fn active_rect(&self) -> BlockRect {
        match self.anchor {
            Some(a) => BlockRect::from_corners(a, (self.lane, self.row)),
            None => BlockRect::single(self.lane, self.row),
        }
    }

    pub fn copy_selection(&mut self, pattern: &Pattern) -> Option<String> {
        self.clamp_to_pattern(pattern.length);
        let rect = self.active_rect();
        let (w, h) = rect.dimensions();
        let clipboard = BlockClipboard::capture(pattern, rect);
        let text = clipboard.to_text()?;
        self.clipboard = Some(clipboard);
        self.last_edit_msg = format!("Copied {w}x{h} block");
        Some(text)
    }

    pub fn cut_selection(&mut self, pattern: &mut Pattern, history: &mut EditHistory) -> Option<String> {
        let text = self.copy_selection(pattern)?;
        let rect = self.active_rect();
        let (w, h) = rect.dimensions();
        history.record_before_edit(pattern);
        clear_rect(pattern, rect, true);
        self.last_edit_msg = format!("Cut {w}x{h} block");
        Some(text)
    }

    pub fn paste_selection(&mut self, pattern: &mut Pattern, history: &mut EditHistory) -> bool {
        self.clamp_to_pattern(pattern.length);
        let Some(clip) = self.clipboard.as_ref() else {
            self.last_edit_msg = "Clipboard empty".to_string();
            return false;
        };
        let width = clip.width_lanes.min(NUM_LANES - self.lane);
        let height = clip.height_rows.min(pattern.length.min(ROWS_PER_PATTERN).saturating_sub(self.row));
        if width == 0 || height == 0 {
            return false;
        }
        history.record_before_edit(pattern);
        clip.paste(pattern, self.lane, self.row);
        self.last_edit_msg = format!("Pasted {width}x{height} block");
        true
    }

    pub fn transpose_selection(
        &mut self,
        pattern: &mut Pattern,
        history: &mut EditHistory,
        semitones: i32,
    ) -> bool {
        self.clamp_to_pattern(pattern.length);
        let rect = self.active_rect();
        history.record_before_edit(pattern);
        let n = transpose_rect(pattern, rect, semitones);
        self.last_edit_msg = format!("Transposed {n} note(s) by {semitones:+} st");
        n > 0
    }

    pub fn generate(
        &mut self,
        pattern: &mut Pattern,
        history: &mut EditHistory,
        action: GeneratorAction,
    ) -> bool {
        self.clamp_to_pattern(pattern.length);
        let rect = self.active_rect();
        let changed = history.edit(pattern, |edited| match action {
            GeneratorAction::Euclidean(fill) => fill.apply(edited, rect),
            GeneratorAction::Ramp => self.ramp_target.apply(edited, rect),
            GeneratorAction::Quantize => self.scale_lock.apply(edited, rect),
        });
        self.last_edit_msg = if changed {
            match action {
                GeneratorAction::Euclidean(_) => "Filled Euclidean rhythm".to_string(),
                GeneratorAction::Ramp => format!("Interpolated {}", self.ramp_target.label()),
                GeneratorAction::Quantize => "Quantized pitches".to_string(),
            }
        } else if matches!(action, GeneratorAction::Ramp) && rect.max_row - rect.min_row < 2 {
            "Select at least three rows to interpolate".to_string()
        } else {
            "Selection already matches".to_string()
        };
        changed
    }

    fn ensure_anchor(&mut self) {
        if self.anchor.is_none() {
            self.anchor = Some((self.lane, self.row));
        }
    }

    fn advance_row(&mut self, pattern_length: usize) {
        self.anchor = None;
        self.row = (self.row + self.edit_step) % pattern_length.clamp(1, ROWS_PER_PATTERN);
        self.vel_high_nibble = true;
        self.moved_this_frame = true;
    }

    pub fn enter_note(
        &mut self,
        pattern: &mut Pattern,
        history: &mut EditHistory,
        midi: u8,
        velocity: Option<u8>,
    ) -> CellUpdate {
        self.clamp_to_pattern(pattern.length);
        history.record_before_edit(pattern);
        let (lane, row) = (self.lane, self.row);
        let cell = &mut pattern.lanes[lane][row];
        cell.active = true;
        cell.air = false;
        cell.midi = self.scale_lock.quantize(midi);
        cell.velocity = velocity.unwrap_or(if cell.velocity == 0 { 100 } else { cell.velocity });
        let update = CellUpdate {
            lane,
            row,
            cell: *cell,
        };
        self.advance_row(pattern.length);
        update
    }

    pub fn handle_input(
        &mut self,
        ctx: &egui::Context,
        pattern: &mut Pattern,
        history: &mut EditHistory,
    ) -> PatternSync {
        self.moved_this_frame = false;
        self.clamp_to_pattern(pattern.length);
        if !crate::tracker_focus::owns_keyboard(ctx) {
            return PatternSync::None;
        }

        let mut sync = PatternSync::None;
        let mut copied_text = None;
        let length = pattern.length.clamp(1, ROWS_PER_PATTERN);

        ctx.input_mut(|i| {
            let mut ev_copy = false;
            let mut ev_cut = false;
            let mut pasted_text = None;
            i.events.retain(|ev| match ev {
                egui::Event::Copy => {
                    ev_copy = true;
                    false
                }
                egui::Event::Cut => {
                    ev_cut = true;
                    false
                }
                egui::Event::Paste(text) => {
                    pasted_text = Some(text.clone());
                    false
                }
                _ => true,
            });

            // 1. Undo / Redo / Select-All / Clipboard / Transpose shortcuts (most-specific first)
            if consume_cmd(i, true, Key::Z) || consume_cmd(i, false, Key::Y) {
                sync = PatternSync::Redo;
                return;
            }
            if consume_cmd(i, false, Key::Z) {
                sync = PatternSync::Undo;
                return;
            }
            if consume_cmd(i, false, Key::I) {
                if self.generate(pattern, history, GeneratorAction::Ramp) {
                    sync = PatternSync::FullPattern;
                }
                return;
            }
            if ev_copy || consume_cmd(i, false, Key::C) {
                copied_text = self.copy_selection(pattern);
                return;
            }
            if ev_cut || consume_cmd(i, false, Key::X) {
                copied_text = self.cut_selection(pattern, history);
                if copied_text.is_some() {
                    sync = PatternSync::FullPattern;
                }
                return;
            }
            if let Some(text) = pasted_text {
                if let Some(clipboard) = BlockClipboard::from_text(&text) {
                    self.clipboard = Some(clipboard);
                    if self.paste_selection(pattern, history) {
                        sync = PatternSync::FullPattern;
                    }
                } else {
                    self.last_edit_msg = "Clipboard text is not a valid Leviathan tracker block".into();
                }
                return;
            }
            if consume_cmd(i, false, Key::V) {
                if self.paste_selection(pattern, history) {
                    sync = PatternSync::FullPattern;
                }
                return;
            }
            if consume_cmd(i, false, Key::A) {
                let r = self.active_rect();
                if self.anchor.is_some()
                    && r.min_row == 0 && r.max_row == length - 1 && r.min_lane == r.max_lane
                {
                    self.anchor = Some((0, 0));
                    self.lane = NUM_LANES - 1;
                    self.row = length - 1;
                    self.last_edit_msg = format!("Selected all {NUM_LANES} lanes");
                } else {
                    self.anchor = Some((self.lane, 0));
                    self.row = length - 1;
                    self.last_edit_msg = format!("Selected lane {}", self.lane);
                }
                self.moved_this_frame = true;
                return;
            }
            if consume_cmd(i, true, Key::ArrowUp) {
                self.transpose_selection(pattern, history, 12);
                sync = PatternSync::FullPattern;
                return;
            }
            if consume_cmd(i, true, Key::ArrowDown) {
                self.transpose_selection(pattern, history, -12);
                sync = PatternSync::FullPattern;
                return;
            }
            if consume_cmd(i, false, Key::ArrowUp) {
                self.transpose_selection(pattern, history, 1);
                sync = PatternSync::FullPattern;
                return;
            }
            if consume_cmd(i, false, Key::ArrowDown) {
                self.transpose_selection(pattern, history, -1);
                sync = PatternSync::FullPattern;
                return;
            }

            // 2. Shift + Navigation -> Rectangular Block Selection
            if i.consume_key(Modifiers::SHIFT, Key::ArrowUp) {
                self.ensure_anchor();
                self.row = self.row.saturating_sub(1);
                self.vel_high_nibble = true;
                self.moved_this_frame = true;
                return;
            }
            if i.consume_key(Modifiers::SHIFT, Key::ArrowDown) {
                self.ensure_anchor();
                self.row = (self.row + 1).min(length - 1);
                self.vel_high_nibble = true;
                self.moved_this_frame = true;
                return;
            }
            if i.consume_key(Modifiers::SHIFT, Key::ArrowLeft) {
                self.ensure_anchor();
                self.lane = self.lane.saturating_sub(1);
                self.vel_high_nibble = true;
                self.moved_this_frame = true;
                return;
            }
            if i.consume_key(Modifiers::SHIFT, Key::ArrowRight) {
                self.ensure_anchor();
                self.lane = (self.lane + 1).min(NUM_LANES - 1);
                self.vel_high_nibble = true;
                self.moved_this_frame = true;
                return;
            }
            if i.consume_key(Modifiers::SHIFT, Key::PageUp) {
                self.ensure_anchor();
                self.row = self.row.saturating_sub(16);
                self.moved_this_frame = true;
                return;
            }
            if i.consume_key(Modifiers::SHIFT, Key::PageDown) {
                self.ensure_anchor();
                self.row = (self.row + 16).min(length - 1);
                self.moved_this_frame = true;
                return;
            }
            if i.consume_key(Modifiers::SHIFT, Key::Home) {
                self.ensure_anchor();
                self.row = 0;
                self.moved_this_frame = true;
                return;
            }
            if i.consume_key(Modifiers::SHIFT, Key::End) {
                self.ensure_anchor();
                self.row = length - 1;
                self.moved_this_frame = true;
                return;
            }

            // 3. Octave & Edit-Step hotkeys
            if i.consume_key(Modifiers::NONE, Key::Escape) {
                self.anchor = None;
                return;
            }
            if i.consume_key(Modifiers::NONE, Key::Minus) {
                self.base_octave = (self.base_octave - 1).clamp(1, 6);
            }
            if i.consume_key(Modifiers::NONE, Key::Equals) {
                self.base_octave = (self.base_octave + 1).clamp(1, 6);
            }
            if i.consume_key(Modifiers::NONE, Key::OpenBracket) {
                self.edit_step = self.edit_step.saturating_sub(1);
            }
            if i.consume_key(Modifiers::NONE, Key::CloseBracket) {
                self.edit_step = (self.edit_step + 1).min(16);
            }

            // 4. Plain Cursor Navigation (clears block anchor)
            if i.consume_key(Modifiers::NONE, Key::ArrowUp) {
                self.anchor = None;
                self.row = (self.row + length - 1) % length;
                self.vel_high_nibble = true;
                self.moved_this_frame = true;
            }
            if i.consume_key(Modifiers::NONE, Key::ArrowDown) {
                self.anchor = None;
                self.row = (self.row + 1) % length;
                self.vel_high_nibble = true;
                self.moved_this_frame = true;
            }
            if i.consume_key(Modifiers::NONE, Key::PageUp) {
                self.anchor = None;
                self.row = self.row.saturating_sub(16);
                self.vel_high_nibble = true;
                self.moved_this_frame = true;
            }
            if i.consume_key(Modifiers::NONE, Key::PageDown) {
                self.anchor = None;
                self.row = (self.row + 16).min(length - 1);
                self.vel_high_nibble = true;
                self.moved_this_frame = true;
            }
            if i.consume_key(Modifiers::NONE, Key::Home) {
                self.anchor = None;
                self.row = 0;
                self.vel_high_nibble = true;
                self.moved_this_frame = true;
            }
            if i.consume_key(Modifiers::NONE, Key::End) {
                self.anchor = None;
                self.row = length - 1;
                self.vel_high_nibble = true;
                self.moved_this_frame = true;
            }
            if i.consume_key(Modifiers::NONE, Key::ArrowLeft) {
                self.anchor = None;
                match self.column {
                    SubColumn::Velocity => self.column = SubColumn::Note,
                    SubColumn::Note => {
                        self.lane = (self.lane + NUM_LANES - 1) % NUM_LANES;
                        self.column = SubColumn::Velocity;
                    }
                }
                self.vel_high_nibble = true;
                self.moved_this_frame = true;
            }
            if i.consume_key(Modifiers::NONE, Key::ArrowRight) {
                self.anchor = None;
                match self.column {
                    SubColumn::Note => self.column = SubColumn::Velocity,
                    SubColumn::Velocity => {
                        self.lane = (self.lane + 1) % NUM_LANES;
                        self.column = SubColumn::Note;
                    }
                }
                self.vel_high_nibble = true;
                self.moved_this_frame = true;
            }
            if i.consume_key(Modifiers::SHIFT, Key::Tab) {
                self.anchor = None;
                self.lane = (self.lane + NUM_LANES - 1) % NUM_LANES;
                self.vel_high_nibble = true;
                self.moved_this_frame = true;
            } else if i.consume_key(Modifiers::NONE, Key::Tab) {
                self.anchor = None;
                self.lane = (self.lane + 1) % NUM_LANES;
                self.vel_high_nibble = true;
                self.moved_this_frame = true;
            }

            // 5. Delete / Backspace / Enter / Backtick
            if i.consume_key(Modifiers::SHIFT, Key::Delete) {
                let rect = self.active_rect();
                history.record_before_edit(pattern);
                clear_rect(pattern, rect, true);
                if rect.is_multi_cell() {
                    self.last_edit_msg = "Cleared block + locks".to_string();
                    sync = PatternSync::FullPattern;
                } else {
                    let cell = pattern.lanes[self.lane][self.row];
                    sync = PatternSync::Single(CellUpdate {
                        lane: self.lane,
                        row: self.row,
                        cell,
                    });
                    self.advance_row(pattern.length);
                }
                return;
            }
            if i.consume_key(Modifiers::NONE, Key::Delete) {
                let rect = self.active_rect();
                history.record_before_edit(pattern);
                if rect.is_multi_cell() {
                    clear_rect(pattern, rect, false);
                    self.last_edit_msg = "Cleared selected block".to_string();
                    sync = PatternSync::FullPattern;
                } else {
                    let cell = &mut pattern.lanes[self.lane][self.row];
                    match self.column {
                        SubColumn::Note => {
                            cell.active = false;
                            cell.air = false;
                        }
                        SubColumn::Velocity => {
                            cell.velocity = 100;
                        }
                    }
                    sync = PatternSync::Single(CellUpdate {
                        lane: self.lane,
                        row: self.row,
                        cell: *cell,
                    });
                    self.advance_row(pattern.length);
                }
                return;
            }
            if i.consume_key(Modifiers::NONE, Key::Backspace) {
                history.record_before_edit(pattern);
                self.anchor = None;
                self.row = (self.row + length - 1) % length;
                let cell = &mut pattern.lanes[self.lane][self.row];
                cell.active = false;
                cell.air = false;
                sync = PatternSync::Single(CellUpdate {
                    lane: self.lane,
                    row: self.row,
                    cell: *cell,
                });
                self.vel_high_nibble = true;
                self.moved_this_frame = true;
                return;
            }
            if i.consume_key(Modifiers::NONE, Key::Enter) {
                history.record_before_edit(pattern);
                let cell = &mut pattern.lanes[self.lane][self.row];
                cell.active = !cell.active;
                sync = PatternSync::Single(CellUpdate {
                    lane: self.lane,
                    row: self.row,
                    cell: *cell,
                });
                return;
            }
            if i.consume_key(Modifiers::NONE, Key::Backtick) {
                history.record_before_edit(pattern);
                let l = self.lane;
                let r = self.row;
                let cell = &mut pattern.lanes[l][r];
                cell.active = true;
                cell.air = true;
                sync = PatternSync::Single(CellUpdate {
                    lane: l,
                    row: r,
                    cell: *cell,
                });
                self.advance_row(pattern.length);
                return;
            }

            // 6. Piano Note Entry vs. Hex Velocity Entry (only when Ctrl/Cmd/Alt are NOT held)
            if i.modifiers.command || i.modifiers.ctrl || i.modifiers.alt {
                return;
            }

            match self.column {
                SubColumn::Note => {
                    for &(k, _) in PIANO_BINDINGS.iter().chain(UPPER_EXT_BINDINGS.iter()) {
                        if i.consume_key(Modifiers::NONE, k) {
                            if let Some(midi) = midi_for_piano_key(k, self.base_octave) {
                                sync = PatternSync::NoteEntry(
                                    self.enter_note(pattern, history, midi, None),
                                );
                            }
                            break;
                        }
                    }
                }
                SubColumn::Velocity => {
                    for &(k, nib) in &HEX_BINDINGS {
                        if i.consume_key(Modifiers::NONE, k) {
                            if self.vel_high_nibble {
                                history.record_before_edit(pattern);
                            }
                            let l = self.lane;
                            let r = self.row;
                            let cell = &mut pattern.lanes[l][r];
                            let (vel, step_done) =
                                apply_hex_nibble(cell.velocity, nib, &mut self.vel_high_nibble);
                            cell.velocity = vel;
                            cell.active = true;
                            sync = PatternSync::Single(CellUpdate {
                                lane: l,
                                row: r,
                                cell: *cell,
                            });
                            if step_done {
                                self.advance_row(pattern.length);
                            }
                            break;
                        }
                    }
                }
            }
        });

        if let Some(text) = copied_text {
            ctx.copy_text(text);
        }
        sync
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(key: Key, modifiers: Modifiers) -> egui::Event {
        egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }
    }

    fn input(
        cursor: &mut TrackerCursor,
        pattern: &mut Pattern,
        history: &mut EditHistory,
        events: Vec<egui::Event>,
    ) -> (PatternSync, egui::FullOutput) {
        let ctx = egui::Context::default();
        let mut sync = PatternSync::None;
        let output = ctx.run(egui::RawInput { events, ..Default::default() }, |ctx| {
            sync = cursor.handle_input(ctx, pattern, history);
        });
        (sync, output)
    }

    fn published_text(output: egui::FullOutput) -> String {
        output.platform_output.commands.into_iter().find_map(|command| match command {
            egui::OutputCommand::CopyText(text) => Some(text),
            _ => None,
        }).expect("copy/cut publishes actual OS clipboard data")
    }

    #[test]
    fn tab_crosses_both_upper_lanes_and_the_number_shortcuts_mute_and_solo_them() {
        let mut pattern = Pattern::default();
        let mut cursor = TrackerCursor { lane: 5, ..TrackerCursor::default() };
        let mut history = EditHistory::default();
        for (modifiers, lane) in [(Modifiers::NONE, 6), (Modifiers::NONE, 7),
            (Modifiers::NONE, 0), (Modifiers::SHIFT, 7)] {
            input(&mut cursor, &mut pattern, &mut history, vec![key(Key::Tab, modifiers)]);
            assert_eq!(cursor.lane, lane);
        }

        let mut mix = LaneMix::default();
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput {
            events: vec![key(Key::Num7, Modifiers::ALT), key(Key::Num8, Modifiers::ALT | Modifiers::SHIFT)],
            ..Default::default()
        }, |ctx| apply_lane_mix_shortcuts(ctx, &mut mix));
        assert_eq!(mix.mute_mask, 1 << 6);
        assert_eq!(mix.solo_mask, 1 << 7);
    }

    #[test]
    fn eight_step_four_notes_wrap_inside_a_32_row_pattern() {
        let mut pattern = Pattern { length: 32, ..Pattern::default() };
        pattern.lanes[0][32].midi = 99;
        let hidden = pattern.lanes[0][32..].to_vec();
        let mut cursor = TrackerCursor { edit_step: 4, ..TrackerCursor::default() };
        let mut history = EditHistory::default();
        for row in (0..32).step_by(4) {
            let (sync, _) = input(&mut cursor, &mut pattern, &mut history, vec![key(Key::Z, Modifiers::NONE)]);
            assert!(matches!(sync, PatternSync::NoteEntry(update) if update.row == row));
        }
        assert_eq!(cursor.row, 0);
        assert_eq!(&pattern.lanes[0][32..], hidden.as_slice());
        assert_eq!(history.undo_len(), 8);
    }

    #[test]
    fn shortened_pattern_navigation_selection_and_shrink_stay_in_bounds() {
        for length in [1, 7, 16, 32, 64] {
            let mut pattern = Pattern { length, ..Pattern::default() };
            let mut cursor = TrackerCursor::default();
            let mut history = EditHistory::default();
            input(&mut cursor, &mut pattern, &mut history, vec![key(Key::ArrowUp, Modifiers::NONE)]);
            assert_eq!(cursor.row, length - 1);
            input(&mut cursor, &mut pattern, &mut history, vec![key(Key::ArrowDown, Modifiers::NONE)]);
            assert_eq!(cursor.row, 0);
            input(&mut cursor, &mut pattern, &mut history, vec![key(Key::PageDown, Modifiers::NONE)]);
            assert_eq!(cursor.row, 16.min(length - 1));
            input(&mut cursor, &mut pattern, &mut history, vec![key(Key::End, Modifiers::SHIFT)]);
            assert_eq!(cursor.row, length - 1);
            input(&mut cursor, &mut pattern, &mut history, vec![key(Key::ArrowDown, Modifiers::SHIFT)]);
            assert_eq!(cursor.row, length - 1);

            cursor.anchor = None;
            input(&mut cursor, &mut pattern, &mut history, vec![key(Key::A, CTRL_ONLY)]);
            assert_eq!(cursor.active_rect().dimensions(), (1, length));
            input(&mut cursor, &mut pattern, &mut history, vec![key(Key::A, CTRL_ONLY)]);
            assert_eq!(cursor.active_rect().dimensions(), (NUM_LANES, length));
            let copied = cursor.copy_selection(&pattern).unwrap();
            assert_eq!(BlockClipboard::from_text(&copied).unwrap().height_rows, length);
        }

        let mut cursor = TrackerCursor { lane: 2, row: 63, anchor: Some((0, 50)), ..TrackerCursor::default() };
        cursor.clamp_to_pattern(16);
        assert_eq!((cursor.row, cursor.anchor), (15, Some((0, 15))));
        assert!(cursor.moved_this_frame);
    }

    #[test]
    fn shortened_pattern_edit_modes_never_touch_inactive_rows() {
        for events in [
            vec![key(Key::Delete, Modifiers::NONE)],
            vec![key(Key::Delete, Modifiers::SHIFT)],
            vec![key(Key::Backtick, Modifiers::NONE)],
        ] {
            let mut pattern = Pattern { length: 7, ..Pattern::default() };
            pattern.lanes[0][7].active = true;
            let hidden = pattern.lanes[0][7..].to_vec();
            let mut cursor = TrackerCursor { row: 6, edit_step: 4, ..TrackerCursor::default() };
            let mut history = EditHistory::default();
            input(&mut cursor, &mut pattern, &mut history, events);
            assert_eq!(cursor.row, 3);
            assert_eq!(&pattern.lanes[0][7..], hidden.as_slice());
        }
        let mut pattern = Pattern { length: 7, ..Pattern::default() };
        pattern.lanes[0][63].active = true;
        let mut cursor = TrackerCursor::default();
        let mut history = EditHistory::default();
        let (sync, _) = input(&mut cursor, &mut pattern, &mut history, vec![key(Key::Backspace, Modifiers::NONE)]);
        assert!(matches!(sync, PatternSync::Single(update) if update.row == 6));
        assert!(pattern.lanes[0][63].active);

        cursor.column = SubColumn::Velocity;
        input(&mut cursor, &mut pattern, &mut history, vec![key(Key::Num6, Modifiers::NONE)]);
        input(&mut cursor, &mut pattern, &mut history, vec![key(Key::Num4, Modifiers::NONE)]);
        assert_eq!(cursor.row, 0);
    }

    #[test]
    fn copy_and_cut_publish_data_that_native_paste_events_can_restore() {
        for event in [egui::Event::Copy, egui::Event::Cut] {
            let cut = matches!(event, egui::Event::Cut);
            let mut pattern = Pattern { length: 8, ..Pattern::default() };
            pattern.lanes[0][0] = NoteCell {
                active: true, midi: 47, velocity: 111, micro_offset: -13, retrig: 3,
                ..NoteCell::default()
            };
            pattern.lanes[0][8].active = true;
            let original = pattern.lanes[0];
            let mut cursor = TrackerCursor { row: 7, anchor: Some((0, 0)), ..TrackerCursor::default() };
            let mut history = EditHistory::default();
            let (_, output) = input(&mut cursor, &mut pattern, &mut history, vec![event]);
            let text = published_text(output);
            assert!(!text.is_empty());
            assert_eq!(pattern.lanes[0][0].active, !cut);
            assert!(pattern.lanes[0][8].active);
            assert_eq!(history.undo_len(), usize::from(cut));

            // Paste into a fresh cursor: the OS payload must suffice without the private copy.
            let mut target = Pattern { length: 4, ..Pattern::default() };
            target.lanes[0][4].midi = 101;
            let mut receiver = TrackerCursor::default();
            let mut target_history = EditHistory::default();
            let (sync, _) = input(&mut receiver, &mut target, &mut target_history, vec![egui::Event::Paste(text)]);
            assert!(matches!(sync, PatternSync::FullPattern));
            assert_eq!(&target.lanes[0][..4], &original[..4]);
            assert_eq!(target.lanes[0][4].midi, 101);
            assert_eq!(receiver.last_edit_msg, "Pasted 1x4 block");
            assert_eq!(target_history.undo_len(), 1);
        }
    }

    #[test]
    fn unrelated_clipboard_text_does_not_paste_a_stale_internal_block() {
        let mut pattern = Pattern::default();
        pattern.lanes[0][0].active = true;
        let mut cursor = TrackerCursor::default();
        cursor.copy_selection(&pattern).unwrap();
        cursor.row = 1;
        let before = pattern.lanes;
        let mut history = EditHistory::default();
        let (sync, _) = input(&mut cursor, &mut pattern, &mut history, vec![egui::Event::Paste("a project filename".into())]);
        assert!(matches!(sync, PatternSync::None));
        assert_eq!(pattern.lanes, before);
        assert_eq!(history.undo_len(), 0);
        assert!(cursor.paste_selection(&mut pattern, &mut history));
        assert!(pattern.lanes[0][1].active);
    }

    #[test]
    fn piano_keys_map_two_octaves_accurately() {
        assert_eq!(midi_for_piano_key(Key::Z, 4), Some(60));
        assert_eq!(midi_for_piano_key(Key::S, 4), Some(61));
        assert_eq!(midi_for_piano_key(Key::M, 4), Some(71));
        assert_eq!(midi_for_piano_key(Key::Q, 4), Some(72));
        assert_eq!(midi_for_piano_key(Key::Num5, 4), Some(78));
        assert_eq!(midi_for_piano_key(Key::I, 4), Some(84));
    }

    #[test]
    fn hex_velocity_nibbles_merge_and_clamp_to_midi_max() {
        let mut hi = true;
        let (v1, done1) = apply_hex_nibble(0x64, 0x05, &mut hi);
        assert_eq!(v1, 0x54);
        assert!(!done1);

        let (v2, done2) = apply_hex_nibble(v1, 0x0C, &mut hi);
        assert_eq!(v2, 0x5C);
        assert!(done2);

        let (v_max, _) = apply_hex_nibble(0x7F, 0x0F, &mut hi);
        assert_eq!(v_max, 127);
        assert_eq!(hex_key_to_nibble(Key::F), Some(15));
    }
}
