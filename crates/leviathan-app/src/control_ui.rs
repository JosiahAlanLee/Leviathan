//! Named score controls share the tracker rows while retaining their own cursor.
//! Editing changes the score, never the saved parameter base or live graph.
use eframe::egui;
use leviathan_core::control::{ControlCell, ControlLane, ControlOp, ControlSource, ControlTarget, MAX_CONTROL_LANES};
use leviathan_core::{CvFrame, Pattern, NUM_LANES, ROWS_PER_PATTERN};
use leviathan_dsp::{LanePatch, MachineKind};
use leviathan_dsp::control::{self, ParameterUpdate};
use leviathan_dsp::patchbay::{PatchGraph, MAX_PATCH_NODES};

use crate::tracker_edit::{clear_control_rows, ControlClipboard, ControlEditOwner, EditHistory};

#[derive(Clone)]
pub struct TargetChoice {
    pub target: ControlTarget,
    pub label: String,
    pub short_label: String,
    pub unit: &'static str,
    pub min: f32,
    pub max: f32,
    pub base: f32,
    pub on_trigger: bool,
    pub scalar: bool,
    pub can_trigger: bool,
}

pub struct TargetCatalog {
    pub choices: Vec<TargetChoice>,
    voicings: leviathan_dsp::cartridge::cathedral::Voicings,
}

impl TargetCatalog {
    pub fn new(graph: &PatchGraph, instruments: &crate::project::InstrumentSettings,
        voices: &[LanePatch; NUM_LANES], cv: &CvFrame) -> Self {
        let mut choices = Vec::new();
        choices.push(TargetChoice {
            target: ControlTarget::Visual { parameter: 0 }, label: "Visual · Reset feedback".into(),
            short_label: "Feedback reset".into(), unit: "", min: 0.0, max: 0.0, base: 0.0,
            on_trigger: false, scalar: false, can_trigger: false,
        });
        for descriptor in leviathan_gpu::visual_control::VISUAL_PARAMETERS {
            choices.push(TargetChoice {
                target: ControlTarget::Visual { parameter: descriptor.id },
                label: format!("Visual · {}", descriptor.label), short_label: descriptor.label.into(),
                unit: descriptor.unit, min: descriptor.min, max: descriptor.max,
                base: leviathan_gpu::visual_control::base_value(descriptor.id, cv).unwrap_or(descriptor.min),
                on_trigger: false,
                scalar: true, can_trigger: false,
            });
        }
        for node in &graph.nodes[..usize::from(graph.node_count).min(MAX_PATCH_NODES)] {
            let can_trigger = control::patch_supports_action(&node.module,
                leviathan_core::control::ControlAction::Trigger);
            choices.push(TargetChoice {
                target: ControlTarget::Patch { node: node.id, parameter: 0 },
                label: format!("{} #{} · {}", node.module.title(), node.id,
                    if can_trigger { "Trigger / reset" } else { "Reset" }),
                short_label: format!("#{} events", node.id), unit: "", min: 0.0, max: 0.0, base: 0.0,
                on_trigger: false, scalar: false,
                can_trigger,
            });
            for descriptor in control::PARAMETERS {
                if let Some(base) = control::patch_parameter_base(&node.module, descriptor.id) {
                    choices.push(TargetChoice {
                        target: ControlTarget::Patch { node: node.id, parameter: descriptor.id },
                        label: format!("{} #{} · {}", node.module.title(), node.id, descriptor.name),
                        short_label: format!("#{} {}", node.id, descriptor.name),
                        unit: descriptor.unit, min: descriptor.min, max: descriptor.max, base,
                        on_trigger: descriptor.update == ParameterUpdate::OnTrigger,
                        scalar: true, can_trigger,
                    });
                }
            }
        }
        for (lane, voice) in voices.iter().enumerate() {
            choices.push(TargetChoice {
                target: ControlTarget::Voice { lane: lane as u8, parameter: 0 },
                label: format!("Lane {} {} · Trigger / reset", lane + 1, voice.machine.short_name()),
                short_label: format!("L{} events", lane + 1), unit: "", min: 0.0, max: 0.0, base: 0.0,
                on_trigger: false, scalar: false, can_trigger: true,
            });
            for descriptor in control::PARAMETERS {
                let base = match voice.machine {
                    MachineKind::VarSampler => instruments.jungle.lane(lane)
                        .and_then(|settings| control::jungle_parameter_base(&settings, descriptor.id)),
                    MachineKind::ElectroPerc => control::perc_parameter_base(instruments.perc.lanes[lane].runtime(), descriptor.id),
                    MachineKind::Esq1Hybrid => control::esq1_parameter_base(&instruments.esq1.patch, instruments.esq1.performance, descriptor.id),
                    MachineKind::CzPhaseDist => control::cz_lane_parameter_base(&instruments.cz.extensions[lane].runtime(), descriptor.id),
                    MachineKind::FourOpFm if !instruments.opm.legacy(lane) => {
                        if instruments.opm.opz(lane) { control::opz_parameter_base(&instruments.opm.opz_patch(lane), descriptor.id) }
                        else { control::opm_parameter_base(&instruments.opm.patch(lane), descriptor.id) }
                    }
                    _ => None,
                };
                if let Some(base) = base {
                    choices.push(TargetChoice {
                        target: ControlTarget::Voice { lane: lane as u8, parameter: descriptor.id },
                        label: format!("Lane {} {} · {}", lane + 1, voice.machine.short_name(), descriptor.name),
                        short_label: format!("L{} {}", lane + 1, descriptor.name),
                        unit: descriptor.unit, min: descriptor.min, max: descriptor.max, base,
                        on_trigger: descriptor.update == ParameterUpdate::OnTrigger,
                        scalar: true, can_trigger: true,
                    });
                }
            }
        }
        Self { choices, voicings: graph.voicings }
    }

    /// Include the performance domains added after the original grid editor.
    /// Read authored bases here; effective score/morph telemetry is a different
    /// layer and must not be baked back into a newly authored Set cell.
    pub fn add_performance_targets(&mut self, live: &crate::morph_ui::LiveMorphSnapshot<'_>, morph: f32) {
        use crate::control_lanes_ui::ControlGroup;
        for group in ControlGroup::ALL {
            if group == ControlGroup::Visual { continue; }
            for lane in 0..if group.uses_lane() { NUM_LANES } else { 1 } {
                for &(parameter, name) in group.parameters() {
                    let target = group.build_target(lane, parameter);
                    if self.choice(target).is_some() { continue; }
                    let (min, max, _) = crate::morph_ui::target_bounds(target);
                    let base = if group == ControlGroup::Performance { morph } else { live.current_value(target) };
                    let descriptor = control::parameter_descriptor(parameter);
                    self.choices.push(TargetChoice {
                        target,
                        label: crate::morph_ui::describe_target(target, live.lane_patches),
                        short_label: if group.uses_lane() { format!("L{} {name}", lane + 1) } else { name.into() },
                        unit: descriptor.map_or("", |d| d.unit), min, max, base,
                        on_trigger: descriptor.is_some_and(|d| d.update == ParameterUpdate::OnTrigger),
                        scalar: parameter != 0,
                        can_trigger: group == ControlGroup::VoiceMacro,
                    });
                }
            }
        }
    }

    pub fn choice(&self, target: ControlTarget) -> Option<&TargetChoice> {
        self.choices.iter().find(|choice| choice.target == target)
    }

    pub fn label(&self, target: ControlTarget) -> String {
        self.choice(target).map_or_else(|| match target {
            ControlTarget::None => "Bind a target…".into(),
            ControlTarget::Patch { node, parameter } => format!("Missing module #{node} / parameter {parameter:04X}"),
            ControlTarget::Voice { lane, parameter } => format!("Unavailable lane {} / parameter {parameter:04X}", lane + 1),
            ControlTarget::Visual { parameter } => format!("Unavailable visual parameter {parameter}"),
            ControlTarget::Mixer { lane, parameter } => format!("Unavailable mixer lane {} / parameter {parameter:04X}", lane + 1),
            ControlTarget::LaneInsert { lane, parameter } => format!("Unavailable FX lane {} / parameter {parameter:04X}", lane + 1),
            ControlTarget::Master { parameter } => format!("Unavailable master parameter {parameter:04X}"),
            ControlTarget::Optical { parameter } => format!("Unavailable optical parameter {parameter:04X}"),
            ControlTarget::Performance { parameter } => format!("Unavailable performance parameter {parameter:04X}"),
        }, |choice| choice.label.clone())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ControlSelection {
    pub lane: usize,
    pub row: usize,
    pub anchor: usize,
}

impl ControlSelection {
    pub fn rows(self) -> (usize, usize) { (self.row.min(self.anchor), self.row.max(self.anchor)) }
}

#[derive(Default)]
pub struct ControlEditor {
    pub selection: Option<ControlSelection>,
    pub moved: bool,
    clipboard: Option<ControlClipboard>,
    status: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EditAction { Copy, Cut, Paste, Clear, Undo, Redo }

impl ControlEditor {
    pub fn select(&mut self, lane: usize, row: usize, extend: bool) {
        let anchor = self.selection.filter(|old| extend && old.lane == lane).map_or(row, |old| old.anchor);
        self.selection = Some(ControlSelection { lane: lane.min(MAX_CONTROL_LANES - 1), row: row.min(ROWS_PER_PATTERN - 1), anchor });
        self.moved = true;
    }

    pub fn clear_selection(&mut self) { self.selection = None; self.moved = false; }

    pub fn header(&mut self, ui: &mut egui::Ui, index: usize, lane: &ControlLane,
        catalog: &TargetCatalog, current_row: usize, width: f32, height: f32) {
        let choice = catalog.choice(lane.target);
        let missing = lane.target != ControlTarget::None && choice.is_none();
        let source = match lane.source { ControlSource::Rows => "ROWS".to_owned(), ControlSource::Notes(n) => format!("NOTE {}", n + 1) };
        let source = lane.phrase.map_or(source, |p| format!("P{:02X} C{}", p.first.pattern, p.first.lane + 1));
        let name = choice.map_or_else(|| if missing { "MISSING".into() } else { "Unbound".into() }, |choice| choice.short_label.clone());
        let text = format!("C{} {} · {source}", index + 1, if lane.enabled { "ON" } else { "OFF" });
        let color = if missing { crate::ui_style::ACCENT_AMBER } else { crate::ui_style::ACCENT_CYAN };
        let (rect, response) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::click());
        let selected = self.selection.is_some_and(|selection| selection.lane == index);
        let visuals = if selected { &ui.style().visuals.widgets.active } else if response.hovered() {
            &ui.style().visuals.widgets.hovered
        } else { &ui.style().visuals.widgets.inactive };
        ui.painter().rect_filled(rect, 3.0, visuals.bg_fill);
        ui.painter().rect_stroke(rect, 3.0, visuals.bg_stroke, egui::StrokeKind::Inside);
        let painter = ui.painter().with_clip_rect(rect.shrink(5.0).intersect(ui.clip_rect()));
        painter.text(egui::pos2(rect.left() + 7.0, rect.top() + 11.0), egui::Align2::LEFT_CENTER,
            text, egui::FontId::monospace(9.0), color);
        painter.text(egui::pos2(rect.left() + 7.0, rect.bottom() - 12.0), egui::Align2::LEFT_CENTER,
            name, egui::FontId::monospace(11.0), if lane.enabled { crate::ui_style::TEXT_PRIMARY } else { crate::ui_style::TEXT_MUTED });
        let response = response.on_hover_text(catalog.label(lane.target));
        if response.clicked() {
            crate::tracker_focus::acquire(ui.ctx());
            self.select(index, self.selection.map_or(current_row, |selection| selection.row), false);
        }
    }

    pub fn cell(&mut self, ui: &mut egui::Ui, lane: usize, row: usize, control: &ControlLane,
        catalog: &TargetCatalog, width: f32, height: f32) -> (egui::Response, Option<ControlCell>) {
        let cell = control.cells[row];
        let selected = self.selection.is_some_and(|selection| {
            let (first, last) = selection.rows(); selection.lane == lane && (first..=last).contains(&row)
        });
        let missing = control.target != ControlTarget::None && catalog.choice(control.target).is_none();
        let color = if missing { crate::ui_style::ACCENT_AMBER } else if !control.enabled || cell.op == ControlOp::Empty {
            crate::ui_style::TEXT_DIM
        } else { crate::ui_style::ACCENT_CYAN };
        let response = ui.add_sized([width, height], egui::SelectableLabel::new(selected,
            egui::RichText::new(cell_label(cell)).monospace().color(color)))
            .on_hover_text(format!("{} · row {row:02X}\n{}", catalog.label(control.target), source_help(control.source)));
        if response.clicked() {
            crate::tracker_focus::acquire(ui.ctx());
            self.select(lane, row, ui.input(|input| input.modifiers.shift));
        }
        let edit = if control.phrase.is_none() && response.double_clicked() && cell.op == ControlOp::Empty {
            catalog.choice(control.target).map(|choice| ControlCell {
                op: if choice.scalar { ControlOp::Set } else if choice.can_trigger { ControlOp::Trigger } else { ControlOp::Reset },
                value: choice.base.clamp(choice.min, choice.max),
                ..Default::default()
            })
        } else { None };
        (response, edit)
    }

    pub fn inspector(&mut self, ui: &mut egui::Ui, pattern: &mut Pattern,
        history: &mut EditHistory, catalog: &TargetCatalog) -> bool {
        let Some(selection) = self.selection else { return false; };
        history.show_control_editor(ControlEditOwner::Aligned);
        let index = selection.lane;
        let row = selection.row.min(pattern.length.saturating_sub(1));
        let original = pattern.controls.lanes[index];
        if original.phrase.is_some() { return false; }
        let mut lane = original;
        ui.group(|ui| {
            ui.horizontal_wrapped(|ui| {
                ui.strong(format!("CONTROL {} · ROW {row:02X}", index + 1));
                let occupied = pattern.controls.lanes.iter().enumerate().find(|(other, control)|
                    *other != index && control.enabled && control.target == lane.target);
                ui.add_enabled(lane.target != ControlTarget::None && occupied.is_none(), egui::Checkbox::new(&mut lane.enabled, "Enabled"));
                if let Some((other, _)) = occupied { ui.colored_label(crate::ui_style::ACCENT_AMBER, format!("Target is already enabled in C{}", other + 1)); }
                let previous_target = lane.target;
                egui::ComboBox::from_id_salt(("control_target", index)).width(310.0)
                    .selected_text(catalog.label(lane.target)).show_ui(ui, |ui| {
                        ui.selectable_value(&mut lane.target, ControlTarget::None, "Unbound");
                        for choice in &catalog.choices { ui.selectable_value(&mut lane.target, choice.target, &choice.label); }
                    });
                if lane.target != previous_target {
                    if catalog.choice(lane.target).is_some_and(|choice| lane.cells.iter().any(|cell|
                        (!choice.scalar && (cell.op.has_value() || cell.op == ControlOp::Return))
                        || (!choice.can_trigger && cell.op == ControlOp::Trigger))) {
                        self.status = "Target unchanged: clear incompatible scalar or Trigger cells before selecting this action-only target.".into();
                        lane.target = previous_target;
                    }
                    lane.enabled = lane.target != ControlTarget::None && !pattern.controls.lanes.iter().enumerate()
                        .any(|(other, control)| other != index && control.enabled && control.target == lane.target);
                    // Existing cells retain their authored values. Clamp to the
                    // newly selected parameter's domain only on explicit rebind.
                    if let Some(choice) = catalog.choice(lane.target) {
                        for cell in &mut lane.cells {
                            cell.clamp_values(choice.min, choice.max);
                        }
                    }
                }
                egui::ComboBox::from_id_salt(("control_source", index)).selected_text(match lane.source {
                    ControlSource::Rows => "Independent rows".into(), ControlSource::Notes(note) => format!("Note locks · lane {}", note + 1),
                }).show_ui(ui, |ui| {
                    ui.selectable_value(&mut lane.source, ControlSource::Rows, "Independent rows");
                    for note in 0..NUM_LANES { ui.selectable_value(&mut lane.source, ControlSource::Notes(note as u8), format!("Note locks · lane {}", note + 1)); }
                });
            });
            if lane.target != ControlTarget::None && catalog.choice(lane.target).is_none() {
                ui.colored_label(crate::ui_style::ACCENT_AMBER, "Missing target — this lane is retained but has no effect. Undo the module removal or explicitly choose a new target.");
            }
            ui.horizontal_wrapped(|ui| {
                let choice = catalog.choice(lane.target);
                let cell = &mut lane.cells[row];
                crate::inspector_ui::draw_control_cell(ui, index, cell, choice);
                if matches!(lane.target, ControlTarget::Patch {
                    parameter: leviathan_dsp::cartridge::cathedral::VOICING, ..
                }) && matches!(cell.op, ControlOp::Set | ControlOp::Ramp) {
                    egui::ComboBox::from_id_salt(("voicing", index))
                        .selected_text(format!("Slot {:.2}", cell.value))
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut cell.value, 0., "00  Manual");
                            for (i, chord) in catalog.voicings.iter().enumerate() {
                                ui.selectable_value(&mut cell.value, (i + 1) as f32,
                                    format!("{:02}  {chord:.2?}", i + 1));
                            }
                        });
                }
                if let Some(choice) = choice.filter(|choice| choice.scalar) {
                    let base_name = if matches!(lane.target, ControlTarget::Visual { .. }) { "Base from current row/CV" } else { "Saved base" };
                    ui.label(format!("{base_name}: {:.4} {}", choice.base, choice.unit));
                    if choice.on_trigger { ui.colored_label(crate::ui_style::ACCENT_AMBER, "Value takes effect at the next trigger"); }
                }
            });
            ui.small(source_help(lane.source));
            if !self.status.is_empty() { ui.small(&self.status); }
        });
        if lane == original { return false; }
        let before = pattern.clone();
        pattern.controls.lanes[index] = lane;
        history.observe_control_edit(ControlEditOwner::Aligned, before, pattern);
        crate::editing_history::set_scope(ui.ctx(), crate::editing_history::Scope::Pattern);
        true
    }

    pub fn toolbar(&mut self, ui: &mut egui::Ui, pattern: &mut Pattern, history: &mut EditHistory) -> bool {
        let Some(selection) = self.selection else { return false; };
        let (first, last) = selection.rows();
        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            if pattern.controls.lanes[selection.lane].phrase.is_some() {
                ui.small("Edit the source or make a local copy to edit rows.");
                if ui.button("Back to notes").clicked() { self.clear_selection(); }
                return;
            }
            ui.monospace(format!("C{} · {first:02X}–{last:02X}", selection.lane + 1));
            for (name, command) in [("Copy controls", EditAction::Copy), ("Cut controls", EditAction::Cut), ("Clear controls", EditAction::Clear)] {
                if ui.button(name).clicked() { action = Some(command); }
            }
            if ui.add_enabled(self.clipboard.is_some(), egui::Button::new("Paste controls")).clicked() { action = Some(EditAction::Paste); }
            if ui.button("Back to notes").clicked() { self.clear_selection(); }
        });
        action.is_some_and(|action| self.edit(ui.ctx(), action, pattern, history))
    }

    fn import_clipboard(&mut self, text: &str) -> bool {
        if let Some(clipboard) = ControlClipboard::from_text(text) {
            self.clipboard = Some(clipboard);
            true
        } else {
            self.status = "Clipboard text is not valid Leviathan control rows.".into();
            false
        }
    }

    fn edit(&mut self, ctx: &egui::Context, action: EditAction, pattern: &mut Pattern, history: &mut EditHistory) -> bool {
        let Some(selection) = self.selection else { return false; };
        let (first, last) = selection.rows();
        if pattern.controls.lanes[selection.lane].phrase.is_some() { return false; }
        match action {
            EditAction::Copy | EditAction::Cut => {
                self.clipboard = ControlClipboard::capture(pattern, selection.lane, first, last);
                if let Some(text) = self.clipboard.as_ref().and_then(ControlClipboard::to_text) {
                    ctx.copy_text(text);
                }
                self.status = format!("Copied control C{} rows {first:02X}–{last:02X} with its target binding", selection.lane + 1);
                matches!(action, EditAction::Cut) && history.edit(pattern, |pattern| clear_control_rows(pattern, selection.lane, first, last))
            }
            EditAction::Clear => history.edit(pattern, |pattern| clear_control_rows(pattern, selection.lane, first, last)),
            EditAction::Paste => {
                let Some(clipboard) = &self.clipboard else { return false; };
                let target = pattern.controls.lanes[selection.lane].target;
                if target != ControlTarget::None && target != clipboard.target {
                    self.status = "Paste retained: select a lane with the same named target, or an unbound control lane.".into();
                    return false;
                }
                history.edit(pattern, |pattern| clipboard.paste(pattern, selection.lane, selection.row))
            }
            EditAction::Undo | EditAction::Redo => false,
        }
    }
}

pub fn cell_label(cell: ControlCell) -> String {
    match cell.op {
        ControlOp::Empty => "···".into(),
        ControlOp::Set => format!("= {}", value_label(cell.value)),
        ControlOp::Ramp => format!("/ {} :{}", value_label(cell.value), value_label(cell.beats)),
        ControlOp::Lfo => format!("LFO {}", value_label(cell.beats)),
        ControlOp::Return => "BASE".into(),
        ControlOp::Trigger => "TRIG".into(),
        ControlOp::Reset => "RESET".into(),
    }
}

fn value_label(value: f32) -> String {
    if value.abs() >= 1000.0 { format!("{value:.0}") }
    else if value.abs() >= 10.0 { format!("{value:.1}") }
    else { format!("{value:.2}") }
}

fn source_help(source: ControlSource) -> &'static str {
    match source {
        ControlSource::Rows => "Independent row controls work without a note. Empty rows hold; BASE restores the authored base. Ramp duration and LFO period are in quarter-note beats.",
        ControlSource::Notes(_) => "Note locks follow accepted notes, including probability, FILL, nudges and retriggers. An empty lock restores the base unless an LFO is running.",
    }
}

impl crate::LeviathanApp {
    pub(super) fn handle_control_keys(&mut self, ctx: &egui::Context, pattern: usize) -> bool {
        let Some(mut selection) = self.control_editor.selection else { return false; };
        if !crate::tracker_focus::owns_keyboard(ctx) || ctx.memory(|memory| memory.any_popup_open()) { return false; }
        let mut actions = Vec::new();
        let mut navigation = Vec::new();
        let mut pasted_text = None;
        ctx.input_mut(|input| input.events.retain(|event| {
            let action = match event {
                egui::Event::Copy => Some(EditAction::Copy),
                egui::Event::Cut => Some(EditAction::Cut),
                egui::Event::Paste(text) => { pasted_text = Some(text.clone()); Some(EditAction::Paste) },
                egui::Event::Key { key, pressed: true, modifiers, .. } => {
                    if modifiers.command || modifiers.ctrl {
                        match key {
                            egui::Key::C => Some(EditAction::Copy), egui::Key::X => Some(EditAction::Cut), egui::Key::V => Some(EditAction::Paste),
                            egui::Key::Z if modifiers.shift => Some(EditAction::Redo), egui::Key::Z => Some(EditAction::Undo), egui::Key::Y => Some(EditAction::Redo), _ => None,
                        }
                    } else {
                        match key {
                            egui::Key::Delete | egui::Key::Backspace => Some(EditAction::Clear),
                            egui::Key::ArrowUp | egui::Key::ArrowDown | egui::Key::ArrowLeft | egui::Key::ArrowRight | egui::Key::Tab | egui::Key::Escape => {
                                navigation.push((*key, modifiers.shift)); return false;
                            }
                            _ => None,
                        }
                    }
                }
                _ => None,
            };
            if let Some(action) = action { actions.push(action); false } else { true }
        }));
        // Native integrations may deliver both a semantic clipboard event and
        // its key chord. Apply each command once, especially Cut and Undo.
        actions.dedup();
        if let Some(text) = pasted_text {
            if !self.control_editor.import_clipboard(&text) {
                actions.retain(|action| *action != EditAction::Paste);
            }
        }
        for (key, shift) in navigation {
            let length = self.patterns[pattern].length.max(1);
            match key {
                egui::Key::Escape => { self.control_editor.clear_selection(); return true; }
                egui::Key::ArrowUp => selection.row = selection.row.saturating_sub(1),
                egui::Key::ArrowDown => selection.row = (selection.row + 1).min(length - 1),
                egui::Key::ArrowLeft => selection.lane = selection.lane.saturating_sub(1),
                egui::Key::ArrowRight => selection.lane = (selection.lane + 1).min(MAX_CONTROL_LANES - 1),
                egui::Key::Tab => selection.lane = if shift { selection.lane.saturating_sub(1) } else { (selection.lane + 1).min(MAX_CONTROL_LANES - 1) },
                _ => {}
            }
            self.control_editor.select(selection.lane, selection.row, shift && matches!(key, egui::Key::ArrowUp | egui::Key::ArrowDown));
            self.cursor.row = selection.row;
        }
        let mut changed = false;
        for action in actions {
            match action {
                EditAction::Undo => self.step_history(pattern, false),
                EditAction::Redo => self.step_history(pattern, true),
                _ => changed |= self.control_editor.edit(ctx, action, &mut self.patterns[pattern], &mut self.histories[pattern]),
            }
        }
        if changed { self.push_full_pattern(pattern); }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cz_and_chorus_catalog_uses_authored_bases_and_hides_disabled_lane_extensions() {
        use leviathan_dsp::patchbay::PatchModule;
        let mut voices = leviathan_dsp::default_lane_patches();
        voices[0].machine = MachineKind::CzPhaseDist;
        voices[1].machine = MachineKind::CzPhaseDist;
        voices[2].machine = MachineKind::ElectroPerc;
        let mut instruments = crate::project::InstrumentSettings::default();
        instruments.cz.extensions[0].enabled = true;
        instruments.cz.extensions[0].tone_b_detune_cents = -12.5;
        instruments.cz.extensions[0].chorus.0.depth = 0.37;
        instruments.cz.extensions[0].macro_depth = 0.29;
        instruments.cz.extensions[2].enabled = true;
        let mut graph = PatchGraph::default();
        graph.node_count = 2;
        graph.nodes[0].id = 42;
        graph.nodes[0].module = PatchModule::Cz5000 {
            tone_a: Default::default(), tone_b: Default::default(),
            perf: leviathan_dsp::cz5000::Cz5000PerfRegs { tone_b_detune_cents: -7.5, ..Default::default() },
        };
        graph.nodes[1].id = 43;
        graph.nodes[1].module = PatchModule::Mn3209Chorus {
            params: leviathan_dsp::mn3209_chorus::Mn3209Params { noise_level: 0.003, ..Default::default() },
        };
        let catalog = TargetCatalog::new(&graph, &instruments, &voices, &CvFrame::default());
        for parameter in [0xC02, 0xC06, 0xC07, 0xC08, 0xC30, 0xC31] {
            let target = ControlTarget::Voice { lane: 0, parameter };
            assert!(catalog.choice(target).is_some());
            assert_eq!(catalog.choices.iter().filter(|choice| choice.target == target).count(), 1);
            for lane in [1, 2] {
                assert!(catalog.choice(ControlTarget::Voice { lane, parameter }).is_none(),
                    "disabled CZ extensions and other machines must not expose CZ controls");
            }
        }
        for (target, base) in [
            (ControlTarget::Voice { lane: 0, parameter: 0xC02 }, -12.5),
            (ControlTarget::Voice { lane: 0, parameter: 0xC06 }, 0.37),
            (ControlTarget::Voice { lane: 0, parameter: 0xC31 }, 0.29),
            (ControlTarget::Patch { node: 42, parameter: 0xC02 }, -7.5),
            (ControlTarget::Patch { node: 43, parameter: 0xD05 }, 0.003),
        ] {
            assert_eq!(catalog.choice(target).unwrap().base, base);
        }
        for parameter in [0, 0xD00, 0xD07, 0xDFF] {
            assert!(!catalog.choice(ControlTarget::Patch { node: 43, parameter }).unwrap().can_trigger);
        }
        assert!(catalog.choice(ControlTarget::Patch { node: 42, parameter: 0 }).unwrap().can_trigger);
        for parameter in [0xC04, 0xC05, 0xC0A] {
            assert!(catalog.choice(ControlTarget::Patch { node: 42, parameter }).unwrap().on_trigger);
        }
        for target in [
            ControlTarget::Voice { lane: 0, parameter: 0xC00 },
            ControlTarget::Voice { lane: 0, parameter: 0xCFF },
            ControlTarget::Patch { node: 42, parameter: 0xC30 },
            ControlTarget::Patch { node: 42, parameter: 0xD00 },
            ControlTarget::Patch { node: 43, parameter: 0xC06 },
        ] {
            assert!(catalog.choice(target).is_none());
        }
    }

    #[test]
    fn aligned_catalog_covers_current_domains_without_baking_effective_values() {
        use crate::control_lanes_ui::ControlGroup;
        let mut voices = leviathan_dsp::default_lane_patches();
        voices[4].params[2] = 0.31;
        let mut instruments = crate::project::InstrumentSettings::default();
        instruments.optical_reader.slit_x = 0.27;
        instruments.performance_morph.live_morph = 0.42;
        let mut catalog = TargetCatalog::new(&PatchGraph::default(), &instruments,
            &voices, &CvFrame::default());
        let mut buses = leviathan_dsp::buses::Settings::default();
        buses.strips[2].level = 0.38;
        buses.sends[3][1] = 0.81;
        buses.strips[5].balance = -0.4;
        buses.strips[6].shape.depth = 0.37;
        buses.strips[2].resonators.amount = 1.36;
        buses.strips[6].insert_mix = 0.42;
        let live = crate::morph_ui::LiveMorphSnapshot {
            buses: buses.automation(),
            lane_patches: &voices, lane_channels: crate::lane_mix::LaneMix::default().dsp_channels(),
            cz: &instruments.cz,
            lane_inserts: &instruments.lane_inserts, mixer_eq: instruments.mixer_eq, mixer_drive: instruments.mixer_drive, master_send: 0.13,
            space_level: instruments.echo.space_level,
            bender_params: Default::default(), optical: instruments.optical_reader,
            shader_return_centre: instruments.shader_bus.keying().centre_norm(),
            visual_z: 0.0, visual_roll: 0.0, visual_feedback: 0.0,
        };
        catalog.add_performance_targets(&live, instruments.performance_morph.live_morph);
        for group in ControlGroup::ALL {
            for lane in 0..if group.uses_lane() { NUM_LANES } else { 1 } {
                for &(parameter, _) in group.parameters() {
                    let target = group.build_target(lane, parameter);
                    assert_eq!(catalog.choices.iter().filter(|choice| choice.target == target).count(), 1,
                        "missing or duplicated target {target:?}");
                }
            }
        }
        for (target, expected) in [
            (ControlTarget::Voice { lane: 4, parameter: control::VOICE_MACRO_BASE + 2 }, 0.31),
            (ControlTarget::Optical { parameter: control::OPTICAL_SLIT_X }, 0.27),
            (ControlTarget::Master { parameter: control::MASTER_DELAY_SEND }, 0.13),
            (ControlTarget::Master { parameter: 0x8a8 }, 0.38),
            (ControlTarget::Master { parameter: 0x8af }, 0.81),
            (ControlTarget::Master { parameter: 0x8b3 }, -0.4),
            (ControlTarget::Master { parameter: 0x8c0 }, 0.37),
            (ControlTarget::Master { parameter: 0x8c3 }, 1.36),
            (ControlTarget::Master { parameter: 0x8ce }, 0.42),
            (ControlTarget::Performance { parameter: control::PERFORMANCE_MORPH }, 0.42),
        ] {
            assert_eq!(catalog.choice(target).unwrap().base, expected);
        }
    }

    #[test]
    fn floating_gesture_and_aligned_grid_cut_share_one_ordered_undo_history() {
        let ctx = egui::Context::default();
        let mut pattern = Pattern::default();
        let mut history = EditHistory::default();
        let mut bpm = 120.0;
        let mut editor = ControlEditor::default();
        editor.select(0, 0, false);
        for value in [0.2, 0.4, 0.7] {
            let before = pattern.clone();
            let lane = &mut pattern.controls.lanes[0];
            lane.target = ControlTarget::Visual { parameter: 1 };
            lane.enabled = true;
            lane.cells[0] = ControlCell { op: ControlOp::Set, value, ..Default::default() };
            history.observe_control_edit(ControlEditOwner::Floating, before, &pattern);
        }
        let authored = pattern.controls;
        assert!(editor.edit(&ctx, EditAction::Cut, &mut pattern, &mut history));
        assert_eq!(history.undo_len(), 2);
        assert!(history.undo(&mut pattern, &mut bpm));
        assert_eq!(pattern.controls, authored);
        assert!(history.undo(&mut pattern, &mut bpm));
        assert!(pattern.controls.is_empty());
        assert!(history.redo(&mut pattern, &mut bpm));
        assert_eq!(pattern.controls, authored);
        assert!(history.redo(&mut pattern, &mut bpm));
        assert_eq!(pattern.controls.lanes[0].cells[0], ControlCell::default());
        assert_eq!(history.undo_len(), 2);
    }

    #[test]
    fn missing_target_is_named_without_rebinding_or_erasing_cells() {
        let catalog = TargetCatalog { choices: Vec::new(), voicings: Default::default() };
        let target = ControlTarget::Patch { node: 37, parameter: 0x105 };
        assert!(catalog.label(target).contains("Missing module #37"));
        let mut pattern = Pattern::default();
        pattern.controls.lanes[0].target = target;
        pattern.controls.lanes[0].enabled = true;
        pattern.controls.lanes[0].cells[3] = ControlCell { op: ControlOp::Ramp, value: 0.8, beats: 4.0, ..Default::default() };
        let before = pattern.controls;
        let mut editor = ControlEditor::default();
        editor.select(0, 3, false);
        let mut history = EditHistory::default();
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                assert!(!editor.inspector(ui, &mut pattern, &mut history, &catalog));
            });
        });
        assert_eq!(pattern.controls, before);
    }

    #[test]
    fn row_selection_extends_only_inside_one_control_lane() {
        let mut editor = ControlEditor::default();
        editor.select(2, 10, false);
        editor.select(2, 14, true);
        assert_eq!(editor.selection.unwrap().rows(), (10, 14));
        editor.select(3, 7, true);
        assert_eq!(editor.selection.unwrap().rows(), (7, 7));
    }

    #[test]
    fn control_actions_remain_legible_without_audio_notes() {
        assert_eq!(cell_label(ControlCell { op: ControlOp::Trigger, ..Default::default() }), "TRIG");
        assert_eq!(cell_label(ControlCell { op: ControlOp::Return, ..Default::default() }), "BASE");
        assert!(cell_label(ControlCell { op: ControlOp::Ramp, value: 0.8, beats: 4.0, ..Default::default() }).contains(":4.00"));
    }

    #[test]
    fn control_copy_and_cut_publish_native_clipboard_payloads() {
        for action in [EditAction::Copy, EditAction::Cut] {
            let ctx = egui::Context::default();
            let mut pattern = Pattern::default();
            pattern.controls.lanes[0].target = ControlTarget::Visual { parameter: 1 };
            pattern.controls.lanes[0].enabled = true;
            pattern.controls.lanes[0].cells[0] = ControlCell { op: ControlOp::Ramp, value: 0.72, beats: 6.0, ..Default::default() };
            let source = pattern.controls.lanes[0].cells[0];
            let notes = pattern.lanes;
            let mut editor = ControlEditor::default();
            editor.select(0, 0, false);
            let mut history = EditHistory::default();
            let output = ctx.run(egui::RawInput::default(), |ctx| {
                assert_eq!(editor.edit(ctx, action, &mut pattern, &mut history), action == EditAction::Cut);
            });
            let text = output.platform_output.commands.into_iter().find_map(|command| {
                if let egui::OutputCommand::CopyText(text) = command { Some(text) } else { None }
            }).expect("Copy publishes real text for native Paste events");
            let mut receiver = ControlEditor::default();
            receiver.select(0, 4, false);
            assert!(receiver.import_clipboard(&text));
            assert!(receiver.edit(&ctx, EditAction::Paste, &mut pattern, &mut history));
            assert_eq!(pattern.controls.lanes[0].cells[4], source);
            assert_eq!(pattern.lanes, notes);
            let before = pattern.controls;
            assert!(!receiver.import_clipboard("a project filename"));
            assert_eq!(pattern.controls, before);
        }
    }
}
