use eframe::egui;
use leviathan_core::{
    AutomationRow, FillCondition, NoteCell, SoundLock, MAX_NUDGE, MAX_RETRIG, NUM_LANES,
};
use leviathan_dsp::{LanePatch, MachineKind, MACHINE_SPECS};

use crate::param_ui;

/// A control cell is meaningful without an audio note. Its target and source
/// are chosen on the lane; values always remain in the named parameter's units.
pub fn draw_control_cell(
    ui: &mut egui::Ui,
    lane: usize,
    cell: &mut leviathan_core::control::ControlCell,
    choice: Option<&crate::control_ui::TargetChoice>,
) {
    use leviathan_core::control::ControlOp;
    let previous = cell.op;
    egui::ComboBox::from_id_salt(("control_cell_operation", lane))
        .selected_text(match cell.op {
            ControlOp::Empty => "Empty / hold", ControlOp::Set => "Set / hold",
            ControlOp::Ramp => "Ramp", ControlOp::Return => "Return to base",
            ControlOp::Trigger => "Trigger", ControlOp::Reset => "Reset",
        }).show_ui(ui, |ui| {
            ui.selectable_value(&mut cell.op, ControlOp::Empty, "Empty / hold");
            ui.add_enabled_ui(choice.is_some(), |ui| {
                ui.add_enabled_ui(choice.is_some_and(|choice| choice.scalar), |ui| {
                    ui.selectable_value(&mut cell.op, ControlOp::Set, "Set / hold");
                    ui.selectable_value(&mut cell.op, ControlOp::Ramp, "Ramp");
                    ui.selectable_value(&mut cell.op, ControlOp::Return, "Return to base");
                });
                if choice.is_some_and(|choice| choice.can_trigger) {
                    ui.selectable_value(&mut cell.op, ControlOp::Trigger, "Trigger");
                }
                if choice.is_some_and(|choice| choice.permits(ControlOp::Reset)) {
                    ui.selectable_value(&mut cell.op, ControlOp::Reset, "Reset");
                }
            });
        });
    if previous == ControlOp::Empty && matches!(cell.op, ControlOp::Set | ControlOp::Ramp) {
        if let Some(choice) = choice { cell.value = choice.base.clamp(choice.min, choice.max); }
    }
    if let Some(choice) = choice {
        if matches!(cell.op, ControlOp::Set | ControlOp::Ramp) {
            ui.add(egui::DragValue::new(&mut cell.value)
                .speed(((choice.max - choice.min) / 500.0).max(0.001))
                .range(choice.min..=choice.max).suffix(format!(" {}", choice.unit)));
        }
    }
    if cell.op == ControlOp::Ramp {
        ui.add(egui::DragValue::new(&mut cell.beats).speed(0.125).range(0.001..=256.0).suffix(" beats"));
    }
}

const ALL_FILLS: [(FillCondition, &str, &str); 3] = [
    (
        FillCondition::Always,
        "Always",
        "Trigger regardless of FILL state",
    ),
    (
        FillCondition::WhenFill,
        "FILL",
        "Trigger only while FILL is active",
    ),
    (
        FillCondition::WhenNoFill,
        "!FILL",
        "Mute step while FILL is active",
    ),
];

/// Returns `*` for sound-locked steps, `?` for conditional (`Prob` < 100 or `FILL`) steps, or `' '`.
#[inline]
pub fn step_marker(cell: &NoteCell) -> char {
    if cell.lock.mask != 0 || cell.lock.machine >= 0 || !cell.mix.is_empty() {
        '*'
    } else if cell.probability < 100 || cell.fill != FillCondition::Always {
        '?'
    } else {
        ' '
    }
}

pub fn draw_step(
    ui: &mut egui::Ui,
    lane: usize,
    row: usize,
    current_cell: NoteCell,
    lane_patch: &LanePatch,
    kit_curve: leviathan_dsp::otis_kit::VelocityCurve,
    native_fm: bool,
    grain_sampler: bool,
    perc_engine: crate::perc_ui::Engine,
) -> Option<NoteCell> {
    let mut edit_cell = current_cell;
    let mut cell_dirty = false;
    let eff_machine = MachineKind::from_patch_and_lock(lane_patch, &edit_cell.lock);
    let lane_accent = crate::ui_style::lane_color(lane);

    let step_title = format!(
        "Lane {} · Row {row:02X} · {}",
        lane.min(NUM_LANES - 1) + 1,
        eff_machine.short_name(),
    );
    crate::audio_widgets::section_card(ui, &step_title, lane_accent, |ui| {
        if edit_cell.lock.machine >= 0 {
            ui.label(
                egui::RichText::new(format!(
                    "Step machine override · Lane patch {}",
                    lane_patch.machine.short_name()
                ))
                .small()
                .color(crate::ui_style::ACCENT_AMBER),
            );
        }

        ui.horizontal_wrapped(|ui| {
            if ui.checkbox(&mut edit_cell.active, "On").changed() {
                cell_dirty = true;
            }
            if ui.checkbox(&mut edit_cell.air, "Air").changed() {
                cell_dirty = true;
            }
            ui.label(egui::RichText::new("MIDI").color(crate::ui_style::TEXT_MUTED));
            if ui
                .add(egui::DragValue::new(&mut edit_cell.midi).range(0..=127))
                .changed()
            {
                cell_dirty = true;
            }
            ui.label(egui::RichText::new("Vel").color(crate::ui_style::TEXT_MUTED));
            if ui
                .add(egui::DragValue::new(&mut edit_cell.velocity).range(0..=127))
                .changed()
            {
                cell_dirty = true;
            }
        });

        egui::Grid::new(("step_trig_grid", lane, row))
            .num_columns(2)
            .spacing([10.0, 4.0])
            .show(ui, |ui| {
                cell_dirty |= ui
                    .add(
                        egui::Slider::new(&mut edit_cell.probability, 0..=100)
                            .suffix("%")
                            .text("Prob"),
                    )
                    .on_hover_text("Deterministic lowbias32 trigger probability (0..=100%)")
                    .changed();
                cell_dirty |= ui
                    .add(egui::Slider::new(&mut edit_cell.gate_fraction, 0.0..=1.0).text("Gate"))
                    .on_hover_text("Gate length within each trigger interval")
                    .changed();
                ui.end_row();
                cell_dirty |= ui
                    .add(
                        egui::Slider::new(&mut edit_cell.micro_offset, -MAX_NUDGE..=MAX_NUDGE)
                            .suffix(" t")
                            .text("Nudge"),
                    )
                    .on_hover_text("Move this hit earlier or later. One row is 48 ticks.")
                    .changed();
                cell_dirty |= ui
                    .add(egui::Slider::new(&mut edit_cell.retrig, 1..=MAX_RETRIG).text("Retrig"))
                    .on_hover_text("Number of evenly spaced hits in this step")
                    .changed();
                ui.end_row();
            });

        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new("Fill").color(crate::ui_style::TEXT_MUTED));
            for (cond, label, tip) in ALL_FILLS {
                if ui
                    .selectable_label(edit_cell.fill == cond, label)
                    .on_hover_text(tip)
                    .clicked()
                    && edit_cell.fill != cond
                {
                    edit_cell.fill = cond;
                    cell_dirty = true;
                }
            }
            let has_lock = edit_cell.lock.machine >= 0 || edit_cell.lock.mask != 0 || !edit_cell.mix.is_empty();
            if ui
                .add_enabled(has_lock, egui::Button::new("Clear Locks"))
                .on_hover_text("Reset machine, parameter and mixer locks on this step")
                .clicked()
            {
                edit_cell.lock = SoundLock::default();
                edit_cell.mix = Default::default();
                cell_dirty = true;
            }
        });

        ui.collapsing("Mixer locks", |ui| {
            let controls = [
                ("Pan", &mut edit_cell.mix.pan, -1.0..=1.0),
                ("Delay send", &mut edit_cell.mix.delay_send, 0.0..=1.0),
                ("FX send", &mut edit_cell.mix.fx_send, 0.0..=1.0),
            ];
            for (label, value, range) in controls {
                ui.horizontal(|ui| {
                    let mut locked = value.is_some();
                    if ui.checkbox(&mut locked, label).changed() {
                        *value = locked.then_some(0.0);
                        cell_dirty = true;
                    }
                    if let Some(value) = value {
                        cell_dirty |= ui.add(egui::Slider::new(value, range)).changed();
                    }
                });
            }
        });
    });

    ui.add_space(4.0);
    let any_param_lock = edit_cell.lock.mask != 0 || edit_cell.lock.machine >= 0;
    crate::audio_widgets::section_card(
        ui,
        "Step Sound Locks",
        if any_param_lock {
            crate::ui_style::ACCENT_AMBER
        } else {
            crate::ui_style::ACCENT_CYAN
        },
        |ui| {
            let previous = edit_cell.lock.machine;
            let machine_label = if previous < 0 {
                "Inherit lane"
            } else {
                eff_machine.display_name()
            };
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Engine").color(crate::ui_style::TEXT_MUTED));
                egui::ComboBox::from_id_salt("step_machine")
                    .selected_text(machine_label)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut edit_cell.lock.machine, -1, "Inherit lane");
                        for spec in &MACHINE_SPECS {
                            ui.selectable_value(&mut edit_cell.lock.machine, i16::from(spec.id), spec.name);
                        }
                    });
            });
            cell_dirty |= previous != edit_cell.lock.machine;

            let spec = crate::perc_ui::macro_spec(
                MachineKind::from_patch_and_lock(lane_patch, &edit_cell.lock),
                perc_engine,
            );
            if spec.kind == MachineKind::OtisKit {
                cell_dirty |= ui
                    .push_id((lane, row), |ui| {
                        param_ui::draw_kit_velocity(ui, &mut edit_cell.velocity, kit_curve)
                    })
                    .inner;
            }
            if native_fm && spec.kind == MachineKind::FourOpFm {
                ui.label("Native OPM uses the lane's register patch. Legacy timbre locks are inactive; machine and mixer locks still work.");
                return;
            }
            let base_params = lane_patch.step_base_params(spec.kind);
            for (slot, &base) in base_params.iter().enumerate() {
                if grain_sampler && spec.kind == MachineKind::VarSampler && !(3..=5).contains(&slot) {
                    continue;
                }
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let mut locked = edit_cell.lock.has_param(slot);
                    let tip = if spec.kind == MachineKind::OtisTwin && slot == param_ui::MODE_GRIT_SLOT {
                        "Scan mode and grit share this step lock. Clear it to inherit both."
                    } else {
                        "Override this parameter on this step"
                    };
                    if ui
                        .checkbox(&mut locked, "")
                        .on_hover_text(tip)
                        .changed()
                    {
                        if locked {
                            edit_cell.lock.mask |= 1 << slot;
                            edit_cell.lock.values[slot] = base;
                        } else {
                            edit_cell.lock.mask &= !(1 << slot);
                        }
                        cell_dirty = true;
                    }
                    let mut value = if locked {
                        edit_cell.lock.values[slot]
                    } else {
                        base
                    };
                    if param_ui::draw_macro_styled(ui, &spec, slot, &mut value, Some(base), locked) {
                        edit_cell.lock.mask |= 1 << slot;
                        edit_cell.lock.values[slot] = value;
                        cell_dirty = true;
                    }
                });
            }
        },
    );
    cell_dirty.then_some(edit_cell)
}

pub fn draw_automation(
    ui: &mut egui::Ui,
    row: usize,
    current_auto: AutomationRow,
) -> Option<AutomationRow> {
    let mut edit_auto = current_auto;
    let mut auto_dirty = false;

    ui.heading(format!("Row {row:02X} automation"));
    if ui
        .add(egui::Slider::new(&mut edit_auto.z, 0.0..=1.0).text("Z Zoom"))
        .on_hover_text("Shader zoom CV (0..=10V normalized)")
        .changed()
    {
        auto_dirty = true;
    }
    if ui
        .add(egui::Slider::new(&mut edit_auto.roll, -1.0..=1.0).text("Roll"))
        .on_hover_text("Shader rotation CV (-5V..=+5V normalized)")
        .changed()
    {
        auto_dirty = true;
    }
    if ui
        .add(egui::Slider::new(&mut edit_auto.feedback, 0.0..=1.0).text("Feedback"))
        .on_hover_text("Ping-pong temporal decay CV (0..=10V normalized)")
        .changed()
    {
        auto_dirty = true;
    }

    let mut fixed_byte = edit_auto.fixed_byte().is_some();
    if ui
        .checkbox(&mut fixed_byte, "Fixed ByteBus word")
        .on_hover_text("Use the byte below, including 0x00. When off, use the live lane gate mask.")
        .changed()
    {
        edit_auto.byte_override = fixed_byte;
        if !fixed_byte {
            edit_auto.byte_word = 0;
        }
        auto_dirty = true;
    }
    ui.add_enabled_ui(fixed_byte, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label("Byte");
            if ui
                .add(egui::DragValue::new(&mut edit_auto.byte_word).range(0..=255))
                .changed()
            {
                edit_auto.byte_override = true;
                auto_dirty = true;
            }
            ui.monospace(format!("0x{:02X}", edit_auto.byte_word));
            for bit in 0..8u8 {
                let high = ((edit_auto.byte_word >> bit) & 1) != 0;
                if ui
                    .selectable_label(high, format!("{bit}"))
                    .on_hover_text(format!("Toggle ByteBus bit B{bit}"))
                    .clicked()
                {
                    edit_auto.byte_word ^= 1 << bit;
                    edit_auto.byte_override = true;
                    auto_dirty = true;
                }
            }
        });
    });

    auto_dirty.then_some(edit_auto)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_operation_menu_omits_visual_reset_but_retains_instrument_reset() {
        use leviathan_core::control::{ControlCell, ControlTarget};
        let catalog = crate::control_ui::TargetCatalog::new(
            &leviathan_dsp::patchbay::PatchGraph::default(), &crate::project::InstrumentSettings::default(),
            &[LanePatch::default(); leviathan_core::NUM_LANES], &leviathan_core::CvFrame::default());
        for (target, expect_reset) in [(ControlTarget::Visual { parameter: 1 }, false),
            (ControlTarget::Voice { lane: 0, parameter: 0 }, true)] {
            let ctx = egui::Context::default();
            let mut cell = ControlCell::default();
            let choice = catalog.choice(target).unwrap();
            let frame = |cell: &mut ControlCell, events| ctx.run(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 400.0))),
                events, ..Default::default()
            }, |ctx| { egui::CentralPanel::default().show(ctx, |ui| draw_control_cell(ui, 0, cell, Some(choice))); });
            let output = frame(&mut cell, Vec::new());
            let button = output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == "Empty / hold" => Some(text.visual_bounding_rect().center()),
                _ => None,
            }).expect("operation selector is visible");
            frame(&mut cell, vec![egui::Event::PointerMoved(button), egui::Event::PointerButton {
                pos: button, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE,
            }]);
            frame(&mut cell, vec![egui::Event::PointerButton {
                pos: button, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE,
            }]);
            let output = frame(&mut cell, Vec::new());
            let has_text = |label| output.shapes.iter().any(|shape| matches!(&shape.shape,
                egui::Shape::Text(text) if text.galley.text() == label));
            assert!(has_text("Return to base"), "operation popup must be open");
            assert_eq!(has_text("Reset"), expect_reset);
            assert_eq!(cell, ControlCell::default());
        }
    }

    #[test]
    fn step_marker_distinguishes_locks_and_conditions() {
        let mut cell = NoteCell::default();
        assert_eq!(step_marker(&cell), ' ');

        cell.probability = 65;
        assert_eq!(step_marker(&cell), '?');

        cell.probability = 100;
        cell.fill = FillCondition::WhenFill;
        assert_eq!(step_marker(&cell), '?');

        cell.lock.mask = 1;
        assert_eq!(step_marker(&cell), '*');
    }

    #[test]
    fn inspector_renders_headlessly_without_spurious_edits() {
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let cell = NoteCell {
                    midi: 1,
                    velocity: 0,
                    ..NoteCell::default()
                };
                assert!(draw_step(ui, 1, 4, cell, &LanePatch::default(), Default::default(), true, false, crate::perc_ui::Engine::Classic).is_none());
                let mut patch = LanePatch::for_machine(MachineKind::OtisTwin);
                patch.params[param_ui::MODE_GRIT_SLOT] = 0.28;
                let saved = patch;
                assert!(!crate::locks_ui::draw_lane_patch_inspector(ui, 2, &mut patch, false, true, false, crate::perc_ui::Engine::Classic));
                assert_eq!(patch, saved);
                assert!(draw_step(ui, 1, 4, cell, &patch, Default::default(), true, false, crate::perc_ui::Engine::Classic).is_none());
                let mut locked = cell;
                locked.lock.machine = MachineKind::OtisTwin as i16;
                locked.lock.mask = 1 << param_ui::MODE_GRIT_SLOT;
                locked.lock.values[param_ui::MODE_GRIT_SLOT] = 0.669_999_96;
                assert!(draw_step(ui, 2, 5, locked, &LanePatch::default(), Default::default(), true, false, crate::perc_ui::Engine::Classic).is_none());
                locked.lock.machine = MachineKind::OtisKit as i16;
                locked.velocity = 110;
                assert!(draw_step(ui, 2, 6, locked, &LanePatch::default(), Default::default(), true, false, crate::perc_ui::Engine::Classic).is_none());
                assert!(draw_automation(ui, 4, AutomationRow::default()).is_none());
            });
        });
    }
}
