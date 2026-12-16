// SPDX-License-Identifier: BSD-3-Clause
//! Pattern references in Song. Chain history owns the reference. The pattern
//! bank retains new material even if a reference is undone after further edits.
use crate::{
    chain_edit::Edit, editing_history, project::PATTERN_BANK_CAPACITY,
    session_ui::ArrangementAction as Action, EditHistory, LeviathanApp,
};
use eframe::egui;
use leviathan_core::{Pattern, PatternChain};

fn uses(chain: &PatternChain, id: u8) -> usize {
    chain.as_slice().iter().filter(|&&p| p == id).count()
}

pub(crate) fn tools(
    ui: &mut egui::Ui,
    patterns: &[Pattern],
    chain: &PatternChain,
    entry: usize,
    editable: bool,
) -> Option<Action> {
    let &id = chain.as_slice().get(entry)?;
    let count = uses(chain, id);
    let room = patterns.len() < PATTERN_BANK_CAPACITY;
    let mut action = None;
    ui.horizontal_wrapped(|ui| {
        ui.label(format!("Entry #{}", entry + 1));
        ui.add_enabled_ui(editable, |ui| {
            egui::ComboBox::from_id_salt("song_pattern_link")
                .width(70.)
                .selected_text(format!("P{id:02X}"))
                .show_ui(ui, |ui| {
                    ui.small("Link this entry to a bank pattern");
                    for (index, p) in patterns.iter().enumerate() {
                        let refs = uses(chain, index as u8);
                        let text = format!(
                            "P{index:02X}   {:.2} beats   ·   {} in Song",
                            p.duration_beats(),
                            refs
                        );
                        if ui.selectable_label(index == id as usize, text).clicked()
                            && index != id as usize
                        {
                            action = Some(Action::EditChain(Edit::Relink {
                                at: entry,
                                pattern: index as u8,
                            }));
                        }
                    }
                })
                .response
                .on_hover_text("Relink this entry, keep its settings and cue entry 1.");
        });
        if count > 1 {
            ui.colored_label(crate::ui_style::ACCENT_AMBER, format!("Shared ×{count}"))
                .on_hover_text("Gold header bars mark the other entries this edit will affect.");
        } else {
            ui.label("1 entry");
        }
        if ui
            .button("Edit pattern")
            .on_hover_text("Open this pattern in the tracker")
            .clicked()
        {
            action = Some(Action::OpenSongPattern(entry));
        }
        if ui
            .add_enabled(
                editable && count > 1 && room,
                egui::Button::new("Make unique"),
            )
            .on_hover_text("Copy for this entry. Undo chain restores the link and keeps the copy.")
            .on_disabled_hover_text(if !editable {
                "Pause playback to edit the chain"
            } else if count == 1 {
                "Only this entry uses the pattern"
            } else {
                "Pattern bank full. Choose an existing pattern instead."
            })
            .clicked()
        {
            action = Some(Action::MakeUnique(entry));
        }
    });
    action
}

impl LeviathanApp {
    pub(super) fn make_unique(&mut self, ctx: &egui::Context, entry: usize) {
        let Some(&source) = self.chain.as_slice().get(entry) else {
            return;
        };
        let next = self.patterns.len();
        if !self.chain_editable() || next >= PATTERN_BANK_CAPACITY || uses(&self.chain, source) < 2
        {
            return;
        }
        let Some(original) = self.patterns.get(source as usize) else {
            return;
        };
        let mut copy = crate::project::copy_pattern_bank(std::slice::from_ref(original));
        // Keep internal phrase references local, without breaking links to
        // deliberately shared automation from other patterns.
        for lane in &mut copy[0].controls.lanes {
            if let Some(phrase) = &mut lane.phrase {
                for slice in std::iter::once(&mut phrase.first).chain(phrase.second.iter_mut()) {
                    if slice.pattern == source {
                        slice.pattern = next as u8;
                    }
                }
            }
        }
        self.patterns.append(&mut copy);
        self.histories.push(EditHistory::default());
        self.push_full_pattern(next);
        self.apply_chain_edit(
            ctx,
            Edit::Relink {
                at: entry,
                pattern: next as u8,
            },
        );
        self.chain_status = format!(
            "Entry #{} now uses P{next:02X}. Undo restores P{source:02X} and keeps the copy.",
            entry + 1
        );
    }

    pub(super) fn focus_link(&mut self, entry: usize) {
        if let Some(&id) = self.chain.as_slice().get(entry) {
            self.follow_playback = false;
            self.timeline.focus_entry(entry);
            self.select_pattern(id as usize);
        }
    }

    pub(super) fn open_song_pattern(&mut self, ctx: &egui::Context, entry: usize) {
        if entry < self.chain.as_slice().len() {
            self.focus_link(entry);
            self.deck = crate::Deck::Grid;
            editing_history::set_scope(ctx, editing_history::Scope::Pattern);
        }
    }
}
