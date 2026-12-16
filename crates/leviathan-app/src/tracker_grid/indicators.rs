// SPDX-License-Identifier: BSD-3-Clause
//! The same ordered set of marks feeds the grid, selection and hover text.
use super::*;
use crate::ui_style::{ACCENT_AMBER, ACCENT_CYAN, ACCENT_EMERALD};
use egui::{pos2, vec2, Color32, Rect, Stroke};
use leviathan_core::FillCondition;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mark {
    Lock(u32),
    Machine,
    Chance(u8),
    Hits(u8),
    Nudge(i8),
    Fill(bool),
}

fn marks(c: &NoteCell) -> impl Iterator<Item = Mark> {
    let locks = c.lock.mask.count_ones()
        + [c.mix.pan, c.mix.delay_send, c.mix.fx_send]
            .iter()
            .flatten()
            .count() as u32;
    [
        (locks != 0).then_some(Mark::Lock(locks)),
        (c.lock.machine >= 0).then_some(Mark::Machine),
        (c.probability < 100).then_some(Mark::Chance(c.probability)),
        (c.retrig > 1).then_some(Mark::Hits(c.retrig)),
        (c.micro_offset != 0).then_some(Mark::Nudge(c.micro_offset)),
        match c.fill {
            FillCondition::Always => None,
            FillCondition::WhenFill => Some(Mark::Fill(true)),
            FillCondition::WhenNoFill => Some(Mark::Fill(false)),
        },
    ]
    .into_iter()
    .flatten()
}

impl Mark {
    fn description(self, machine: MachineKind) -> String {
        match self {
            Self::Lock(1) => "1 lock".into(),
            Self::Lock(n) => format!("{n} locks"),
            Self::Machine => format!("Override · {}", machine.display_name()),
            Self::Chance(n) => format!("{n}% chance"),
            Self::Hits(n) => format!("{n} hits"),
            Self::Nudge(t) => format!(
                "{} {} {}",
                t.unsigned_abs(),
                if t.unsigned_abs() == 1 {
                    "tick"
                } else {
                    "ticks"
                },
                if t < 0 { "early" } else { "late" }
            ),
            Self::Fill(true) => "Fill only".into(),
            Self::Fill(false) => "Skip during fill".into(),
        }
    }

    fn paint(self, painter: &egui::Painter, rect: Rect) {
        let scale = (rect.width() / 10.).min(1.);
        let pt = |x, y| rect.center() + vec2(x * scale, y);
        let line = |a, b, c| {
            painter.line_segment([a, b], Stroke::new(1.5_f32, c));
        };
        let purple = Color32::from_rgb(207, 152, 255);
        let coral = Color32::from_rgb(255, 144, 119);
        match self {
            Self::Lock(_) => {
                painter.add(egui::Shape::convex_polygon(
                    vec![pt(-4., 0.), pt(0., -3.5), pt(4., 0.), pt(0., 3.5)],
                    ACCENT_AMBER,
                    Stroke::NONE,
                ));
            }
            Self::Machine => {
                let tag = Rect::from_two_pos(pt(-4., -3.), pt(4., 3.));
                painter.rect_filled(tag, 1., coral);
                painter.circle_filled(pt(-1.5, 0.), 1.2, crate::ui_style::BG_WELL);
            }
            Self::Chance(percent) => {
                let radius = 3.5 * scale;
                painter.circle_stroke(rect.center(), radius, Stroke::new(1_f32, ACCENT_CYAN));
                let mut sector = egui::Mesh::default();
                sector.colored_vertex(rect.center(), ACCENT_CYAN);
                for i in 0..=12 {
                    let angle = std::f32::consts::TAU * f32::from(percent) * i as f32 / 1200.;
                    let p = rect.center() + vec2(angle.sin(), -angle.cos()) * radius;
                    sector.colored_vertex(p, ACCENT_CYAN);
                    if i > 0 {
                        sector.add_triangle(0, i, i + 1);
                    }
                }
                painter.add(sector);
            }
            Self::Hits(n) => {
                for i in 0..n {
                    let x = (i as f32 - (n - 1) as f32 / 2.) * 2.5;
                    line(pt(x, -3.), pt(x, 3.), ACCENT_EMERALD);
                }
            }
            Self::Nudge(t) => {
                let x = 3. * f32::from(t.signum());
                line(pt(-x, -3.), pt(x, 0.), coral);
                line(pt(x, 0.), pt(-x, 3.), coral);
            }
            Self::Fill(only) => {
                line(pt(-4., 1.), pt(4., 1.), purple);
                if !only {
                    line(pt(-2., 3.), pt(2., -3.), purple);
                }
            }
        }
    }
}

fn key(ui: &mut egui::Ui) {
    ui.spacing_mut().interact_size.y = 16.;
    ui.strong("Indicator key");
    for (mark, name) in [
        (Mark::Lock(1), "Sound or mixer locks  *"),
        (Mark::Machine, "Machine override  *"),
        (Mark::Chance(60), "Chance of playing  ?"),
        (Mark::Hits(3), "Hits within the step"),
        (Mark::Nudge(-1), "Earlier than the row"),
        (Mark::Nudge(1), "Later than the row"),
        (Mark::Fill(true), "Only during fill  ?"),
        (Mark::Fill(false), "Skip during fill  ?"),
    ] {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(16., 14.), egui::Sense::hover());
            mark.paint(ui.painter(), rect);
            ui.label(name);
        });
    }
    ui.small(
        "One row is 48 ticks. A lock (*) takes priority over a condition (?) in the note text.",
    );
}

pub(super) fn paint(ui: &mut egui::Ui, rect: Rect, cell: &NoteCell) -> Option<egui::Response> {
    if !cell.active || !ui.is_rect_visible(rect) {
        return None;
    }
    let mut any = false;
    let width = (rect.width() / 6.).min(11.);
    for (i, mark) in marks(cell).enumerate() {
        any = true;
        let center = pos2(rect.left() + (i as f32 + 0.5) * width, rect.center().y);
        mark.paint(
            ui.painter(),
            Rect::from_center_size(center, vec2(width, rect.height())),
        );
    }
    any.then(|| {
        ui.interact(
            rect,
            ui.next_auto_id().with("step_marks"),
            egui::Sense::hover(),
        )
    })
}

impl LeviathanApp {
    fn step_summary(&self, lane: usize, row: usize, c: &NoteCell) -> String {
        let machine = MachineKind::from_patch_and_lock(&self.lane_patches[lane], &c.lock);
        let mut parts = vec![format!("Lane {} · Row {row:02X}", lane + 1)];
        if !c.active {
            parts.push("Rest".into());
            if marks(c).next().is_some() {
                parts.push("Settings stored".into());
            }
            return parts.join("  ·  ");
        }
        if c.air {
            parts.push("AIR · Hold pitch".into());
        } else if let Some(clips) = self
            .instruments
            .clip_lanes
            .as_ref()
            .filter(|clips| clips.has_lane(lane))
        {
            parts.push(format!(
                "Clip #{} · {}",
                c.midi,
                clips.name(lane, c.midi).unwrap_or("Unassigned")
            ));
        } else {
            parts.push(midi_label(c.midi));
        }
        parts.extend(marks(c).map(|m| m.description(machine)));
        parts.push(format!(
            "Velocity {} · Gate {:.0}%",
            c.velocity,
            c.gate_fraction * 100.
        ));
        parts.join("  ·  ")
    }

    pub(super) fn step_details(&self, ui: &mut egui::Ui, lane: usize, row: usize, c: &NoteCell) {
        let patch = &self.lane_patches[lane];
        let machine = MachineKind::from_patch_and_lock(patch, &c.lock);
        let spec = crate::perc_ui::macro_spec(machine, self.instruments.perc.lanes[lane].engine);
        ui.strong(self.step_summary(lane, row, c));
        if !c.active {
            if marks(c).next().is_none() {
                return;
            }
            ui.small("Inactive step. These settings apply when enabled.");
            for mark in marks(c) {
                ui.label(mark.description(machine));
            }
        }
        if c.lock.machine >= 0 {
            ui.label(format!("Lane engine · {}", patch.machine.display_name()));
        } else if !self
            .instruments
            .clip_lanes
            .as_ref()
            .is_some_and(|clips| clips.has_lane(lane))
        {
            ui.label(format!("Engine · {}", machine.display_name()));
        }
        if machine == MachineKind::OtisKit {
            ui.label(format!(
                "Kit hit gain · {}",
                param_ui::format_kit_velocity(
                    c.velocity,
                    self.instruments.kit.lanes[lane].velocity
                )
            ));
        }
        if c.lock.mask != 0 {
            ui.colored_label(ACCENT_AMBER, "Sound locks");
            for (slot, param) in spec
                .params
                .iter()
                .enumerate()
                .filter(|(i, _)| c.lock.has_param(*i))
            {
                let value = c.lock.values[slot];
                if machine == MachineKind::OtisTwin && slot == param_ui::MODE_GRIT_SLOT {
                    let (mode, grit) = leviathan_dsp::TwinLoopMode::decode(value);
                    ui.label(format!(
                        "Scan mode · {} · Grit {:.0}%",
                        param_ui::scan_label(mode),
                        grit * 100.
                    ));
                } else {
                    ui.label(format!("{} · {}", param.name, param_ui::describe_macro(machine, slot, value)));
                }
            }
        }
        if !c.mix.is_empty() {
            ui.colored_label(ACCENT_AMBER, "Mixer locks");
            if let Some(pan) = c.mix.pan {
                ui.label(if pan == 0. {
                    "Pan · Center".into()
                } else {
                    format!(
                        "Pan · {:.0}% {}",
                        pan.abs() * 100.,
                        if pan < 0. { "left" } else { "right" }
                    )
                });
            }
            for (label, value) in [("Delay send", c.mix.delay_send), ("FX send", c.mix.fx_send)] {
                if let Some(v) = value {
                    ui.label(format!("{label} · {:.0}%", v * 100.));
                }
            }
        }
        if c.air {
            ui.small("AIR keeps the previous pitch and sends a note-off to note-event lanes.");
        }
        if c.micro_offset != 0 {
            ui.small("48 ticks per row. Nudges are limited at pattern edges.");
        }
    }

    pub(super) fn step_strip(&self, ui: &mut egui::Ui, selected: usize) -> bool {
        let id = egui::Id::new("tracker_step_indicators");
        let mut enabled = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(true);
        if self.control_editor.selection.is_some() || ui.available_height() < 105. {
            return enabled;
        }
        let (lane, row) = (self.cursor.lane, self.cursor.row);
        let c = &self.patterns[selected].lanes[lane][row];
        ui.horizontal(|ui| {
            if ui
                .checkbox(&mut enabled, "Indicators")
                .on_hover_text("Show step marks below each note")
                .changed()
            {
                ui.data_mut(|d| d.insert_temp(id, enabled));
            }
            let width = ui.available_width().max(50.);
            egui::ComboBox::from_id_salt("step_summary")
                .width(width)
                .height(460.)
                .truncate()
                .close_behavior(egui::popup::PopupCloseBehavior::CloseOnClickOutside)
                .selected_text(self.step_summary(lane, row, c))
                .show_ui(ui, |ui| {
                    ui.set_max_width((width - 20.).clamp(160., 440.));
                    self.step_details(ui, lane, row, c);
                    ui.separator();
                    key(ui);
                })
                .response
                .on_hover_text("Open step details and indicator key");
        });
        enabled
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simultaneous_flags_include_sound_and_mixer_locks_without_priority_loss() {
        let mut c = NoteCell {
            active: true,
            fill: FillCondition::WhenNoFill,
            probability: 0,
            retrig: 4,
            micro_offset: -1,
            ..Default::default()
        };
        c.lock.mask = 0b11;
        c.lock.machine = MachineKind::AcidLead as i16;
        c.mix.fx_send = Some(0.);
        assert_eq!(
            marks(&c).collect::<Vec<_>>(),
            [
                Mark::Lock(3),
                Mark::Machine,
                Mark::Chance(0),
                Mark::Hits(4),
                Mark::Nudge(-1),
                Mark::Fill(false),
            ]
        );
        assert_eq!(
            Mark::Nudge(-1).description(MachineKind::KickDrum),
            "1 tick early"
        );
        assert_eq!(
            Mark::Nudge(3).description(MachineKind::KickDrum),
            "3 ticks late"
        );
        assert_eq!(marks(&NoteCell::default()).count(), 0);
    }
}
