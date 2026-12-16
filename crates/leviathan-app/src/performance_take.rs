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
    marks: Vec<usize>,
    range: Option<(usize, usize)>,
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

    // Pass numbers stay stable when a last repeat gains motion and splits off.
    pub(crate) fn mark_state(&self) -> Option<bool> {
        if !self.active || self.tracks.is_empty() {
            return None;
        }
        Some(self.marks.last() == Some(&self.chain.passes().count()))
    }

    pub(crate) fn toggle_mark(&mut self) -> bool {
        match self.mark_state() {
            None => return false,
            Some(true) => {
                self.marks.pop();
            }
            Some(false) => self.marks.push(self.chain.passes().count()),
        }
        true
    }

    // (original entry, pattern, clipped overrides). Never split the stored
    // take while editing. A repeated entry only contains identical passes.
    fn selected(&self) -> impl Iterator<Item = (usize, u8, ChainOverrides)> + '_ {
        let (start, end) = self.range.unwrap_or((1, usize::MAX));
        let mut offset = 0;
        self.chain
            .as_slice()
            .iter()
            .enumerate()
            .filter_map(move |(i, &id)| {
                let mut o = self.chain.entry_overrides(i)?;
                let first = offset + 1;
                offset += usize::from(o.repeats);
                let lo = start.max(first);
                let hi = end.min(offset);
                if hi < lo {
                    return None;
                }
                o.repeats = (hi - lo + 1) as u8;
                Some((i, id, o))
            })
    }

    fn review(&mut self, ui: &mut egui::Ui, patterns: &[leviathan_core::Pattern], bpm: f64) {
        let total = self.chain.passes().count();
        if total < 2 {
            return;
        }
        let mut bounds = self.range.unwrap_or((1, total));
        ui.horizontal_wrapped(|ui| {
            ui.label("From pass");
            if ui
                .add(egui::DragValue::new(&mut bounds.0).range(1..=total))
                .changed()
            {
                bounds.1 = bounds.1.max(bounds.0);
            }
            ui.label("through");
            if ui
                .add(egui::DragValue::new(&mut bounds.1).range(1..=total))
                .changed()
            {
                bounds.0 = bounds.0.min(bounds.1);
            }
            if ui.button("All passes").clicked() {
                bounds = (1, total);
            }
            if self.marks.len() >= 2
                && ui
                    .button("Between marks")
                    .on_hover_text(
                        "Select from the first mark through the last, including both passes.",
                    )
                    .clicked()
            {
                bounds = (self.marks[0], *self.marks.last().unwrap());
            }
            if !self.marks.is_empty() {
                ui.menu_button(format!("Marks ({})", self.marks.len()), |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(200.)
                        .show(ui, |ui| {
                            let mut passes = self.chain.passes();
                            let mut previous = 0;
                            for &mark in &self.marks {
                                let id = passes.nth(mark - previous - 1).unwrap().0;
                                previous = mark;
                                if ui.button(format!("Pass {mark}   P{id:02X}")).clicked() {
                                    bounds = (mark, mark);
                                    ui.close_menu();
                                }
                            }
                        });
                });
            }
        });

        let (rect, response) = ui.allocate_exact_size(
            egui::vec2(ui.available_width().max(1.), 38.),
            egui::Sense::click_and_drag(),
        );
        let width = rect.width() / total as f32;
        let at = |x: f32| (((x - rect.left()) / width) as usize + 1).min(total);
        if let Some(pos) = response.interact_pointer_pos() {
            if response.clicked() {
                bounds = (at(pos.x), at(pos.x));
            } else if response.dragged() || response.drag_stopped() {
                if let Some(origin) = ui.input(|i| i.pointer.press_origin()) {
                    let (a, b) = (at(origin.x), at(pos.x));
                    bounds = (a.min(b), a.max(b));
                }
            }
        }
        self.range = (bounds != (1, total)).then_some(bounds);
        let painter = ui.painter_at(rect);
        let v = ui.visuals();
        let mut pass = 0;
        let mut seconds = 0.;
        let hover = response.hover_pos().map(|p| at(p.x));
        for (i, &id) in self.chain.as_slice().iter().enumerate() {
            let o = self.chain.entry_overrides(i).unwrap();
            let changes = self.tracks[i].len() - 1;
            let length = patterns[id as usize].duration_beats() * 60. / bpm;
            for _ in 0..o.repeats {
                let x = rect.left() + pass as f32 * width;
                pass += 1;
                let on = (bounds.0..=bounds.1).contains(&pass);
                let block = egui::Rect::from_min_size(
                    egui::pos2(x, rect.top()),
                    egui::vec2(if width > 4. { width - 1. } else { width }, rect.height()),
                );
                let bg = if on {
                    v.selection.bg_fill
                } else {
                    v.faint_bg_color
                };
                painter.rect_filled(block, 0., bg);
                let color = if on {
                    v.strong_text_color()
                } else {
                    v.weak_text_color()
                };
                if width >= 30. {
                    painter.text(
                        block.center(),
                        egui::Align2::CENTER_CENTER,
                        format!("P{id:02X}"),
                        egui::FontId::monospace(13.),
                        color,
                    );
                }
                if self.marks.binary_search(&pass).is_ok() {
                    painter.rect_filled(
                        egui::Rect::from_center_size(
                            block.center_top() + egui::vec2(0., 3.),
                            egui::vec2(width.clamp(2., 24.), 5.),
                        ),
                        1.,
                        v.warn_fg_color,
                    );
                }
                if changes > 0 {
                    painter.line_segment(
                        [
                            block.left_bottom() - egui::vec2(0., 2.),
                            block.right_bottom() - egui::vec2(0., 2.),
                        ],
                        egui::Stroke::new(2_f32, color),
                    );
                }
                if hover == Some(pass) {
                    painter.rect_stroke(
                        block,
                        0.,
                        egui::Stroke::new(1_f32, color),
                        egui::StrokeKind::Inside,
                    );
                    response.clone().on_hover_text(format!(
                        "Pass {pass} · P{id:02X} · {seconds:.1} s from start\n{changes} changes · scene {} · transpose {:+}\nClick one pass or drag across several.",o.scene,o.transpose));
                }
                seconds += length;
            }
        }
        let beats: f64 = self
            .selected()
            .map(|(_, id, o)| patterns[id as usize].duration_beats() * f64::from(o.repeats))
            .sum();
        let count = bounds.1 - bounds.0 + 1;
        let entries = self.selected().count();
        let unit = if entries == 1 { "entry" } else { "entries" };
        ui.small(format!(
            "Selected {count} of {total}  ·  {:.1} s  ·  {entries} Song {unit}  ·  Underline = gestures",
            beats * 60. / bpm
        ));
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
        for (_, id, settings) in self.selected() {
            if !target.push_with_overrides(id, settings) {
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
        for (i, (original, _, _)) in self.take.selected().enumerate() {
            let track = &self.take.tracks[original];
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
        if self.take.range.is_some() {
            self.chain_status
                .push_str(" · Selection copied. Full take still in Performance.");
        } else {
            self.take.clear();
        }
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
                if let Some(marked) = self.take.mark_state() {
                    if ui
                        .selectable_label(marked, if marked { "Unmark pass" } else { "Mark pass" })
                        .clicked()
                    {
                        self.perform(
                            super::PerformanceSource::Manual,
                            super::PerformanceAction::ToggleMark,
                        );
                    }
                }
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
            self.take.review(ui, &self.patterns, self.bpm);
            ui.small(if self.take.range.is_some() {
                "Song gets a copy of the selection. The full take stays here for this session."
            } else if self.take.chain.passes().count() == 1 {
                "Add this take to Song before saving."
            } else {
                "Drag across passes to keep a section. Add it to Song before saving."
            });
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
            let fits =
                self.take.selected().count() + self.chain.as_slice().len() <= MAX_CHAIN_ENTRIES;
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
    fn range_clips_repeats_on_both_ends_and_checks_remaining_slots() {
        let mut take = Take::default();
        let mut pass = Pass::default();
        let mut base = PatternChain::default();
        take.toggle();
        for id in [1, 1, 1, 2, 2, 2, 3] {
            pass.start(
                SongStatus {
                    pattern: id,
                    ..Default::default()
                },
                253,
                true,
            );
            take.observe(pass, true, &base);
        }
        take.toggle();
        take.range = Some((2, 5));
        for _ in 0..MAX_CHAIN_ENTRIES - 2 {
            assert!(base.push(0));
        }
        let song = take.combine(base).unwrap();
        for index in MAX_CHAIN_ENTRIES - 2..MAX_CHAIN_ENTRIES {
            let o = song.entry_overrides(index).unwrap();
            assert_eq!((o.repeats, o.fill_every, o.mute_mask), (2, 1, 2));
        }
        assert_eq!(take.chain.passes().count(), 7);
        assert!(base.push(0));
        assert!(take.combine(base).is_none());
        take.range = Some((6, 6));
        assert_eq!(take.combine(base).unwrap().passes().last().unwrap().0, 2);
    }

    #[test]
    fn marks_survive_a_gesture_splitting_the_last_repeat() {
        let mut take = Take::default();
        let mut pass = Pass::default();
        let song = PatternChain::default();
        assert!(!take.toggle_mark());
        take.toggle();
        assert!(!take.toggle_mark());
        for n in 1..=3 {
            pass.start(SongStatus::default(), 255, false);
            take.observe(pass, true, &song);
            assert_eq!(take.mark_state(), Some(false));
            if n == 2 {
                assert!(take.toggle_mark());
            }
        }
        take.toggle_mark();
        let state = State {
            morph: 0.75,
            pair: [2, 3],
            fill: true,
            muted: 3,
        };
        pass.update(SongStatus::default(), false, 400, state);
        take.observe(pass, true, &song);
        assert_eq!(take.mark_state(), Some(true));
        take.toggle_mark();
        assert_eq!(take.marks, [2]);
        take.toggle();
        assert!(!take.toggle_mark());
        take.range = Some((3, 3));
        let index = take.selected().next().unwrap().0;
        assert_eq!(take.tracks[index][1].state, state);
        take.clear();
        assert!(take.range.is_none() && take.marks.is_empty());
    }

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
