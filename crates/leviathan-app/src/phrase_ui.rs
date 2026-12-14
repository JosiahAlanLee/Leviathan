// SPDX-License-Identifier: BSD-3-Clause
//! Pattern/column addresses stay stable when the chain is rearranged.
use crate::control_ui::TargetCatalog;
use crate::tracker_edit::{ControlEditOwner, EditHistory};
use eframe::egui;
use leviathan_core::{
    control::{ControlLane, ControlOp, ControlSource, ControlTarget},
    phrase::{Phrase, Slice},
    Pattern, ROWS_PER_PATTERN,
};

fn address(slice: Slice) -> String {
    format!("P{:02X} C{}", slice.pattern, slice.lane + 1)
}

fn picker(
    ui: &mut egui::Ui,
    label: &str,
    patterns: &[Pattern],
    selected: usize,
    index: usize,
    target: ControlTarget,
    catalog: &TargetCatalog,
) -> Option<Slice> {
    let mut pick = None;
    egui::ComboBox::from_id_salt(("phrase", label, index))
        .selected_text(label)
        .show_ui(ui, |ui| {
            let mut any = false;
            for (i, pattern) in patterns.iter().enumerate() {
                for (j, lane) in pattern.controls.lanes.iter().enumerate() {
                    if (i, j) == (selected, index)
                        || lane.phrase.is_some()
                        || lane.source != ControlSource::Rows
                        || lane.target == ControlTarget::None
                        || (target != ControlTarget::None && target != lane.target)
                        || !lane.cells[..pattern.length]
                            .iter()
                            .any(|cell| cell.op != ControlOp::Empty)
                    {
                        continue;
                    }
                    any = true;
                    let slice = Slice {
                        pattern: i as u8,
                        lane: j as u8,
                        start: 0,
                        length: pattern.length as u8,
                    };
                    if ui
                        .selectable_label(
                            false,
                            format!("{} · {}", address(slice), catalog.label(lane.target)),
                        )
                        .clicked()
                    {
                        pick = Some(slice);
                        ui.close_menu();
                    }
                }
            }
            if !any {
                ui.label("Write row events in a matching control column first.");
            }
        });
    pick
}

fn range(ui: &mut egui::Ui, label: &str, slice: &mut Slice) {
    ui.push_id(label, |ui| {
        ui.label(format!("{label} {}", address(*slice)));
        ui.add(
            egui::DragValue::new(&mut slice.start)
                .prefix("From ")
                .range(0..=ROWS_PER_PATTERN - 1)
                .hexadecimal(2, false, true),
        );
        ui.add(
            egui::DragValue::new(&mut slice.length)
                .prefix("Rows ")
                .range(1..=ROWS_PER_PATTERN - usize::from(slice.start)),
        );
    });
}

fn local_copy(lane: &ControlLane, patterns: &[Pattern], length: usize) -> Option<ControlLane> {
    if lane.phrase?.ticks_per_beat.is_some() || !lane.phrase?.available(patterns, lane.target) {
        return None;
    }
    let mut copy = *lane;
    copy.phrase = None;
    for row in 0..length {
        copy.cells[row] = lane.event_at(patterns, row);
    }
    let bounds = crate::project::scalar_target_bounds(copy.target).ok()?;
    for c in &copy.cells {
        if !c.is_valid() {
            return None;
        }
        if let Some([lo, hi]) = c.value_range() {
            let (min, max) = bounds?;
            if lo < min || hi > max {
                return None;
            }
        }
    }
    Some(copy)
}

pub fn editor(
    ui: &mut egui::Ui,
    patterns: &mut [Pattern],
    selected: usize,
    index: usize,
    history: &mut EditHistory,
    catalog: &TargetCatalog,
) -> bool {
    let pattern = &patterns[selected];
    let original = pattern.controls.lanes[index];
    if original.source != ControlSource::Rows {
        return false;
    }
    let mut lane = original;
    let occupied = |target| {
        pattern
            .controls
            .lanes
            .iter()
            .enumerate()
            .any(|(i, l)| i != index && l.enabled && l.target == target)
    };
    if let Some(mut phrase) = lane.phrase {
        history.show_control_editor(ControlEditOwner::Aligned);
        ui.horizontal_wrapped(|ui| {
            ui.strong(format!("C{} · {}", index + 1, catalog.label(lane.target)));
            ui.add_enabled(
                lane.enabled || !occupied(lane.target),
                egui::Checkbox::new(&mut lane.enabled, "Enabled"),
            );
            if let Some(a) = picker(
                ui,
                "Replace A",
                patterns,
                selected,
                index,
                lane.target,
                catalog,
            ) {
                phrase.first = a;
            }
            range(ui, "A", &mut phrase.first);
            if let Some(b) = picker(
                ui,
                "Chain B",
                patterns,
                selected,
                index,
                lane.target,
                catalog,
            ) {
                phrase.second = Some(b);
            }
            if let Some(b) = &mut phrase.second {
                range(ui, "B", b);
                if ui.small_button("Remove B").clicked() {
                    phrase.second = None;
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            let mut independent = phrase.ticks_per_beat.is_some();
            if ui.checkbox(&mut independent, "Transport clock").changed() {
                phrase.ticks_per_beat = independent.then_some(4);
            }
            if let Some(rate) = &mut phrase.ticks_per_beat {
                ui.add(egui::DragValue::new(rate).range(1..=16).suffix(" ticks/beat"));
            }
            if let Some(rate) = phrase.ticks_per_beat {
                let ticks = phrase.length() * usize::from(phrase.stretch);
                ui.label(format!("{ticks} ticks · {:.3} beats", ticks as f64 / f64::from(rate)));
            }
            ui.checkbox(&mut phrase.repeat, "Repeat");
            ui.checkbox(&mut phrase.reverse, "Reverse");
            let last = phrase.length() - 1;
            phrase.rotate = phrase.rotate.min(last as u8);
            ui.add(
                egui::DragValue::new(&mut phrase.rotate)
                    .range(0..=last)
                    .prefix("Rotate "),
            );
            ui.add(
                egui::DragValue::new(&mut phrase.stretch)
                    .range(1..=8)
                    .prefix("Stretch ×"),
            );
            ui.add(
                egui::DragValue::new(&mut phrase.scale)
                    .speed(0.01)
                    .range(0.0..=16.0)
                    .prefix("Scale "),
            );
            ui.add(
                egui::DragValue::new(&mut phrase.offset)
                    .speed(0.01)
                    .range(-1e6..=1e6)
                    .prefix("Offset "),
            );
            lane.phrase = Some(phrase);
            let copy = local_copy(&lane, patterns, pattern.length);
            if ui
                .add_enabled(copy.is_some(), egui::Button::new("Make local"))
                .on_hover_text("Replace active rows with the transformed events and detach")
                .clicked()
            {
                if let Some(local) = copy {
                    lane = local;
                }
            }
            if ui
                .button("Unlink")
                .on_hover_text("Restore this column's own rows")
                .clicked()
            {
                lane.phrase = None;
            }
            if !phrase.available(patterns, lane.target) {
                ui.colored_label(
                    crate::ui_style::ACCENT_AMBER,
                    "Source changed or linked. Returning to base. Replace the source or unlink.",
                );
            } else if phrase.ticks_per_beat.is_some() {
                ui.label("Grid shows ticks from beat zero. Turn off Transport clock to make a row copy.");
            } else if copy.is_none() {
                ui.colored_label(
                    crate::ui_style::ACCENT_AMBER,
                    "Outside target range. Reduce scale or offset before making local.",
                );
            }
        });
    } else {
        let uses = patterns
            .iter()
            .flat_map(|p| &p.controls.lanes)
            .filter_map(|l| l.phrase)
            .filter(|p| {
                [Some(p.first), p.second]
                    .into_iter()
                    .flatten()
                    .any(|s| (s.pattern as usize, s.lane as usize) == (selected, index))
            })
            .count();
        ui.horizontal_wrapped(|ui| {
            if uses > 0 {
                ui.label(format!("Phrase source · {uses} linked columns"))
                    .on_hover_text(
                        "Edits affect all uses. Changing the target suspends the links.",
                    );
            } else if let Some(slice) = picker(
                ui,
                "Link phrase",
                patterns,
                selected,
                index,
                lane.target,
                catalog,
            ) {
                lane.target =
                    patterns[slice.pattern as usize].controls.lanes[slice.lane as usize].target;
                lane.enabled = !occupied(lane.target);
                lane.phrase = Some(Phrase::new(slice));
            }
        });
    }
    if lane == original {
        return false;
    }
    let before = pattern.clone();
    patterns[selected].controls.lanes[index] = lane;
    history.observe_control_edit(ControlEditOwner::Aligned, before, &patterns[selected]);
    crate::editing_history::set_scope(ui.ctx(), crate::editing_history::Scope::Pattern);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn example_detaches_and_rejects_invalid_addresses() {
        let bytes = include_bytes!("../../../examples/automation-phrases.leviathan.json");
        let mut p = crate::project::decode(bytes).unwrap();
        let linked = p.patterns[1].controls.lanes[0];
        let copy = local_copy(&linked, &p.patterns, p.patterns[1].length).unwrap();
        assert!(copy.phrase.is_none());
        assert_eq!(copy.cells[0].value, 4.);
        assert_eq!(copy.cells[8].value, 3.);
        assert_eq!(copy.cells[24].value, 1.);
        p.patterns[0].controls.lanes[0].cells[0].value = 8.;
        assert_eq!(linked.event_at(&p.patterns, 24).value, 8.);
        assert_eq!(copy.cells[24].value, 1.);
        let mut clocked = linked;
        clocked.phrase.as_mut().unwrap().ticks_per_beat = Some(3);
        assert!(local_copy(&clocked, &p.patterns, p.patterns[1].length).is_none());
        let mut doc: serde_json::Value = serde_json::from_slice(bytes).unwrap();
        for invalid in [0, 17] {
            doc["patterns"][1]["controls"]["lanes"][0]["phrase"]["ticks_per_beat"] = invalid.into();
            assert!(crate::project::decode(&serde_json::to_vec(&doc).unwrap()).is_err());
        }
        doc["patterns"][1]["controls"]["lanes"][0]["phrase"]["ticks_per_beat"] = 3.into();
        assert!(crate::project::decode(&serde_json::to_vec(&doc).unwrap()).is_ok());
        doc["patterns"][1]["controls"]["lanes"][0]["phrase"]["first"]["pattern"] = 99.into();
        assert!(crate::project::decode(&serde_json::to_vec(&doc).unwrap()).is_err());
    }
}
