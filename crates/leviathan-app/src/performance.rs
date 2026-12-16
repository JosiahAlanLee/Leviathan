//! Controller-neutral performance requests. The UI thread owns dispatch. The
//! existing transport and DSP command paths remain the authority on timing.
use super::{AudioCommand, LeviathanApp};
use crate::lane_mix::LaneMixAction;
use eframe::egui;
use leviathan_core::{morph::MAX_MORPH_SNAPSHOTS, LaunchTarget, SongStatus, NUM_LANES};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Action {
    Play(bool),
    TogglePlay,
    ToggleTake,
    ToggleMark,
    FromCursor,
    Reset,
    Fill(bool),
    ToggleFill,
    Launch(LaunchTarget),
    Mix(LaneMixAction),
    Morph(f32),
    SnapshotA(u8),
    SnapshotB(u8),
    Pair(u8, u8),
}

#[derive(Clone, Copy)]
pub(crate) enum Source {
    Manual,
    Controller,
    // The worker compares this with its own state before accepting a launch.
    Observer(SongStatus),
}

/// A read-only snapshot for performance controls and LED adapters.
/// A queued launch never becomes current just because a pad was pressed.
#[derive(Clone, Copy)]
pub(crate) struct Feedback {
    pub song: SongStatus,
    pub patterns: usize,
    pub has_chain: bool,
    pub morph: f32,
    pub capturing: bool,
    pub mark: Option<bool>,
    pub playing: bool,
    pub fill: bool,
    pub muted: u8,
    pub solo: u8,
    pub a: u8,
    pub b: u8,
}

impl LeviathanApp {
    pub(crate) fn feedback(&self) -> Feedback {
        let morph = &self.instruments.performance_morph;
        Feedback {
            song: self.latest_song,
            patterns: self.patterns.len(),
            has_chain: !self.chain.as_slice().is_empty(),
            morph: self.effective_morph,
            capturing: self.take.active,
            mark: self.take.mark_state(),
            playing: self.playing,
            fill: self.fill_active,
            muted: self.lane_mix.mute_mask,
            solo: self.lane_mix.solo_mask,
            a: morph.active_a,
            b: morph.active_b,
        }
    }

    // A true return means submitted, not necessarily applied by the worker.
    pub(crate) fn perform(&mut self, source: Source, action: Action) -> bool {
        use Action::*;
        if matches!(source, Source::Observer(_)) && !matches!(action, Launch(_)) {
            return false;
        }
        let command = match action {
            ToggleTake => return self.take.toggle(),
            ToggleMark => return self.take.toggle_mark(),
            TogglePlay => return self.perform(source, Play(!self.playing)),
            Play(playing) => {
                self.playing = playing;
                self.play_request = self.play_request.wrapping_add(1);
                AudioCommand::SetPlaying {
                    playing,
                    request: self.play_request,
                }
            }
            FromCursor => {
                self.playing = true;
                self.play_request = self.play_request.wrapping_add(1);
                AudioCommand::PlayFromRow {
                    pattern: self.selected_pattern,
                    row: self.cursor.row,
                    request: self.play_request,
                }
            }
            Reset => AudioCommand::Reset,
            ToggleFill => return self.perform(source, Fill(!self.fill_active)),
            Fill(active) => {
                if self.fill_active == active {
                    return false;
                }
                self.fill_active = active;
                AudioCommand::SetFill(active)
            }
            Launch(target) => {
                match target {
                    LaunchTarget::Pattern(i) if i >= self.patterns.len() => return false,
                    LaunchTarget::Chain if self.chain.as_slice().is_empty() => return false,
                    _ => {}
                }
                if let Source::Observer(from) = source {
                    if !self.playing
                        || self.play_request != self.applied_play_request
                        || from.queued.is_some()
                        || from != self.latest_song
                    {
                        return false;
                    }
                    AudioCommand::ObserverLaunch { from, target }
                } else {
                    AudioCommand::Launch(target)
                }
            }
            Mix(change) => {
                if matches!(change, LaneMixAction::Mute(l) | LaneMixAction::Solo(l) if l >= NUM_LANES)
                {
                    return false;
                }
                // Tracker, mixer and controller edits share one end-of-frame mask publication.
                self.lane_mix.apply(change);
                return true;
            }
            Morph(value) => {
                if !value.is_finite() {
                    return false;
                }
                let value = value.clamp(0., 1.);
                self.instruments.performance_morph.live_morph = value;
                self.effective_morph = value;
                AudioCommand::SetMorphValue(value)
            }
            SnapshotA(a) => return self.perform(source, Pair(a, self.feedback().b)),
            SnapshotB(b) => return self.perform(source, Pair(self.feedback().a, b)),
            Pair(a, b) => {
                if usize::from(a.max(b)) >= MAX_MORPH_SNAPSHOTS {
                    return false;
                }
                let morph = &mut self.instruments.performance_morph;
                morph.active_a = a;
                morph.active_b = b;
                AudioCommand::SetMorphPair { a, b }
            }
        };
        self.send_audio(command);
        true
    }

    pub(super) fn publish_morph(&mut self, changes: &crate::morph_ui::MorphUiActions) {
        if changes.value_changed {
            self.perform(
                Source::Manual,
                Action::Morph(self.instruments.performance_morph.live_morph),
            );
        }
        if changes.pair_changed {
            let state = self.feedback();
            self.perform(Source::Manual, Action::Pair(state.a, state.b));
        }
    }

    pub(super) fn performance_controls(&mut self, ui: &mut egui::Ui) {
        let state = self.feedback();
        let mode = if state.playing { "Queue" } else { "Cue" };
        ui.heading(format!("{mode} a pattern"));
        ui.horizontal_wrapped(|ui| {
            let (playing, queued) = (state.song.pattern, state.song.queued);
            ui.monospace(format!("Current {playing:02X}"));
            if let Some(target) = queued {
                let name = match target {
                    LaunchTarget::Chain => "Song".to_owned(),
                    LaunchTarget::Pattern(n) => format!("{n:02X}"),
                };
                ui.colored_label(crate::ui_style::ACCENT_AMBER, format!("Next {name}"));
            }
            if ui
                .add_enabled(
                    !self.chain.as_slice().is_empty(),
                    egui::Button::new(format!("{mode} song")),
                )
                .clicked()
            {
                self.perform(Source::Manual, Action::Launch(LaunchTarget::Chain));
            }
        });
        egui::ScrollArea::vertical()
            .id_salt("performance_patterns")
            .max_height(104.)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for i in 0..self.patterns.len() {
                        let target = LaunchTarget::Pattern(i);
                        let mut pad = egui::Button::new(format!("P{i:02X}"))
                            .selected(i == state.song.pattern);
                        if state.song.queued == Some(target) {
                            pad = pad.fill(crate::ui_style::ACCENT_AMBER_BG);
                        }
                        if ui.add_sized([43., 29.], pad).clicked() {
                            self.perform(Source::Manual, Action::Launch(target));
                        }
                    }
                });
            });
        ui.horizontal_wrapped(|ui| {
            if ui.selectable_label(state.fill, "Fill").clicked() {
                self.perform(Source::Manual, Action::ToggleFill);
            }
            if ui.button("Clear mutes and solos").clicked() {
                self.perform(Source::Manual, Action::Mix(LaneMixAction::Clear));
            }
        });
        for (label, mask, solo) in [("M", state.muted, false), ("S", state.solo, true)] {
            ui.horizontal_wrapped(|ui| {
                for lane in 0..NUM_LANES {
                    let active = mask & (1 << lane) != 0;
                    let button = egui::Button::new(format!("{label}{}", lane + 1)).selected(active);
                    if ui
                        .add_sized([34., 26.], button)
                        .on_hover_text(if solo { "Solo" } else { "Mute" })
                        .clicked()
                    {
                        let action = if solo {
                            LaneMixAction::Solo(lane)
                        } else {
                            LaneMixAction::Mute(lane)
                        };
                        self.perform(Source::Manual, Action::Mix(action));
                    }
                }
            });
        }
        ui.separator();
    }
}
