use eframe::egui;
use leviathan_core::control::{
    ControlCell, ControlOp, ControlSource, ControlTarget, MAX_CONTROL_LANES,
};
use leviathan_core::{Pattern, NUM_LANES};
use leviathan_dsp::control::{
    INSERT_DEPTH, INSERT_MIX, INSERT_RATE, INSERT_TONE, MASTER_BEND_DECAY, MASTER_BEND_FEEDBACK,
    MASTER_BEND_FREEZE, MASTER_BEND_SHIFT, MASTER_DELAY_SEND, MASTER_SPACE_LEVEL, MIXER_DELAY_SEND, MIXER_FX_SEND,
    MIXER_LEVEL, MIXER_PAN, OPTICAL_GAIN, OPTICAL_SCAN_HZ, OPTICAL_SLIT_SPREAD, OPTICAL_SLIT_X,
    OPTICAL_THRESHOLD, OPTICAL_TONE_HZ, PERFORMANCE_MORPH, RETURN_CENTRE_X, RETURN_CENTRE_Y,
    RETURN_THRESHOLD_OFFSET, VOICE_MACRO_BASE,
};
use leviathan_dsp::LanePatch;
use leviathan_gpu::visual_control::VISUAL_PARAMETERS;

use crate::morph_ui::{describe_target, target_bounds};
use crate::editing_history::{self, Scope};
use crate::tracker_edit::{ControlEditOwner, EditHistory};
use crate::ui_style;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ControlGroup {
    #[default]
    Performance,
    VoiceMacro,
    Mixer,
    LaneInsert,
    Buses,
    Master,
    Optical,
    Visual,
}

impl ControlGroup {
    pub const ALL: [Self; 8] = [
        Self::Performance,
        Self::VoiceMacro,
        Self::Mixer,
        Self::LaneInsert,
        Self::Buses,
        Self::Master,
        Self::Optical,
        Self::Visual,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Performance => "Performance",
            Self::VoiceMacro => "Voice Macro",
            Self::Mixer => "Mixer",
            Self::LaneInsert => "Lane FX",
            Self::Buses => "Buses / returns",
            Self::Master => "Master / BEND",
            Self::Optical => "Optical A/V",
            Self::Visual => "Visual",
        }
    }

    pub fn uses_lane(self) -> bool {
        matches!(self, Self::VoiceMacro | Self::Mixer | Self::LaneInsert)
    }

    pub fn from_target(target: ControlTarget) -> (Self, usize, u16) {
        match target {
            ControlTarget::Performance { parameter } => (Self::Performance, 0, parameter),
            ControlTarget::Voice { lane, parameter } => {
                (Self::VoiceMacro, usize::from(lane).min(NUM_LANES - 1), parameter)
            }
            ControlTarget::Mixer { lane, parameter } => {
                (Self::Mixer, usize::from(lane).min(NUM_LANES - 1), parameter)
            }
            ControlTarget::LaneInsert { lane, parameter } => {
                (Self::LaneInsert, usize::from(lane).min(NUM_LANES - 1), parameter)
            }
            ControlTarget::Master { parameter } if leviathan_dsp::buses::parameter_index(parameter).is_some() =>
                (Self::Buses, 0, parameter),
            ControlTarget::Master { parameter } => (Self::Master, 0, parameter),
            ControlTarget::Optical { parameter } => (Self::Optical, 0, parameter),
            ControlTarget::Visual { parameter } => (Self::Visual, 0, parameter),
            ControlTarget::Patch { .. } | ControlTarget::None => {
                (Self::Performance, 0, PERFORMANCE_MORPH)
            }
        }
    }

    pub fn parameters(self) -> &'static [(u16, &'static str)] {
        match self {
            Self::Performance => &[(PERFORMANCE_MORPH, "Performance Morph (A↔B)")],
            Self::VoiceMacro => &[
                (VOICE_MACRO_BASE, "Macro 1"),
                (VOICE_MACRO_BASE + 1, "Macro 2"),
                (VOICE_MACRO_BASE + 2, "Macro 3"),
                (VOICE_MACRO_BASE + 3, "Macro 4"),
                (VOICE_MACRO_BASE + 4, "Macro 5"),
                (VOICE_MACRO_BASE + 5, "Macro 6"),
                (VOICE_MACRO_BASE + 6, "Macro 7"),
                (VOICE_MACRO_BASE + 7, "Macro 8"),
                (0, "Action Only (Trig/Reset)"),
            ],
            Self::Mixer => &[
                (MIXER_LEVEL, "Level"),
                (MIXER_PAN, "Pan"),
                (MIXER_DELAY_SEND, "Delay Send"),
                (MIXER_FX_SEND, "FX Send"),
                (0x850, "HPF frequency"),
                (0x851, "HPF gain"),
                (0x852, "Low shelf frequency"),
                (0x853, "Low shelf gain"),
                (0x854, "Peak 1 frequency"),
                (0x855, "Peak 1 gain"),
                (0x856, "Peak 2 frequency"),
                (0x857, "Peak 2 gain"),
                (0x858, "High shelf frequency"),
                (0x859, "High shelf gain"),
                (0x85A, "LPF frequency"),
                (0x85B, "LPF gain"),
                (0x860, "Drive input"),
                (0x861, "Drive mix"),
                (0x862, "Drive tone"),
            ],
            Self::LaneInsert => &[
                (INSERT_MIX, "Insert Mix"),
                (INSERT_RATE, "Insert Rate"),
                (INSERT_DEPTH, "Insert Depth"),
                (INSERT_TONE, "Insert Tone"),
            ],
            Self::Buses => &crate::mix_buses::TARGETS,
            Self::Master => &[
                (MASTER_DELAY_SEND, "Master Delay Send"),
                (MASTER_BEND_SHIFT, "BEND Shift"),
                (MASTER_BEND_FEEDBACK, "BEND Feedback"),
                (MASTER_BEND_DECAY, "BEND Decay"),
                (MASTER_BEND_FREEZE, "BEND Freeze"),
                (MASTER_SPACE_LEVEL, "BEND Space Level"),
                (0x850, "HPF frequency"),
                (0x851, "HPF gain"),
                (0x852, "Low shelf frequency"),
                (0x853, "Low shelf gain"),
                (0x854, "Peak 1 frequency"),
                (0x855, "Peak 1 gain"),
                (0x856, "Peak 2 frequency"),
                (0x857, "Peak 2 gain"),
                (0x858, "High shelf frequency"),
                (0x859, "High shelf gain"),
                (0x85A, "LPF frequency"),
                (0x85B, "LPF gain"),
                (0x860, "Drive input"),
                (0x861, "Drive mix"),
                (0x862, "Drive tone"),
                (0x870, "Echo drive input"),
                (0x871, "Echo drive mix"),
                (0x872, "Echo drive tone"),
            ],
            Self::Optical => &[
                (OPTICAL_GAIN, "Optical Gain"),
                (OPTICAL_SCAN_HZ, "Scan Rate (Hz)"),
                (OPTICAL_TONE_HZ, "Tone (Hz)"),
                (OPTICAL_SLIT_X, "Slit X"),
                (OPTICAL_SLIT_SPREAD, "Slit Spread"),
                (OPTICAL_THRESHOLD, "Threshold"),
                (RETURN_THRESHOLD_OFFSET, "Return · Threshold offset"),
                (RETURN_CENTRE_X, "Return · Centre X"),
                (RETURN_CENTRE_Y, "Return · Centre Y"),
            ],
            Self::Visual => &[
                (0, "Reset feedback"),
                (1, "Zoom (z_norm)"),
                (2, "Roll (×π rad)"),
                (3, "Feedback"),
                (4, "Gate 1"),
                (5, "Gate 2"),
                (6, "Gate 3"),
                (7, "Gate 4"),
                (8, "Pitch 1"),
                (9, "Pitch 2"),
                (10, "ByteMask (0..255)"),
            ],
        }
    }

    pub fn build_target(self, lane: usize, parameter: u16) -> ControlTarget {
        let lane = lane.min(NUM_LANES - 1) as u8;
        match self {
            Self::Performance => ControlTarget::Performance { parameter },
            Self::VoiceMacro => ControlTarget::Voice { lane, parameter },
            Self::Mixer => ControlTarget::Mixer { lane, parameter },
            Self::LaneInsert => ControlTarget::LaneInsert { lane, parameter },
            Self::Buses | Self::Master => ControlTarget::Master { parameter },
            Self::Optical => ControlTarget::Optical { parameter },
            Self::Visual => ControlTarget::Visual { parameter },
        }
    }
}

pub struct ControlLanesUiState {
    pub open: bool,
    pub selected_lane: usize,
}

impl Default for ControlLanesUiState {
    fn default() -> Self {
        Self {
            open: false,
            selected_lane: 0,
        }
    }
}

impl ControlLanesUiState {
    /// Compact toggle button for `workspace_bar`.
    pub fn draw_toolbar_button(&mut self, ui: &mut egui::Ui, pattern: &Pattern) {
        let active = pattern.controls.lanes.iter().filter(|l| l.enabled).count();
        let label = if active > 0 {
            format!("Controls ({active})")
        } else {
            "Controls".to_string()
        };
        if ui
            .selectable_label(self.open, label)
            .on_hover_text("Open Control Lanes editor (pattern automation for Morph, Voice, Mixer, FX, Optical & Visual)")
            .clicked()
        {
            self.open = !self.open;
        }
    }

    /// Floating Control Lanes Editor window. Returns `true` if `pattern` changed.
    pub fn draw_window(
        &mut self,
        ctx: &egui::Context,
        pattern_index: usize,
        pattern: &mut Pattern,
        history: &mut EditHistory,
        lane_patches: &[LanePatch; NUM_LANES],
    ) -> bool {
        if !self.open {
            return false;
        }
        let before = pattern.clone();
        let mut open = self.open;
        let mut changed = false;
        egui::Window::new(format!("Control Lanes — Pattern {pattern_index:02X}"))
            .id(egui::Id::new("control_lanes_editor_window"))
            .open(&mut open)
            .resizable(true)
            .default_width(580.0)
            .default_height(480.0)
            .show(ctx, |ui| {
                history.show_control_editor(ControlEditOwner::Floating);
                editing_history::mark_interaction(ui, Scope::Pattern);
                changed = self.draw_contents(ui, pattern, lane_patches);
            });
        self.open = open;
        // Compare actual data: assigning the same target or clearing empty
        // cells must neither create history nor publish an unchanged pattern.
        changed &= before.controls != pattern.controls;
        history.observe_control_edit(ControlEditOwner::Floating, before, pattern);
        if changed {
            editing_history::set_scope(ctx, Scope::Pattern);
        }
        changed
    }

    fn draw_contents(
        &mut self,
        ui: &mut egui::Ui,
        pattern: &mut Pattern,
        lane_patches: &[LanePatch; NUM_LANES],
    ) -> bool {
        let mut changed = false;
        self.selected_lane = self.selected_lane.min(MAX_CONTROL_LANES - 1);

        // 1. Lane selector strip (C1..C8)
        ui.horizontal_wrapped(|ui| {
            for i in 0..MAX_CONTROL_LANES {
                let cl = &pattern.controls.lanes[i];
                let steps = cl
                    .cells
                    .iter()
                    .take(pattern.length)
                    .filter(|c| c.op != ControlOp::Empty)
                    .count();
                let dot = if cl.enabled { "● " } else { "○ " };
                let label = if let Some(p) = cl.phrase {
                    format!("{dot}C{} ← P{:02X} C{}", i + 1, p.first.pattern, p.first.lane + 1)
                } else if steps > 0 {
                    format!("{dot}C{} ({steps})", i + 1)
                } else {
                    format!("{dot}C{}", i + 1)
                };
                let text = if cl.enabled {
                    egui::RichText::new(label).color(ui_style::ACCENT_CYAN)
                } else {
                    egui::RichText::new(label)
                };
                if ui.selectable_label(self.selected_lane == i, text).clicked() {
                    self.selected_lane = i;
                }
            }
        });

        ui.add_space(4.0);

        let sel = self.selected_lane;
        if pattern.controls.lanes[sel].phrase.is_some() {
            ui.label("Shared phrase. Select this column in the tracker to edit its link or make a local copy.");
            return false;
        }
        let current_target = pattern.controls.lanes[sel].target;
        let other_enabled_targets: Vec<ControlTarget> = pattern
            .controls
            .lanes
            .iter()
            .enumerate()
            .filter(|&(i, l)| i != sel && l.enabled && l.target != ControlTarget::None)
            .map(|(_, l)| l.target)
            .collect();

        // 2. Lane configuration card
        crate::audio_widgets::section_card(
            ui,
            &format!("Control Lane C{}", sel + 1),
            ui_style::ACCENT_CYAN,
            |ui| {
                let lane = &mut pattern.controls.lanes[sel];
                let duplicate = lane.target != ControlTarget::None
                    && other_enabled_targets.contains(&lane.target);

                ui.horizontal_wrapped(|ui| {
                    let can_enable = lane.target != ControlTarget::None && !duplicate;
                    ui.add_enabled_ui(can_enable || lane.enabled, |ui| {
                        if ui.checkbox(&mut lane.enabled, "Enabled").changed() {
                            if lane.enabled && !can_enable {
                                lane.enabled = false;
                            } else {
                                changed = true;
                            }
                        }
                    });
                    if duplicate {
                        ui.colored_label(
                            ui_style::ACCENT_RED,
                            "Duplicate target with another enabled lane",
                        );
                    }

                    ui.separator();
                    ui.label("Source:");
                    let src_label = match lane.source {
                        ControlSource::Rows => "Rows".to_string(),
                        ControlSource::Notes(n) => format!("Notes L{}", n + 1),
                    };
                    egui::ComboBox::from_id_salt("cl_source")
                        .width(86.0)
                        .selected_text(src_label)
                        .show_ui(ui, |ui| {
                            if ui
                                .selectable_value(&mut lane.source, ControlSource::Rows, "Rows")
                                .changed()
                            {
                                changed = true;
                            }
                            for n in 0..NUM_LANES {
                                if ui
                                    .selectable_value(
                                        &mut lane.source,
                                        ControlSource::Notes(n as u8),
                                        format!("Notes L{}", n + 1),
                                    )
                                    .changed()
                                {
                                    changed = true;
                                }
                            }
                        });
                });

                // Target selector (Group -> Lane -> Parameter)
                ui.horizontal_wrapped(|ui| {
                    ui.label("Target:");
                    if matches!(lane.target, ControlTarget::Patch { .. }) {
                        ui.strong(describe_target(lane.target, lane_patches));
                        if ui.small_button("Reset Target").clicked() {
                            lane.target = ControlTarget::None;
                            lane.enabled = false;
                            changed = true;
                        }
                    } else {
                        let (mut group, mut lane_idx, mut param) =
                            ControlGroup::from_target(lane.target);
                        let mut target_changed = false;

                        let group_text = if lane.target == ControlTarget::None {
                            "Unassigned"
                        } else {
                            group.label()
                        };
                        egui::ComboBox::from_id_salt("cl_target_group")
                            .width(115.0)
                            .selected_text(group_text)
                            .show_ui(ui, |ui| {
                                if ui
                                    .selectable_label(lane.target == ControlTarget::None, "Unassigned")
                                    .clicked()
                                {
                                    lane.target = ControlTarget::None;
                                    lane.enabled = false;
                                    changed = true;
                                }
                                for g in ControlGroup::ALL {
                                    if ui
                                        .selectable_label(
                                            lane.target != ControlTarget::None && group == g,
                                            g.label(),
                                        )
                                        .clicked()
                                    {
                                        group = g;
                                        param = g.parameters()[0].0;
                                        target_changed = true;
                                    }
                                }
                            });

                        if lane.target != ControlTarget::None || target_changed {
                            if group.uses_lane() {
                                egui::ComboBox::from_id_salt("cl_target_lane")
                                    .width(68.0)
                                    .selected_text(format!(
                                        "L{} {}",
                                        lane_idx + 1,
                                        lane_patches[lane_idx].machine.short_name()
                                    ))
                                    .show_ui(ui, |ui| {
                                        for l in 0..NUM_LANES {
                                            if ui
                                                .selectable_value(
                                                    &mut lane_idx,
                                                    l,
                                                    format!(
                                                        "L{} {}",
                                                        l + 1,
                                                        lane_patches[l].machine.short_name()
                                                    ),
                                                )
                                                .changed()
                                            {
                                                target_changed = true;
                                            }
                                        }
                                    });
                            }

                            let params = group.parameters();
                            if !params.iter().any(|(id, _)| *id == param) {
                                param = params[0].0;
                            }
                            let param_label = params
                                .iter()
                                .find(|(id, _)| *id == param)
                                .map(|(_, name)| *name)
                                .unwrap_or("Param");
                            egui::ComboBox::from_id_salt("cl_target_param")
                                .width(155.0)
                                .selected_text(param_label)
                                .show_ui(ui, |ui| {
                                    for &(id, name) in params {
                                        if ui.selectable_value(&mut param, id, name).changed() {
                                            target_changed = true;
                                        }
                                    }
                                });

                            if target_changed {
                                let next_target = group.build_target(lane_idx, param);
                                lane.target = next_target;
                                if other_enabled_targets.contains(&next_target) {
                                    lane.enabled = false;
                                } else {
                                    lane.enabled = true;
                                }
                                sanitize_cells_for_target(&mut lane.cells, next_target);
                                changed = true;
                            }
                        }
                    }
                });

                // Quick curve presets
                let is_scalar = target_is_scalar(lane.target);
                ui.horizontal_wrapped(|ui| {
                    ui.small("Quick curves:");
                    if ui
                        .add_enabled(is_scalar, egui::Button::new("0 → 1 Ramp").small())
                        .clicked()
                    {
                        apply_ramp_preset(lane, pattern.length, false);
                        changed = true;
                    }
                    if ui
                        .add_enabled(is_scalar, egui::Button::new("Triangle").small())
                        .clicked()
                    {
                        apply_ramp_preset(lane, pattern.length, true);
                        changed = true;
                    }
                    if ui.small_button("Clear Cells").clicked() {
                        lane.cells = [ControlCell::default(); leviathan_core::ROWS_PER_PATTERN];
                        changed = true;
                    }
                });
            },
        );

        ui.add_space(4.0);

        // 3. Per-row step editor (0..pattern.length)
        let lane = &mut pattern.controls.lanes[sel];
        let target = lane.target;
        let is_scalar = target_is_scalar(target);
        let is_visual = matches!(target, ControlTarget::Visual { .. });
        let (min_v, max_v, def_v) = control_bounds(target);

        egui::ScrollArea::vertical()
            .id_salt(("cl_rows_scroll", sel))
            .max_height(260.0)
            .show(ui, |ui| {
                for row in 0..pattern.length {
                    let cell = &mut lane.cells[row];
                    ui.horizontal(|ui| {
                        let row_color = if row % 4 == 0 {
                            ui_style::ACCENT_CYAN
                        } else {
                            ui_style::TEXT_MUTED
                        };
                        ui.colored_label(row_color, egui::RichText::new(format!("{row:02X}")).monospace());

                        egui::ComboBox::from_id_salt(("cl_op", sel, row))
                            .width(72.0)
                            .selected_text(op_label(cell.op))
                            .show_ui(ui, |ui| {
                                let ops: &[ControlOp] = if is_visual && !is_scalar {
                                    &[ControlOp::Empty, ControlOp::Reset]
                                } else if is_visual {
                                    &[ControlOp::Empty, ControlOp::Set, ControlOp::Ramp, ControlOp::Lfo, ControlOp::Return, ControlOp::Reset]
                                } else if is_scalar {
                                    &[
                                        ControlOp::Empty,
                                        ControlOp::Set,
                                        ControlOp::Ramp,
                                        ControlOp::Lfo,
                                        ControlOp::Return,
                                        ControlOp::Trigger,
                                        ControlOp::Reset,
                                    ]
                                } else {
                                    &[ControlOp::Empty, ControlOp::Trigger, ControlOp::Reset]
                                };
                                for &op in ops {
                                    if ui.selectable_value(&mut cell.op, op, op_label(op)).changed() {
                                        if matches!(op, ControlOp::Set | ControlOp::Ramp) {
                                            if !(min_v..=max_v).contains(&cell.value) {
                                                cell.value = def_v;
                                            }
                                        } else if op == ControlOp::Lfo {
                                            cell.centre = def_v;
                                            cell.clamp_values(min_v, max_v);
                                        }
                                        if op.uses_beats() && cell.beats <= 0.0 {
                                            cell.beats = 1.0;
                                        }
                                        changed = true;
                                    }
                                }
                            });

                        if cell.op.has_value() && is_scalar {
                            if cell.op == ControlOp::Lfo {
                                changed |= ui.push_id(row, |ui| crate::inspector_ui::draw_lfo_fields(ui, cell, min_v, max_v)).inner;
                            } else {
                                ui.scope(|ui| {
                                    ui.style_mut().spacing.slider_width = 140.0;
                                    if ui
                                        .add(
                                            egui::Slider::new(&mut cell.value, min_v..=max_v)
                                                .max_decimals(2),
                                        )
                                        .changed()
                                    {
                                        changed = true;
                                    }
                                });
                            }
                            if cell.op.uses_beats() {
                                ui.label("Beats");
                                if ui
                                    .add(
                                        egui::DragValue::new(&mut cell.beats)
                                            .range(0.001..=256.0)
                                            .speed(0.125)
                                            .max_decimals(2),
                                    )
                                    .changed()
                                {
                                    changed = true;
                                }
                            }
                        } else if cell.op != ControlOp::Empty {
                            ui.weak(match cell.op {
                                ControlOp::Return => "Return to live base",
                                ControlOp::Trigger => "One-sample trigger",
                                ControlOp::Reset => "Reset voice/target",
                                _ => "",
                            });
                        }
                    });
                }
            });

        let _ = current_target;
        changed
    }
}

fn op_label(op: ControlOp) -> &'static str {
    match op {
        ControlOp::Empty => "·",
        ControlOp::Set => "Set",
        ControlOp::Ramp => "Ramp",
        ControlOp::Lfo => "LFO",
        ControlOp::Return => "Return",
        ControlOp::Trigger => "Trig",
        ControlOp::Reset => "Reset",
    }
}

fn target_is_scalar(target: ControlTarget) -> bool {
    !matches!(
        target,
        ControlTarget::None
            | ControlTarget::Visual { parameter: 0 }
            | ControlTarget::Voice { parameter: 0, .. }
            | ControlTarget::Patch { parameter: 0, .. }
    )
}

fn control_bounds(target: ControlTarget) -> (f32, f32, f32) {
    if matches!(target, ControlTarget::Visual { .. }) {
        let id = target.parameter();
        if let Some(vp) = VISUAL_PARAMETERS.iter().find(|d| d.id == id) {
            return (vp.min, vp.max, 0.5 * (vp.min + vp.max));
        }
    }
    target_bounds(target)
}

fn sanitize_cells_for_target(
    cells: &mut [ControlCell; leviathan_core::ROWS_PER_PATTERN],
    target: ControlTarget,
) {
    let scalar = target_is_scalar(target);
    let visual = matches!(target, ControlTarget::Visual { .. });
    let (min_v, max_v, _) = control_bounds(target);
    for cell in cells.iter_mut() {
        if cell.op.has_value() {
            if !scalar {
                cell.op = ControlOp::Empty;
            } else {
                cell.clamp_values(min_v, max_v);
                if cell.op.uses_beats() && cell.beats <= 0.0 {
                    cell.beats = 1.0;
                }
            }
        } else if visual && cell.op == ControlOp::Trigger {
            cell.op = ControlOp::Empty;
        } else if !scalar && cell.op == ControlOp::Return {
            cell.op = ControlOp::Empty;
        }
    }
}

pub fn apply_ramp_preset(
    lane: &mut leviathan_core::control::ControlLane,
    length: usize,
    triangle: bool,
) {
    if !target_is_scalar(lane.target) || length == 0 {
        return;
    }
    let (min_v, max_v, _) = control_bounds(lane.target);
    lane.cells = [ControlCell::default(); leviathan_core::ROWS_PER_PATTERN];
    let total_beats = (length as f32 / 4.0).max(0.25);
    if triangle && length >= 4 {
        let half_row = length / 2;
        let half_beats = (half_row as f32 / 4.0).max(0.25);
        lane.cells[0] = ControlCell {
            op: ControlOp::Ramp,
            value: max_v,
            beats: half_beats,
            ..Default::default()
        };
        lane.cells[half_row] = ControlCell {
            op: ControlOp::Ramp,
            value: min_v,
            beats: (total_beats - half_beats).max(0.25),
            ..Default::default()
        };
    } else {
        lane.cells[0] = ControlCell {
            op: ControlOp::Set,
            value: min_v,
            beats: 1.0,
            ..Default::default()
        };
        let start = usize::from(length > 1);
        lane.cells[start] = ControlCell {
            op: ControlOp::Ramp,
            value: max_v,
            beats: ((length - start) as f32 / 4.0).max(0.25),
            ..Default::default()
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floating_editor_keeps_visual_reset_and_removes_only_incompatible_operations() {
        let mut pattern = Pattern::default();
        let lane = &mut pattern.controls.lanes[0];
        lane.enabled = true;
        lane.target = ControlTarget::Visual { parameter: 0 };
        for (cell, op) in lane.cells.iter_mut().zip([
            ControlOp::Reset, ControlOp::Set, ControlOp::Ramp, ControlOp::Lfo, ControlOp::Return, ControlOp::Trigger,
        ]) { cell.op = op; }
        sanitize_cells_for_target(&mut lane.cells, lane.target);
        assert_eq!(lane.cells[0].op, ControlOp::Reset);
        assert!(lane.cells[1..5].iter().all(|cell| cell.op == ControlOp::Empty));
        assert!(crate::project::validate_pattern(&pattern).is_ok());
        assert!(ControlGroup::Visual.parameters().iter().any(|&(id, _)| id == 0));
    }

    #[test]
    fn ramp_presets_produce_valid_patterns_for_morph_and_visual_targets() {
        let mut pat = Pattern::default();
        pat.length = 16;
        pat.controls.lanes[0].target = ControlTarget::Performance {
            parameter: PERFORMANCE_MORPH,
        };
        pat.controls.lanes[0].enabled = true;
        apply_ramp_preset(&mut pat.controls.lanes[0], pat.length, false);
        assert!(crate::project::validate_pattern(&pat).is_ok());

        pat.controls.lanes[1].target = ControlTarget::Visual { parameter: 3 };
        pat.controls.lanes[1].enabled = true;
        apply_ramp_preset(&mut pat.controls.lanes[1], pat.length, true);
        assert!(crate::project::validate_pattern(&pat).is_ok());

        // Switching a populated visual lane to an action-only target sanitizes scalar cells cleanly.
        pat.controls.lanes[1].target = ControlTarget::Voice { lane: 0, parameter: 0 };
        sanitize_cells_for_target(&mut pat.controls.lanes[1].cells, pat.controls.lanes[1].target);
        assert!(crate::project::validate_pattern(&pat).is_ok());
    }
}
