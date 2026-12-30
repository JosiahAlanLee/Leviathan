use std::path::PathBuf;

use eframe::egui::{self, Key, Modifiers};
use leviathan_core::{
    ChainOverrides, LaunchTarget, Pattern, PatternChain, PlaybackRate, SongStatus, MAX_CHAIN_ENTRIES, NUM_LANES,
    ROWS_PER_PATTERN,
};

use crate::export_ui::ExportUi;
use crate::heavy_ui::HeavyExportUi;
use crate::project::PATTERN_BANK_CAPACITY;

pub enum ProjectAction {
    Open(PathBuf),
    Save(PathBuf),
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(target_os = "android", allow(dead_code))]
enum FileOperation {
    Open,
    Save,
}

struct FileDialog {
    operation: FileOperation,
    path: String,
    focus_path: bool,
}

#[derive(Default)]
pub struct ProjectUi {
    current: Option<PathBuf>,
    dialog: Option<FileDialog>,
    menu_bar_id: Option<egui::Id>,
    status: String,
    failed: bool,
}

impl ProjectUi {
    #[cfg_attr(target_os = "android", allow(dead_code))]
    fn choose(&mut self, operation: FileOperation) {
        let path = match (&self.current, operation) {
            (Some(path), _) => path.to_string_lossy().into_owned(),
            (None, FileOperation::Save) => "untitled.leviathan.json".to_string(),
            (None, FileOperation::Open) => String::new(),
        };
        self.dialog = Some(FileDialog {
            operation,
            path,
            focus_path: true,
        });
    }

    #[cfg_attr(target_os = "android", allow(dead_code))]
    pub fn toolbar_inline(
        &mut self,
        ui: &mut egui::Ui,
        export: &mut ExportUi,
        heavy: &mut HeavyExportUi,
    ) -> Option<ProjectAction> {
        let mut action = None;
        self.menu_bar_id = Some(ui.id());
        let modals_clear =
            self.dialog.is_none() && !export.dialog_open() && !heavy.dialog_open();
        let (open, save_as, save) = if modals_clear {
            ui.input_mut(|input| {
                (
                    input.consume_key(Modifiers::COMMAND, Key::O),
                    input.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::S),
                    input.consume_key(Modifiers::COMMAND, Key::S),
                )
            })
        } else {
            (false, false, false)
        };
        egui::Frame::NONE
            .fill(crate::ui_style::ACCENT_CYAN_DIM)
            .stroke(egui::Stroke::new(1.0_f32, crate::ui_style::ACCENT_CYAN))
            .corner_radius(egui::CornerRadius::same(3))
            .inner_margin(egui::Margin::symmetric(6, 2))
            .show(ui, |ui| {
                ui.label(
                    egui::RichText::new("LEVIATHAN")
                        .monospace()
                        .strong()
                        .size(12.0)
                        .color(egui::Color32::WHITE),
                );
            });
        let mut open_clicked = false;
        let mut save_as_clicked = false;
        ui.menu_button("File", |ui| {
            #[cfg(target_os = "linux")]
            if ui.button("Toggle fullscreen (F11)").clicked() {
                ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("lev-window-toggle"), true));
                ui.ctx().request_repaint();
                ui.close_menu();
            }
            #[cfg(target_os = "linux")]
            ui.menu_button("Window size", |ui| {
                if ui.input(|i| i.viewport().fullscreen == Some(true) || i.viewport().maximized == Some(true)) {
                    ui.label("Leave fullscreen or restore the window first");
                    return;
                }
                for (w, h) in [(960, 600), (1280, 720), (1600, 900)] {
                    if ui.button(format!("{w} × {h}")).clicked() {
                        let size = egui::vec2(w as f32, h as f32);
                        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("lev-window-size"), size));
                        ui.ctx().request_repaint();
                        ui.close_menu();
                    }
                }
            });
            open_clicked = ui.button("Open…").on_hover_text("Ctrl/Cmd+O").clicked();
            save_as_clicked = ui.button("Save As…")
                .on_hover_text("Ctrl/Cmd+Shift+S").clicked();
            if open_clicked || save_as_clicked {
                ui.close_menu();
            }
        });
        let save_clicked = ui.button("Save").on_hover_text("Ctrl/Cmd+S").clicked();
        if open || open_clicked {
            self.choose(FileOperation::Open);
        } else if save_as || save_as_clicked {
            self.choose(FileOperation::Save);
        } else if save || save_clicked {
            if let Some(path) = &self.current {
                action = Some(ProjectAction::Save(path.clone()));
            } else {
                self.choose(FileOperation::Save);
            }
        }
        let name = self.current.as_ref()
            .and_then(|path| path.file_name())
            .map(|name| name.to_string_lossy())
            .unwrap_or_else(|| "Untitled".into());
        ui.label(egui::RichText::new(name).color(crate::ui_style::TEXT_MUTED));
        export.status(ui);
        heavy.status(ui);
        if !self.status.is_empty() {
            if self.failed {
                ui.colored_label(ui.visuals().error_fg_color, &self.status);
            } else {
                ui.small(&self.status);
            }
        }
        action
    }

    #[cfg(not(target_os = "android"))]
    pub fn current_path(&self) -> Option<&std::path::Path> {
        self.current.as_deref()
    }

    pub fn dialog_open(&self) -> bool {
        self.dialog.is_some()
    }

    pub fn menu_open(&self, ctx: &egui::Context) -> bool {
        self.menu_bar_id.is_some_and(|id| egui::menu::BarState::load(ctx, id).is_some())
    }

    pub fn show_dialog(&mut self, ctx: &egui::Context) -> Option<ProjectAction> {
        let dialog = self.dialog.as_mut()?;
        let label = match dialog.operation {
            FileOperation::Open => "Open Project",
            FileOperation::Save => "Save Project",
        };
        let modal = egui::Modal::new(egui::Id::new("project_path")).show(ctx, |ui| {
            ui.heading(label);
            let response = ui.add(
                egui::TextEdit::singleline(&mut dialog.path)
                    .desired_width(400.0)
                    .hint_text("Path to a .leviathan.json file"),
            );
            if std::mem::take(&mut dialog.focus_path) {
                response.request_focus();
            }
            ui.horizontal(|ui| {
                let valid = !dialog.path.trim().is_empty();
                let confirmed = ui.add_enabled(valid, egui::Button::new(label)).clicked()
                    || (valid && ui.input(|input| input.key_pressed(Key::Enter)));
                (confirmed, ui.button("Cancel").clicked())
            })
            .inner
        });
        let (confirmed, cancelled) = modal.inner;
        if confirmed {
            let dialog = self.dialog.take()?;
            let path = PathBuf::from(dialog.path.trim());
            return Some(match dialog.operation {
                FileOperation::Open => ProjectAction::Open(path),
                FileOperation::Save => {
                    let mut path = path.into_os_string();
                    if !path.to_string_lossy().ends_with(".leviathan.json") {
                        path.push(".leviathan.json");
                    }
                    ProjectAction::Save(PathBuf::from(path))
                }
            });
        }
        if cancelled || modal.should_close() {
            self.dialog = None;
        }
        None
    }

    pub fn finish(&mut self, path: PathBuf, verb: &str, result: Result<(), String>) {
        let name = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy();
        match result {
            Ok(()) => {
                self.status = format!("{verb} {name}");
                self.failed = false;
                self.current = Some(path);
            }
            Err(error) => {
                self.status = format!("{name} — {error}");
                self.failed = true;
            }
        }
    }
}

pub enum ArrangementAction {
    SeekSong(leviathan_core::process::Address, bool),
    Audition(usize, Option<usize>),
    ReleaseSection,
    Controls(usize),
    EditChain(crate::chain_edit::Edit),
    ChainHistory(crate::editing_history::Action),
    SetEntryOverrides(usize, ChainOverrides),
    Select(usize),
    MakeUnique(usize),
    OpenSongPattern(usize),
    AddPattern { clone: bool },
    SetLength(usize),
    SetRate(PlaybackRate),
    SetSwing(f32),
    Launch(LaunchTarget),
    AppendToChain,
    PopChain,
    ClearChain,
}

fn rate_label(rate: PlaybackRate) -> &'static str {
    match rate {
        PlaybackRate::Quarter => "¼×",
        PlaybackRate::Half => "½×",
        PlaybackRate::OneX => "1×",
        PlaybackRate::TwoX => "2×",
        PlaybackRate::FourX => "4×",
        PlaybackRate::EightX => "8×",
    }
}

pub fn draw_pattern_bar_inline(
    ui: &mut egui::Ui,
    patterns: &[Pattern],
    selected: usize,
    playing: bool,
) -> Option<ArrangementAction> {
    let mut action = None;
    if ui
        .add_enabled(selected > 0, egui::Button::new("◀"))
        .on_hover_text("Previous pattern")
        .clicked()
    {
        action = Some(ArrangementAction::Select(selected - 1));
    }
    egui::ComboBox::from_id_salt("pattern_bank")
        .width(86.0)
        .selected_text(format!("Pat {selected:02X}"))
        .show_ui(ui, |ui| {
            for index in 0..patterns.len() {
                if ui
                    .selectable_label(index == selected, format!("Pattern {index:02X}"))
                    .clicked()
                {
                    action = Some(ArrangementAction::Select(index));
                }
            }
        });
    if ui
        .add_enabled(selected + 1 < patterns.len(), egui::Button::new("▶"))
        .on_hover_text("Next pattern")
        .clicked()
    {
        action = Some(ArrangementAction::Select(selected + 1));
    }
    let room = patterns.len() < PATTERN_BANK_CAPACITY;
    if ui
        .add_enabled(room, egui::Button::new("+Pat"))
        .on_hover_text("New blank pattern")
        .clicked()
    {
        action = Some(ArrangementAction::AddPattern { clone: false });
    }
    if ui
        .add_enabled(room, egui::Button::new("Clone"))
        .on_hover_text("Clone current pattern")
        .clicked()
    {
        action = Some(ArrangementAction::AddPattern { clone: true });
    }
    let mut rows = patterns[selected].length;
    if ui
        .add(
            egui::DragValue::new(&mut rows)
                .range(1..=ROWS_PER_PATTERN)
                .prefix("Rows "),
        )
        .on_hover_text("Active rows in the selected pattern")
        .changed()
    {
        action = Some(ArrangementAction::SetLength(rows));
    }
    let current_rate = patterns[selected].rate;
    egui::ComboBox::from_id_salt("pattern_rate")
        .width(62.0)
        .selected_text(rate_label(current_rate))
        .show_ui(ui, |ui| {
            for rate in [
                PlaybackRate::Quarter,
                PlaybackRate::Half,
                PlaybackRate::OneX,
                PlaybackRate::TwoX,
                PlaybackRate::FourX,
                PlaybackRate::EightX,
            ] {
                if ui
                    .selectable_label(rate == current_rate, rate_label(rate))
                    .clicked()
                    && rate != current_rate
                {
                    action = Some(ArrangementAction::SetRate(rate));
                }
            }
        });
    let mut swing = patterns[selected].swing * 100.0;
    let orig_swing = swing;
    if ui
        .add(
            egui::DragValue::new(&mut swing)
                .range(50.0..=leviathan_core::MAX_SWING * 100.0)
                .clamp_existing_to_range(false)
                .speed(0.25)
                .max_decimals(1)
                .prefix("Swing ")
                .suffix("%")
                .update_while_editing(false),
        )
        .on_hover_text("Delay odd rows while keeping the pattern length fixed")
        .changed()
        && swing != orig_swing
    {
        action = Some(ArrangementAction::SetSwing(swing / 100.0));
    }
    let launch = if playing { "Queue" } else { "Cue" };
    if ui
        .button(launch)
        .on_hover_text("Queue or cue this pattern")
        .clicked()
    {
        action = Some(ArrangementAction::Launch(LaunchTarget::Pattern(selected)));
    }
    action
}

type SongMenus = (u64, [Option<egui::Id>; MAX_CHAIN_ENTRIES]);

pub fn song_menu_open(ctx: &egui::Context) -> bool {
    let key = egui::Id::new(("song_entry_menus", ctx.viewport_id()));
    let pass = ctx.cumulative_pass_nr();
    ctx.data(|data| data.get_temp::<SongMenus>(key)).is_some_and(|(drawn, ids)| {
        drawn <= pass && pass - drawn <= 1 && ids.iter().flatten()
            .any(|id| egui::menu::BarState::load(ctx, *id).is_some())
    })
}

pub fn draw_song(
    ui: &mut egui::Ui,
    patterns: &[Pattern],
    selected: usize,
    chain: &PatternChain,
    status: SongStatus,
    playing: bool,
    editable: bool,
    history: &crate::editing_history::History<PatternChain>,
    edit_status: &str,
    scenes: &mut crate::scenes::Bank,
    bpm: f64,
    phase: f32,
    timeline: &mut crate::scenes::timeline::State,
    sources: crate::scenes::timeline::Sources<'_>,
) -> Option<ArrangementAction> {
    use crate::chain_edit::Edit;
    use crate::editing_history::{self, Action, Scope};
    editing_history::mark_interaction(ui, Scope::Song);
    let entries = chain.as_slice();
    let mut action = None;
    ui.heading("Song chain");
    ui.horizontal_wrapped(|ui| {
        for (label, next, command) in [
            ("Undo chain", history.undo_label(), Action::Undo),
            ("Redo chain", history.redo_label(), Action::Redo),
        ] {
            if ui.add_enabled(editable && next.is_some(), egui::Button::new(label))
                .on_hover_text(next.unwrap_or("No chain edits in this direction")).clicked()
            {
                editing_history::set_scope(ui.ctx(), Scope::Song);
                action = Some(ArrangementAction::ChainHistory(command));
            }
        }
        if ui.selectable_label(editing_history::scope(ui.ctx()) == Scope::Song,
            "Ctrl/Cmd+Z: Song").on_hover_text("Target chain history for keyboard undo").clicked()
        {
            editing_history::set_scope(ui.ctx(), Scope::Song);
        }
    });
    if !editable {
        ui.small("Pause playback to edit the chain or use chain undo / redo.");
    }
    if let Some(change) = crate::song_patterns::tools(
        ui, patterns, chain, timeline.selected.min(entries.len().saturating_sub(1)), editable,
    ) {
        action = Some(change);
    }
    if !edit_status.is_empty() { ui.small(edit_status); }
    ui.horizontal_wrapped(|ui| {
        let launch = if playing { "Queue Chain" } else { "Cue Chain" };
        if ui
            .add_enabled(!entries.is_empty(), egui::Button::new(launch))
            .on_hover_text(
                "Start at the first chain entry, or queue it at the next pattern boundary",
            )
            .clicked()
        {
            action = Some(ArrangementAction::Launch(LaunchTarget::Chain));
        }
        if ui
            .add_enabled(
                editable && entries.len() < MAX_CHAIN_ENTRIES,
                egui::Button::new(format!("Add {selected:02X}")),
            )
            .clicked()
        {
            action = Some(ArrangementAction::AppendToChain);
        }
        if ui
            .add_enabled(editable && !entries.is_empty(), egui::Button::new("Remove Last"))
            .clicked()
        {
            action = Some(ArrangementAction::PopChain);
        }
        if ui
            .add_enabled(editable && !entries.is_empty(), egui::Button::new("Clear chain"))
            .clicked()
        {
            action = Some(ArrangementAction::ClearChain);
        }
    });
    let mut menu_ids = [None; MAX_CHAIN_ENTRIES];
    let menu_key = egui::Id::new(("song_entry_menus", ui.ctx().viewport_id()));
    let pass = ui.ctx().cumulative_pass_nr();
    ui.ctx().data_mut(|data| data.insert_temp(menu_key, (pass, menu_ids)));
    if entries.is_empty() {
        ui.label("Add a pattern to start the chain.");
        return action;
    }
    if let Some(change) = timeline.draw(ui, patterns, chain, status, editable, bpm, phase, scenes, sources) {
        action = Some(change);
    }
    if let Some((entry, overrides)) = scenes.draw(ui, patterns, chain, timeline.selected, editable, bpm) {
        action = Some(ArrangementAction::SetEntryOverrides(entry, overrides));
    }
    let mut total = 0.0;
    egui::Grid::new("song_entries")
        .striped(true)
        .show(ui, |ui| {
            ui.strong("Entry");
            ui.strong("Pattern");
            ui.strong("Starts (beat)");
            ui.strong("Beats");
            ui.strong("Entry actions / settings");
            ui.end_row();
            for (entry, &id) in entries.iter().enumerate() {
                let index = usize::from(id);
                let Some(pattern) = patterns.get(index) else {
                    continue;
                };
                let current = status.chain_entry == Some(entry);
                ui.monospace(format!(
                    "{}{:02}",
                    if current { "▶ " } else { "  " },
                    entry + 1
                ));
                if ui
                    .selectable_label(index == selected, format!("{id:02X}"))
                    .on_hover_text("Select this pattern for editing")
                    .clicked()
                {
                    action = Some(ArrangementAction::Select(index));
                }
                ui.monospace(format!("{total:.2}"));
                let before = chain.entry_overrides(entry).unwrap_or_default();
                let length = pattern.duration_beats() * f64::from(before.repeats);
                ui.monospace(format!("{length:.2}"));
                let mut overrides = before;
                ui.push_id(entry, |ui| {
                    let mut caption = String::new();
                    if before.repeats > 1 { caption = format!("×{}", before.repeats); }
                    if before.fill_every != 0 {
                        if !caption.is_empty() { caption.push_str(" · "); }
                        caption.push_str(&format!("FILL /{}", before.fill_every));
                    }
                    if before.fill_last {
                        if !caption.is_empty() { caption.push_str(" · "); }
                        caption.push_str("FILL last");
                    }
                    if before.transpose != 0 || before.mute_mask != 0 {
                        if !caption.is_empty() { caption.push_str(" · "); }
                        caption.push_str(&format!("{:+} st · {} muted", before.transpose, before.mute_mask.count_ones()));
                    }
                    if before.gestures != 0 { caption.push_str(" Motion"); }
                    if before == ChainOverrides::default() { caption = "Entry…".into(); }
                    ui.add_enabled_ui(editable, |ui| {
                        menu_ids[entry] = Some(ui.id());
                        ui.menu_button(caption, |ui| {
                            for (label, enabled, edit) in [
                                ("Move up", entry > 0, Edit::Move { from: entry, to: entry.saturating_sub(1) }),
                                ("Move down", entry + 1 < entries.len(), Edit::Move { from: entry, to: entry + 1 }),
                                ("Insert selected pattern before", entries.len() < MAX_CHAIN_ENTRIES, Edit::Insert { at: entry, pattern: selected as u8 }),
                                ("Duplicate entry", entries.len() < MAX_CHAIN_ENTRIES, Edit::Duplicate(entry)),
                                ("Remove entry", true, Edit::Remove(entry)),
                            ] {
                                if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
                                    action = Some(ArrangementAction::EditChain(edit));
                                    ui.close_menu();
                                }
                            }
                            ui.separator();
                            if overrides.gestures != 0 && ui.button("Remove performance gestures").clicked() {
                                overrides.gestures = 0;
                                ui.close_menu();
                            }
                            ui.add(egui::DragValue::new(&mut overrides.repeats)
                                .range(1..=leviathan_core::MAX_PASSES).prefix("Passes ").update_while_editing(false))
                                .on_hover_text("Total plays of this pattern, including the first.");
                            if overrides.fill_every > overrides.repeats { overrides.fill_every = 0; }
                            ui.checkbox(&mut overrides.fill_last, "FILL on last pass");
                            ui.add(egui::DragValue::new(&mut overrides.fill_every)
                                .range(0..=overrides.repeats).prefix("FILL every ").suffix(" passes").update_while_editing(false))
                                .on_hover_text("0 turns off the interval. 2 fills passes 2, 4, 6…");
                            ui.small("0 = interval off. Set note conditions to FILL or !FILL.");
                            let fills = (1..=overrides.repeats).filter(|&n| overrides.fills(n))
                                .map(|n| n.to_string()).collect::<Vec<_>>();
                            if !fills.is_empty() { ui.label(format!("FILL passes  {}", fills.join(", "))); }
                            ui.separator();
                            ui.add(egui::DragValue::new(&mut overrides.transpose).range(-48..=48)
                                .prefix("Transpose ").suffix(" st").update_while_editing(false));
                            for lane in 0..NUM_LANES {
                                let bit = 1 << lane;
                                let mut muted = overrides.mute_mask & bit != 0;
                                if ui.checkbox(&mut muted, format!("Mute lane {} hits", lane + 1)).changed() {
                                    overrides.mute_mask ^= bit;
                                }
                            }
                        });
                    });
                });
                if overrides != before {
                    action = Some(ArrangementAction::SetEntryOverrides(entry, overrides));
                }
                ui.end_row();
                total += length;
            }
        });
    ui.small(format!("{} entries · {total:.2} beats", entries.len()));
    ui.ctx().data_mut(|data| data.insert_temp(menu_key, (pass, menu_ids)));
    action
}
