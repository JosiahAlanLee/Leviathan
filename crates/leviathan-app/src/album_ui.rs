// SPDX-License-Identifier: BSD-3-Clause
//! Desktop window that queues rendered WAVs into an album and publishes it
//! through Imprint in two confirmed steps: an offline preview, then the upload.
use std::path::{Path, PathBuf};
use std::time::Duration;

use eframe::egui;

use crate::album::{self, Album, Job, Preview, Progress};

pub struct AlbumUi {
    pub open: bool,
    folder: String,
    opened: Option<PathBuf>,
    album: Album,
    add_path: String,
    /// Asked for at every preview and never written to disk.
    did: String,
    confirmed: bool,
    /// Whether a usable Imprint was found. Checked when a folder is opened.
    imprint: Option<bool>,
    job: Option<Job>,
    progress: Progress,
    message: Option<String>,
}

impl Default for AlbumUi {
    fn default() -> Self {
        Self {
            open: false,
            folder: "leviathan-album".into(),
            opened: None,
            album: Album::default(),
            add_path: String::new(),
            did: String::new(),
            confirmed: false,
            imprint: None,
            job: None,
            progress: Progress::default(),
            message: None,
        }
    }
}

enum Edit {
    Up(usize),
    Down(usize),
    Remove(usize),
}

enum Step {
    Preview,
    Publish(Preview),
    Discard,
}

fn clock(seconds: u64) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

impl AlbumUi {
    pub fn poll(&mut self, ctx: &egui::Context) {
        let Some(job) = &self.job else { return };
        for line in job.drain() {
            self.progress.apply(line);
        }
        if job.is_finished() {
            if let Some(job) = self.job.take() {
                for line in job.drain() {
                    self.progress.apply(line);
                }
                if let Err(error) = job.finish() {
                    self.progress.error.get_or_insert(error.to_string());
                }
            }
        } else {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    pub fn draw(&mut self, ctx: &egui::Context, last_export: Option<&Path>) {
        if !self.open {
            return;
        }
        let mut open = true;
        egui::Window::new("Album").open(&mut open).default_width(600.0).show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| self.contents(ui, last_export));
        });
        self.open = open;
    }

    fn open_folder(&mut self) {
        let folder = PathBuf::from(self.folder.trim());
        match Album::open(&folder) {
            Ok(album) => {
                self.album = album;
                self.opened = Some(folder);
                self.progress = Progress::default();
                self.confirmed = false;
                self.message = None;
                self.imprint = Some(album::available(&album::program()));
            }
            Err(error) => self.message = Some(format!("Could not open the album folder: {error}")),
        }
    }

    /// An edit makes any earlier preview describe a different album.
    fn changed(&mut self, folder: &Path) {
        if let Err(error) = self.album.save(folder) {
            self.message = Some(format!("Could not save the album: {error}"));
        }
        if self.progress.preview.is_some() || self.progress.published.is_some() {
            self.progress = Progress::default();
            self.message = Some("The album changed. Prepare a new preview.".into());
        }
        self.confirmed = false;
    }

    fn start(&mut self, step: Step, folder: &Path) {
        self.message = None;
        let job = match step {
            Step::Discard => {
                self.progress = Progress::default();
                self.confirmed = false;
                return;
            }
            Step::Preview => {
                self.progress = Progress::default();
                self.confirmed = false;
                let did = std::mem::take(&mut self.did);
                self.album.stage(folder).and_then(|staged| Job::preview(album::program(), &staged, &did))
            }
            Step::Publish(preview) => {
                self.progress = Progress { preview: Some(preview.clone()), ..Progress::default() };
                Job::publish(album::program(), &preview.plan, &preview.sha256)
            }
        };
        match job {
            Ok(job) => self.job = Some(job),
            Err(error) => self.progress.error = Some(error.to_string()),
        }
    }

    fn contents(&mut self, ui: &mut egui::Ui, last_export: Option<&Path>) {
        let busy = self.job.is_some();
        ui.label("Queue rendered WAVs into an album folder, then publish it through Imprint.");
        ui.horizontal(|ui| {
            ui.label("Album folder");
            ui.add_enabled(!busy, egui::TextEdit::singleline(&mut self.folder).desired_width(320.0));
            if ui.add_enabled(!busy && !self.folder.trim().is_empty(), egui::Button::new("Open or create")).clicked() {
                self.open_folder();
            }
        });
        if let Some(message) = &self.message {
            ui.colored_label(ui.visuals().warn_fg_color, message);
        }
        let Some(folder) = self.opened.clone() else { return };
        ui.small(format!("Editing {}", folder.display()));
        ui.separator();

        let mut changed = false;
        let mut edit = None;
        let mut add = None;
        ui.add_enabled_ui(!busy, |ui| {
            egui::Grid::new("album_text").num_columns(2).show(ui, |ui| {
                for (label, value, hint) in [
                    ("Title", &mut self.album.title, ""),
                    ("Artist", &mut self.album.artist, ""),
                    ("Tags", &mut self.album.tags, "comma separated, optional"),
                    ("Cover", &mut self.album.cover, "path to a PNG or JPEG, optional"),
                    ("Notes", &mut self.album.notes, "preview page only, optional"),
                ] {
                    ui.label(label);
                    changed |= ui.add(egui::TextEdit::singleline(value).hint_text(hint).desired_width(380.0)).changed();
                    ui.end_row();
                }
            });
            ui.add_space(4.0);
            let count = self.album.tracks.len();
            for (index, track) in self.album.tracks.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.monospace(format!("{:02}", index + 1));
                    changed |= ui.add(egui::TextEdit::singleline(&mut track.title).hint_text("Title").desired_width(170.0)).changed();
                    changed |= ui
                        .add(egui::TextEdit::singleline(&mut track.description).hint_text("Description, optional").desired_width(190.0))
                        .on_hover_text(&track.file)
                        .changed();
                    if ui.add_enabled(index > 0, egui::Button::new("Up")).clicked() {
                        edit = Some(Edit::Up(index));
                    }
                    if ui.add_enabled(index + 1 < count, egui::Button::new("Down")).clicked() {
                        edit = Some(Edit::Down(index));
                    }
                    if ui.button("Remove").clicked() {
                        edit = Some(Edit::Remove(index));
                    }
                });
            }
            ui.horizontal(|ui| {
                if let Some(path) = last_export {
                    let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
                    if ui.button(format!("Add last export ({name})")).clicked() {
                        add = Some(path.to_path_buf());
                    }
                }
                ui.add(egui::TextEdit::singleline(&mut self.add_path).hint_text("path to a rendered .wav").desired_width(220.0));
                if ui.add_enabled(!self.add_path.trim().is_empty(), egui::Button::new("Add WAV")).clicked() {
                    add = Some(PathBuf::from(self.add_path.trim()));
                }
            });
        });
        match edit {
            Some(Edit::Up(index)) => self.album.tracks.swap(index, index - 1),
            Some(Edit::Down(index)) => self.album.tracks.swap(index, index + 1),
            // The WAV stays in the album's tracks folder.
            Some(Edit::Remove(index)) => drop(self.album.tracks.remove(index)),
            None => {}
        }
        changed |= edit.is_some();
        if let Some(path) = add {
            match self.album.add(&folder, &path) {
                Ok(()) => {
                    self.add_path.clear();
                    changed = true;
                }
                Err(error) => self.message = Some(format!("Could not add {}: {error}", path.display())),
            }
        }
        if changed {
            self.changed(&folder);
        }

        ui.separator();
        ui.heading("Publish");
        if self.imprint != Some(true) {
            ui.label("Imprint with --json and --meta was not found. Install it from the Imprint repository with cargo install, or set LEVIATHAN_IMPRINT to its path.");
            if ui.button("Check again").clicked() {
                self.imprint = Some(album::available(&album::program()));
            }
            return;
        }
        if busy {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(&self.progress.status);
            });
            if let Some(fraction) = self.progress.fraction {
                ui.add(egui::ProgressBar::new(fraction).desired_width(300.0));
            }
        }
        for note in &self.progress.notes {
            ui.add(egui::Label::new(egui::RichText::new(note).small()).selectable(true));
        }
        if let Some(error) = &self.progress.error {
            ui.colored_label(ui.visuals().error_fg_color, format!("Imprint: {error}"));
        }
        if let Some(uri) = &self.progress.published {
            ui.label("Published and read back from your server.");
            ui.add(egui::Label::new(uri).selectable(true));
            ui.small("Keep the release folder. plyr.fm lists new records on its own schedule.");
            return;
        }

        let mut step = None;
        match self.progress.preview.clone() {
            None => {
                ui.label("Account DID (did:plc:… or did:web:…). Asked for each time and not stored.");
                ui.add_enabled(!busy, egui::TextEdit::singleline(&mut self.did).hint_text("did:plc:").desired_width(380.0));
                let problem = self.album.problem();
                if let Some(problem) = problem {
                    ui.small(problem);
                }
                let ready = !busy && problem.is_none() && self.did.trim().starts_with("did:");
                if ui.add_enabled(ready, egui::Button::new("Prepare preview")).clicked() {
                    step = Some(Step::Preview);
                }
                ui.small("Encodes the MP3s and builds a preview page in a new release folder. Nothing is uploaded.");
            }
            Some(preview) => {
                ui.label(format!("Preview of {}", preview.album));
                for (index, (title, artist, seconds)) in preview.tracks.iter().enumerate() {
                    ui.monospace(format!("{:02}  {title} · {artist} · {}", index + 1, clock(*seconds)));
                }
                ui.label("Listen to the preview page before publishing:");
                ui.add(egui::Label::new(preview.plan.join("site").join("index.html").display().to_string()).selectable(true));
                ui.small(format!("Plan SHA-256 {}", preview.sha256));
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    "Publishing is public. Imprint only creates records, so a typo cannot be corrected from here.",
                );
                ui.add_enabled(!busy, egui::Checkbox::new(&mut self.confirmed, "I listened to the preview and checked every title."));
                ui.horizontal(|ui| {
                    let label = if self.progress.error.is_some() { "Retry publishing" } else { "Publish publicly" };
                    if ui.add_enabled(!busy && self.confirmed, egui::Button::new(label)).clicked() {
                        step = Some(Step::Publish(preview));
                    }
                    if ui.add_enabled(!busy, egui::Button::new("Discard preview")).clicked() {
                        step = Some(Step::Discard);
                    }
                });
                ui.small("Publishing opens your browser to sign in. A retry with the same plan continues where it stopped.");
            }
        }
        if let Some(step) = step {
            self.start(step, &folder);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(ui: &mut AlbumUi) -> String {
        let ctx = egui::Context::default();
        let mut seen = String::new();
        // Two passes: egui sizes a new window on the first.
        for _ in 0..2 {
            let output = ctx.run(egui::RawInput::default(), |ctx| ui.draw(ctx, None));
            seen = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) => Some(text.galley.text().to_string()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n");
        }
        seen
    }

    fn opened() -> AlbumUi {
        AlbumUi {
            open: true,
            opened: Some(std::env::temp_dir().join("leviathan-album-ui-test-unused")),
            imprint: Some(true),
            album: Album {
                title: "Deep Water".into(),
                artist: "Pattern Loading".into(),
                tracks: vec![album::Track { file: "a.wav".into(), title: "One".into(), description: String::new() }],
                ..Album::default()
            },
            ..AlbumUi::default()
        }
    }

    #[test]
    fn closed_window_draws_nothing_and_a_new_one_asks_for_a_folder() {
        let mut ui = AlbumUi::default();
        assert_eq!(texts(&mut ui), "");
        ui.open = true;
        let seen = texts(&mut ui);
        assert!(seen.contains("Open or create"));
        assert!(!seen.contains("Prepare preview"), "nothing can be published before a folder is open");
    }

    #[test]
    fn missing_imprint_is_explained_instead_of_offering_to_publish() {
        let mut ui = opened();
        ui.imprint = Some(false);
        let seen = texts(&mut ui);
        assert!(seen.contains("LEVIATHAN_IMPRINT"));
        assert!(!seen.contains("Prepare preview"));
    }

    #[test]
    fn preview_shows_what_will_be_public_and_an_edit_withdraws_it() {
        let mut ui = opened();
        let seen = texts(&mut ui);
        assert!(seen.contains("Prepare preview") && seen.contains("not stored"));
        assert!(!seen.contains("Publish publicly"), "publishing is only offered for a reviewed preview");

        let preview = Preview {
            plan: PathBuf::from("album/release-01/plan"),
            sha256: "abc123".into(),
            album: "Deep Water".into(),
            tracks: vec![("One".into(), "Pattern Loading".into(), 125)],
        };
        ui.progress.preview = Some(preview.clone());
        let seen = texts(&mut ui);
        assert!(seen.contains("01  One · Pattern Loading · 2:05"));
        assert!(seen.contains("abc123") && seen.contains("cannot be corrected"));
        assert!(seen.contains("Publish publicly") && !ui.confirmed);

        // Changing the album after review needs a new preview and a new confirmation.
        ui.confirmed = true;
        let folder = std::env::temp_dir().join(format!("leviathan-album-ui-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        ui.changed(&folder);
        assert!(ui.progress.preview.is_none() && !ui.confirmed);
        assert!(texts(&mut ui).contains("Prepare a new preview"));

        // Discarding also clears the confirmation; the DID is taken when a preview starts.
        ui.progress.preview = Some(preview);
        ui.confirmed = true;
        ui.start(Step::Discard, &folder);
        assert!(ui.progress.preview.is_none() && !ui.confirmed);
        ui.album.tracks.clear();
        ui.did = "did:plc:example".into();
        ui.start(Step::Preview, &folder);
        assert!(ui.did.is_empty() && ui.job.is_none());
        assert_eq!(ui.progress.error.as_deref(), Some("Add at least one rendered WAV."));
        std::fs::remove_dir_all(folder).unwrap();
    }
}
