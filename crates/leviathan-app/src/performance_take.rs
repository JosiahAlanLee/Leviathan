//! Capture sparse changes delivered by the audio clock, including identical
//! pattern repeats. A sequence gap closes the take instead of guessing.
use super::{Deck, LeviathanApp};
use crate::gestures::{Bank, Point, State, MAX_POINTS};
use eframe::egui;
use leviathan_core::{ChainOverrides, PatternChain, SongStatus, MAX_CHAIN_ENTRIES, MAX_PASSES};

#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub(crate) struct Pass {
    serial: u64,
    song: SongStatus,
    start: bool,
    point: Point,
}
impl Pass {
    #[cfg(test)]
    pub fn start(&mut self, song: SongStatus, audible: u8, fill: bool) {
        self.update(
            song,
            true,
            0,
            State::resolve(None, 0., [0, 1], audible, fill),
        );
    }
    pub fn update(&mut self, song: SongStatus, start: bool, tick: u32, mut state: State) -> bool {
        state.fill |= song.auto_fill;
        if !start && state == self.point.state {
            return false;
        }
        self.serial = self.serial.wrapping_add(1);
        self.song = song;
        self.start = start;
        self.point = Point {
            at: if start { 0 } else { tick },
            state,
        };
        true
    }
}

#[derive(Default)]
pub(crate) struct Take {
    last: u64,
    pub active: bool,
    running: bool,
    chain: PatternChain,
    tracks: Bank,
    points: usize,
    warning: Option<&'static str>,
    confirm: bool,
}

impl Take {
    pub fn toggle(&mut self) -> bool {
        if !self.active && !self.chain.as_slice().is_empty() {
            return false;
        }
        self.active = !self.active;
        self.running = false;
        self.warning = None;
        true
    }

    pub fn observe(&mut self, pass: Pass, playing: bool, song: &PatternChain) {
        let delta = pass.serial.wrapping_sub(self.last);
        self.last = pass.serial;
        if !self.active {
            return;
        }
        if delta > 1 {
            self.stop("Missed a performance event. Capture stopped at the last reliable change.");
            return;
        }
        if delta == 1 && (pass.start || !self.tracks.is_empty()) {
            if self.points >= MAX_POINTS {
                self.stop("Gesture limit reached. Capture stopped.");
                return;
            }
            if pass.start {
                let mut settings = pass
                    .song
                    .chain_entry
                    .and_then(|i| song.entry_overrides(i))
                    .unwrap_or_default();
                settings.gestures = 0;
                settings.mute_mask |= pass.point.state.muted;
                settings.repeats = 1;
                settings.fill_every = u8::from(pass.point.state.fill);
                settings.fill_last = false;
                if !self.push(pass.song.pattern as u8, settings, pass.point) {
                    self.stop("Take full. Kept the first 64 entries.");
                }
            } else if !self.change(pass, song) {
                self.stop("Cannot fit this gesture. Capture stopped.");
            }
        }
        if !playing && (self.running || delta != 0) {
            self.active = false;
        }
        self.running = playing;
    }

    fn stop(&mut self, message: &'static str) {
        self.active = false;
        self.warning = Some(message);
    }

    fn change(&mut self, pass: Pass, song: &PatternChain) -> bool {
        let mut i = self.tracks.len() - 1;
        let mut o = self.chain.entry_overrides(i).unwrap();
        if o.repeats > 1 {
            // Only the latest iteration acquired a gesture.
            if i + 1 >= MAX_CHAIN_ENTRIES {
                return false;
            }
            o.repeats -= 1;
            self.chain.set_entry_overrides(i, o);
            o.repeats = 1;
            self.chain.push_with_overrides(pass.song.pattern as u8, o);
            self.tracks.push(vec![self.tracks[i][0]]);
            i += 1;
        }
        let track = &mut self.tracks[i];
        if pass.point.at < track.last().unwrap().at {
            return false;
        }
        if pass.point.at == track.last().unwrap().at {
            *track.last_mut().unwrap() = pass.point;
        } else {
            track.push(pass.point);
        }
        // Leave the original chain mute in place. Live switches now belong to the track.
        o.mute_mask = pass
            .song
            .chain_entry
            .and_then(|j| song.entry_overrides(j))
            .map_or(0, |s| s.mute_mask);
        o.fill_every = 0;
        self.chain.set_entry_overrides(i, o);
        self.points += 1;
        true
    }

    fn push(&mut self, id: u8, settings: ChainOverrides, point: Point) -> bool {
        let entries = self.chain.as_slice();
        if entries.last() == Some(&id) {
            let i = entries.len() - 1;
            let mut prev = self.chain.entry_overrides(i).unwrap();
            if self.tracks[i].as_slice() == [point]
                && prev.repeats < MAX_PASSES
                && (ChainOverrides { repeats: 1, ..prev }) == settings
            {
                prev.repeats += 1;
                self.chain.set_entry_overrides(i, prev);
                return true;
            }
        }
        if !self.chain.push_with_overrides(id, settings) {
            return false;
        }
        self.tracks.push(vec![point]);
        self.points += 1;
        true
    }

    fn clear(&mut self) {
        *self = Self {
            last: self.last,
            ..Default::default()
        };
    }

    fn combine(&self, mut target: PatternChain) -> Option<PatternChain> {
        if self.active || self.chain.as_slice().is_empty() {
            return None;
        }
        for (i, &id) in self.chain.as_slice().iter().enumerate() {
            if !target.push_with_overrides(id, self.chain.entry_overrides(i)?) {
                return None;
            }
        }
        Some(target)
    }
}

impl LeviathanApp {
    pub(super) fn commit_take(&mut self, append: bool) {
        if !self.chain_editable() {
            return;
        }
        let base = if append {
            self.chain
        } else {
            PatternChain::default()
        };
        let Some(mut after) = self.take.combine(base) else {
            return;
        };
        let first = self.take.tracks[0][0].state;
        let moving = self
            .take
            .tracks
            .iter()
            .flatten()
            .any(|p| p.state.morph != first.morph || p.state.pair != first.pair);
        let mut bank = self.instruments.gestures.clone();
        for (i, track) in self.take.tracks.iter().enumerate() {
            if track.len() == 1 && !moving {
                continue;
            }
            let index = base.as_slice().len() + i;
            let mut o = after.entry_overrides(index).unwrap();
            let tracks = std::sync::Arc::make_mut(&mut bank);
            tracks.push(track.clone());
            o.gestures = tracks.len() as u32;
            after.set_entry_overrides(index, o);
        }
        if crate::gestures::validate(&bank, &after).is_err() {
            self.take.warning =
                Some("Combined song exceeds the gesture limit. Try replacing instead.");
            return;
        }
        if !std::sync::Arc::ptr_eq(&bank, &self.instruments.gestures) {
            self.instruments.gestures = bank.clone();
            self.send_audio(super::AudioCommand::SetGestures(bank));
        }
        let label = if append {
            "Append take"
        } else {
            "Use take as song"
        };
        self.chain_history.finish();
        self.chain_history
            .observe(&self.chain, &after, label.into(), false);
        self.chain = after;
        self.chain_status = label.into();
        self.publish_chain_edit();
        self.take.clear();
        self.deck = Deck::Song;
    }

    pub(super) fn draw_take(&mut self, ui: &mut egui::Ui) {
        let count = self.take.chain.as_slice().len();
        let active = self.take.active;
        ui.horizontal_wrapped(|ui| {
            if active || count == 0 {
                if ui
                    .button(if active {
                        "Stop take"
                    } else {
                        "Capture performance"
                    })
                    .clicked()
                {
                    self.perform(
                        super::PerformanceSource::Manual,
                        super::PerformanceAction::ToggleTake,
                    );
                }
            }
            if count > 0 {
                let passes = self.take.chain.passes().count();
                let unit = if passes == 1 { "pass" } else { "passes" };
                ui.strong(format!(
                    "Take · {passes} {unit} · {count}/{MAX_CHAIN_ENTRIES} entries"
                ));
            } else {
                ui.small(if active {
                    "Waiting for the next pattern start"
                } else {
                    "Build a song as you play"
                });
            }
        });
        if let Some(warning) = self.take.warning {
            ui.colored_label(ui.visuals().warn_fg_color, warning);
        }
        if count == 0 {
            return;
        }
        egui::ScrollArea::horizontal()
            .id_salt("take-order")
            .stick_to_right(true)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    for (i, id) in self.take.chain.as_slice().iter().enumerate() {
                        let o = self.take.chain.entry_overrides(i).unwrap();
                        let fill = if o.fill_every > 0 { " F" } else { "" };
                        let muted = (0..8)
                            .filter(|lane| o.mute_mask & (1 << lane) != 0)
                            .map(|lane| (lane + 1).to_string())
                            .collect::<Vec<_>>()
                            .join(",");
                        let mix = if muted.is_empty() {
                            String::new()
                        } else {
                            format!(" M{muted}")
                        };
                        let changes = self.take.tracks[i].len() - 1;
                        let motion = if changes > 0 {
                            format!(" · {changes} changes")
                        } else {
                            String::new()
                        };
                        ui.monospace(format!("{id:02X} ×{}{fill}{mix}{motion}", o.repeats))
                            .on_hover_text(format!(
                                "F means Fill · M lists muted lanes · transpose {:+} · scene {}",
                                o.transpose, o.scene
                            ));
                        ui.separator();
                    }
                });
            });
        if active {
            return;
        }
        if self.chain_editable() {
            ui.small("Add the take to Song before saving. Unused takes disappear on project load.");
            if self.lane_mix.audible_mask() != u8::MAX || self.fill_active {
                ui.small("Live mutes, solos and Fill still apply during playback.");
                if ui.button("Clear live mutes, solos and Fill").clicked() {
                    self.perform(
                        super::PerformanceSource::Manual,
                        super::PerformanceAction::Mix(crate::lane_mix::LaneMixAction::Clear),
                    );
                    self.set_fill(false);
                }
            }
        } else {
            ui.small("Pause playback to add this take to Song.");
        }
        if self.take.confirm {
            ui.horizontal_wrapped(|ui| {
                if ui.button("Discard take").clicked() {
                    self.take.clear();
                }
                if ui.button("Keep").clicked() {
                    self.take.confirm = false;
                }
            });
            return;
        }
        ui.horizontal_wrapped(|ui| {
            let fits = count + self.chain.as_slice().len() <= MAX_CHAIN_ENTRIES;
            let ready = self.chain_editable();
            if !self.chain.as_slice().is_empty()
                && ui
                    .add_enabled(ready && fits, egui::Button::new("Append to song"))
                    .on_disabled_hover_text(if fits {
                        "Pause first"
                    } else {
                        "More than 64 entries"
                    })
                    .clicked()
            {
                self.commit_take(true);
                return;
            }
            let label = if self.chain.as_slice().is_empty() {
                "Use as song"
            } else {
                "Replace song"
            };
            if ui
                .add_enabled(ready, egui::Button::new(label))
                .on_hover_text("Undo in Song to restore the previous chain.")
                .clicked()
            {
                self.commit_take(false);
                return;
            }
            if ui.button("Discard…").clicked() {
                self.take.confirm = true;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn take_keeps_actual_passes_and_boundary_mix() {
        let mut song = PatternChain::default();
        song.push_with_overrides(
            2,
            ChainOverrides {
                repeats: 3,
                fill_last: true,
                scene: 4,
                transpose: -5,
                mute_mask: 1,
                ..Default::default()
            },
        );
        let mut take = Take::default();
        let mut pass = Pass::default();
        pass.start(SongStatus::default(), 255, false);
        take.observe(pass, true, &song);
        take.toggle();
        take.observe(pass, true, &song);
        assert!(take.chain.as_slice().is_empty());
        for i in 1..=3 {
            pass.start(
                SongStatus {
                    pattern: 2,
                    chain_entry: Some(0),
                    chain_pass: i,
                    auto_fill: i == 3,
                    queued: None,
                    section: None,
                },
                253,
                false,
            );
            take.observe(pass, true, &song);
            take.observe(pass, true, &song);
        }
        take.observe(pass, false, &song);
        assert!(!take.active);
        assert!(!take.toggle());
        assert_eq!(take.chain.as_slice(), &[2, 2]);
        let first = take.chain.entry_overrides(0).unwrap();
        assert_eq!(
            (first.repeats, first.scene, first.transpose, first.mute_mask),
            (2, 4, -5, 3)
        );
        assert_eq!(
            take.chain
                .passes()
                .map(|(_, o, n)| o.fills(n))
                .collect::<Vec<_>>(),
            [false, false, true]
        );
        assert_eq!(take.combine(song).unwrap().as_slice(), &[2, 2, 2]);
    }

    #[test]
    fn take_limits_repeats_and_detects_missing_events() {
        let mut take = Take::default();
        let song = PatternChain::default();
        let mut pass = Pass::default();
        take.toggle();
        for _ in 0..17 {
            pass.start(SongStatus::default(), 255, true);
            take.observe(pass, true, &song);
        }
        assert_eq!(take.chain.as_slice(), &[0, 0]);
        assert_eq!(take.chain.passes().count(), 17);
        pass.serial += 2;
        take.observe(pass, true, &song);
        assert!(!take.active && take.warning.is_some());
        assert_eq!(take.chain.passes().count(), 17);
        take.clear();
        take.toggle();
        for i in 0..=MAX_CHAIN_ENTRIES {
            pass.start(
                SongStatus {
                    pattern: i,
                    ..Default::default()
                },
                255,
                false,
            );
            take.observe(pass, true, &song);
        }
        assert!(!take.active && take.warning.is_some());
        let mut other = PatternChain::default();
        other.push(3);
        assert!(take.combine(other).is_none());
        assert_eq!(
            take.combine(song).unwrap().as_slice().len(),
            MAX_CHAIN_ENTRIES
        );
    }
}
