// SPDX-License-Identifier: BSD-3-Clause
use super::*;
use leviathan_core::process::{Address, Clip, Instrument, Mode, Sweep};
use leviathan_dsp::patchbay::PatchModule;

pub(super) fn instrument(n: &PatchNodeDef) -> Option<Instrument> {
    match n.module {
        PatchModule::Kinetic { .. } => Some(Instrument::Kinetic),
        PatchModule::DoubleHelix { .. } => Some(Instrument::Helix),
        _ => None,
    }
}
pub(super) fn paint(painter: &egui::Painter, rect: Rect, c: Clip) {
    let color = match c.mode {
        Mode::Start => AQUA,
        Mode::Resume => Color32::from_rgb(145, 181, 248),
        Mode::Freeze => GOLD,
        Mode::Stop => PINK,
    };
    painter.rect_filled(rect, 0., color.gamma_multiply(0.28));
    painter.line_segment(
        [rect.left_top(), rect.left_bottom()],
        Stroke::new(2_f32, color),
    );
    if matches!(c.mode, Mode::Start | Mode::Resume) && c.sweep != Sweep::Off {
        let y = |t| rect.bottom() - 2. - c.value(t) * (rect.height() - 4.);
        painter.line_segment(
            [pos2(rect.left(), y(0.)), pos2(rect.right(), y(1.))],
            Stroke::new(1.4_f32, color),
        );
    }
    let text = if rect.width() < 42. {
        match c.mode {
            Mode::Start => "Go",
            Mode::Resume => "Run",
            Mode::Freeze => "Hold",
            Mode::Stop => "Off",
        }
        .into()
    } else {
        format!("{:?}", c.mode)
    };
    painter.with_clip_rect(rect).text(
        rect.left_center() + vec2(4., 0.),
        Align2::LEFT_CENTER,
        text,
        FontId::monospace(10.),
        Color32::WHITE,
    );
}

fn lead_in(chain: &PatternChain, i: usize, kind: Instrument, node: u16) -> Option<usize> {
    for j in (0..=i).rev() {
        if let Some(c) = chain.entry_overrides(j)?.processes.get(kind, node) {
            match c.mode {
                Mode::Start => return Some(j),
                Mode::Stop => return None,
                _ => {}
            }
        }
    }
    None
}

pub(super) fn editor(
    ui: &mut egui::Ui,
    chain: &PatternChain,
    state: &State,
    kind: Instrument,
) -> Option<Action> {
    let first = state.selected;
    let last = state.through;
    let node = state.node;
    let mut settings = chain.entry_overrides(first)?;
    let slot = settings.processes.slot(kind);
    let mut clip = slot.filter(|c| c.node == node).unwrap_or(Clip {
        node,
        to: 100,
        ..Default::default()
    });
    let mut action = None;
    let edit = |clip| {
        Action::EditChain(Edit::Process {
            first,
            last,
            kind,
            clip,
        })
    };
    let conflict = (first..=last).any(|j| {
        chain
            .entry_overrides(j)
            .is_some_and(|mut o| o.processes.slot(kind).is_some_and(|c| c.node != node))
    });
    if conflict {
        ui.colored_label(
            GOLD,
            "Another node owns this clip type in the selection. Clear the slot before reassigning.",
        );
        if ui
            .button(format!("Clear {kind:?} slots #{}–{}", first + 1, last + 1))
            .clicked()
        {
            return Some(edit(None));
        }
        return None;
    }
    ui.horizontal_wrapped(|ui| {
        ui.strong(format!("Clip #{}–{}", first + 1, last + 1));
        for mode in [Mode::Start, Mode::Resume, Mode::Freeze, Mode::Stop] {
            let selected = slot.is_some_and(|c| c.mode == mode);
            if ui
                .selectable_label(selected, format!("{mode:?}"))
                .on_hover_text(match mode {
                    Mode::Start => {
                        "Restart from seed once, then resume across the selected entries."
                    }
                    Mode::Resume => "Continue with existing process state.",
                    Mode::Freeze => "Hold geometry and CV. Silence audio and gates.",
                    Mode::Stop => "Clear the process and silence it for this entry.",
                })
                .clicked()
            {
                clip.mode = mode;
                action = Some(edit(Some(clip)));
            }
        }
        if ui
            .button("Clear")
            .on_hover_text("Restore the normal patch behavior")
            .clicked()
        {
            action = Some(edit(None));
        }
    });
    if let Some(mut c) = *slot {
        if matches!(c.mode, Mode::Start | Mode::Resume) {
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("Entry #{}", first + 1));
                ui.add(
                    egui::DragValue::new(&mut c.seed)
                        .prefix("Seed ")
                        .update_while_editing(false),
                )
                .on_hover_text("Initial blade or plate on Start and Restart seek");
                let choices = match kind {
                    Instrument::Kinetic => [Sweep::Drive, Sweep::Damping],
                    Instrument::Helix => [Sweep::Reach, Sweep::Rotation],
                };
                egui::ComboBox::from_id_salt("process_sweep")
                    .selected_text(format!("{:?}", c.sweep))
                    .show_ui(ui, |ui| {
                        for sweep in [Sweep::Off, Sweep::Coupling, choices[0], choices[1]] {
                            ui.selectable_value(&mut c.sweep, sweep, format!("{sweep:?}"));
                        }
                    });
                if c.sweep != Sweep::Off {
                    ui.add(
                        egui::DragValue::new(&mut c.from)
                            .range(0..=100)
                            .suffix("%")
                            .update_while_editing(false),
                    );
                    ui.label("→");
                    ui.add(
                        egui::DragValue::new(&mut c.to)
                            .range(0..=100)
                            .suffix("%")
                            .update_while_editing(false),
                    );
                }
            });
            if Some(c) != *slot {
                *slot = Some(c);
                action = Some(Action::SetEntryOverrides(first, settings));
            }
        }
        if let Some(j) = lead_in(chain, first, kind, node) {
            if ui
                .button(format!("Hear lead-in from Start #{}", j + 1))
                .on_hover_text(
                    "Play the actual history at normal speed, including any current external input",
                )
                .clicked()
            {
                action = Some(Action::SeekSong(
                    Address {
                        entry: j,
                        ..Default::default()
                    },
                    false,
                ));
            }
        }
    }
    action
}

#[derive(Default)]
pub(super) struct Cursor {
    pub pass: usize,
    pub row: usize,
    pub carry: bool,
}
impl Cursor {
    pub fn pick(&mut self, p: &Pattern, repeats: u8, phase: f64) {
        let position = phase.clamp(0., 1.) * f64::from(repeats);
        self.pass = (position as usize).min(repeats as usize - 1);
        let within = (position - self.pass as f64) as f32;
        self.row = (0..p.length)
            .rev()
            .find(|&r| p.row_fraction(r) <= within)
            .unwrap_or(0);
    }
    pub fn draw(
        &mut self,
        ui: &mut egui::Ui,
        selected: &mut usize,
        patterns: &[Pattern],
        chain: &PatternChain,
        editable: bool,
    ) -> Option<Action> {
        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            let entry = *selected;
            let p = &patterns[chain.as_slice()[entry] as usize];
            let repeats = chain.entry_overrides(entry).unwrap().repeats;
            let mut pass = self.pass.min(repeats as usize - 1) + 1;
            ui.label(format!("Seek #{}", entry + 1));
            ui.add(
                egui::DragValue::new(&mut pass)
                    .range(1..=repeats as usize)
                    .prefix("Pass "),
            );
            self.pass = pass - 1;
            self.row = self.row.min(p.length - 1);
            ui.add(
                egui::DragValue::new(&mut self.row)
                    .range(0..=p.length - 1)
                    .prefix("Row "),
            );
            for (label, delta) in [("−1", -1), ("+1", 1)] {
                if ui
                    .button(label)
                    .on_hover_text("Jog mark by one row across passes and entries")
                    .clicked()
                {
                    if let Some(mark) = (Address {
                        entry,
                        pass: self.pass,
                        row: self.row,
                    })
                    .jog(patterns, chain, delta)
                    {
                        *selected = mark.entry;
                        self.pass = mark.pass;
                        self.row = mark.row;
                    }
                }
            }
            ui.selectable_value(&mut self.carry, false, "Restart")
                .on_hover_text("Restart the scored processes from seed at this row.");
            ui.selectable_value(&mut self.carry, true, "Carry")
                .on_hover_text(
                    "Keep current simulation state, even inside Start. Stop always clears.",
                );
            if ui
                .add_enabled(editable, egui::Button::new("Play at mark"))
                .clicked()
            {
                action = Some(Action::SeekSong(
                    Address {
                        entry,
                        pass: self.pass,
                        row: self.row,
                    },
                    self.carry,
                ));
            }
        });
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pointer_resolves_swung_row_and_repeat() {
        let p = Pattern {
            length: 4,
            swing: 0.65,
            ..Default::default()
        };
        let mut c = Cursor::default();
        c.pick(&p, 2, 0.64);
        assert_eq!((c.pass, c.row), (1, 0));
        c.pick(&p, 2, 0.7);
        assert_eq!((c.pass, c.row), (1, 1));
        c.pick(&p, 2, 1.);
        assert_eq!((c.pass, c.row), (1, 3));
    }
}
