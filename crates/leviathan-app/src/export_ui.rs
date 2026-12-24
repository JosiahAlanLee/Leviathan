use std::path::PathBuf;
use std::time::Duration;

use eframe::egui;

use crate::export::{ExportJob, ExportRequest, ExportSettings, ExportSource, MAX_END_FADE_SECONDS, SAMPLE_RATES};
use crate::project::Project;
use crate::shader_bus;
use crate::wav::WavEncoding;

#[derive(Default)]
pub struct ExportUi {
    settings: ExportSettings,
    path: String,
    movie: bool,
    release: bool,
    #[cfg(not(target_os="android"))]
    release_path: String,
    #[cfg(not(target_os="android"))]
    alternate_path: String,
    dialog: bool,
    focus_path: bool,
    job: Option<ExportJob>,
    result: Option<Result<PathBuf, String>>,
    #[cfg(target_os = "android")]
    staging: Option<crate::export::MobileStage>,
    #[cfg(target_os = "android")]
    rendered: Option<crate::export::MobileStage>,
}

impl ExportUi {
    pub fn capture_error(&mut self, error: String) {
        self.result = Some(Err(error));
    }

    pub fn poll(&mut self, ctx: &egui::Context) {
        if self.job.as_ref().is_some_and(ExportJob::is_finished) {
            if let Some(job) = self.job.take() {
                let result = job.finish().map_err(|error| error.to_string());
                #[cfg(target_os = "android")]
                if let Some(stage) = self.staging.take() {
                    match result {
                        Ok(_) => self.rendered = Some(stage),
                        Err(error) => self.result = Some(Err(error)),
                    }
                    return;
                }
                self.result = Some(result);
            }
        }
        if self.job.is_some() {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }

    pub fn toolbar(&mut self, ui: &mut egui::Ui, available: bool) {
        if self.job.is_some() {
            ui.label("Rendering…");
            return;
        }
        if ui
            .add_enabled(available, egui::Button::new(if cfg!(target_os="android") {"Export WAV…"} else {"Export…"}))
            .clicked()
        {
            if self.path.is_empty() {
                self.path = default_path(self.settings).to_string();
            }
            self.dialog = true;
            self.focus_path = true;
        }
    }

    pub fn status(&self, ui: &mut egui::Ui) {
        if let Some(job) = &self.job {
            let progress = job.progress();
            let label = if progress < 1.0 {
                format!("Exporting {:.0}%", progress * 100.0)
            } else {
                "Finalizing export".to_string()
            };
            ui.add(
                egui::ProgressBar::new(progress)
                    .desired_width(152.0)
                    .text(label),
            );
        }
        match &self.result {
            Some(Ok(path)) => {
                let name = path
                    .file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy();
                ui.label(format!("Exported {name}"))
                    .on_hover_text(path.display().to_string());
            }
            Some(Err(error)) => {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    format!("Export failed — {error}"),
                );
            }
            None => {}
        }
    }

    pub fn dialog_open(&self) -> bool {
        self.dialog
    }

    /// The master of the most recent finished export, when it was a single WAV.
    #[cfg(not(target_os = "android"))]
    pub fn last_wav(&self) -> Option<&std::path::Path> {
        match &self.result {
            Some(Ok(path)) if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("wav")) => Some(path),
            _ => None,
        }
    }

    pub fn show_dialog(
        &mut self,
        ctx: &egui::Context,
        selected: usize,
        has_chain: bool,
        shader: &shader_bus::Patch,
        optical_enabled: bool,
    ) -> Option<ExportRequest> {
        if !self.dialog {
            return None;
        }
        #[cfg(not(target_os = "android"))]
        let previous_default = default_path(self.settings);
        if !has_chain {
            self.settings.source = ExportSource::Pattern;
        }
        let modal = egui::Modal::new(egui::Id::new("wav_export")).show(ctx, |ui| {
            ui.heading("Export");
            #[cfg(not(target_os="android"))]
            ui.horizontal(|ui| {
                let old = if self.release { 2 } else { usize::from(self.movie) };
                let mut next = old;
                for (i, name) in ["WAV", "MP4", "Release folder"].into_iter().enumerate() {
                    ui.selectable_value(&mut next, i, name);
                }
                if old != next {
                    if self.release { std::mem::swap(&mut self.path, &mut self.release_path); }
                    else if self.movie { std::mem::swap(&mut self.path, &mut self.alternate_path); }
                    self.release = next == 2;
                    self.movie = next != 0;
                    if self.release { std::mem::swap(&mut self.path, &mut self.release_path); }
                    else if self.movie { std::mem::swap(&mut self.path, &mut self.alternate_path); }
                    if self.path.is_empty() {
                        self.path = [default_path(self.settings), "leviathan.mp4", "leviathan-release"][next].into();
                    }
                }
            });
            if self.movie { ui.small("60 fps Composition • H.264 + stereo AAC • requires FFmpeg and wgpu"); }
            if self.movie { ui.small("Uses the project mastering settings when present. Visuals follow the pre-master mix."); }
            if self.release {
                ui.label("24-bit WAV + FLAC + MP4");
                ui.checkbox(&mut self.settings.stems, "Include pre-master stems");
            }
            if optical_enabled {
                ui.colored_label(ui.visuals().error_fg_color, crate::export::LIVE_OPTICAL_EXPORT_MESSAGE);
            }
            #[cfg(target_os="linux")]
            if std::env::var_os("LEV_SC_STATE").is_some() {
                ui.small("SuperCollider uses the saved Canvas take when Play motion is on. Finish recording before export.");
            }
            egui::Grid::new("wav_export_settings")
                .num_columns(2)
                .show(ui, |ui| {
                    ui.label("Source");
                    ui.horizontal(|ui| {
                        ui.selectable_value(
                            &mut self.settings.source,
                            ExportSource::Pattern,
                            format!("Pattern {selected:02X}"),
                        );
                        ui.add_enabled_ui(has_chain, |ui| {
                            ui.selectable_value(
                                &mut self.settings.source,
                                ExportSource::Chain,
                                "Song chain",
                            );
                        });
                    });
                    ui.end_row();

                    if !self.movie {
                        ui.label("Format");
                        ui.horizontal_wrapped(|ui| {
                            ui.selectable_value(
                                &mut self.settings.encoding,
                                WavEncoding::Pcm16,
                                "16-bit PCM",
                            );
                            ui.selectable_value(
                                &mut self.settings.encoding,
                                WavEncoding::Pcm24,
                                "24-bit PCM",
                            );
                            ui.selectable_value(
                                &mut self.settings.encoding,
                                WavEncoding::Float32,
                                "32-bit float",
                            );
                        });
                        ui.end_row();
                    }
                    ui.label("Sample rate");
                    ui.horizontal(|ui| {
                        for (rate, label) in SAMPLE_RATES
                            .into_iter()
                            .zip(["44.1 kHz", "48 kHz", "96 kHz"])
                        {
                            ui.selectable_value(&mut self.settings.sample_rate, rate, label);
                        }
                    });
                    ui.end_row();

                    ui.label("Loops");
                    ui.add(egui::DragValue::new(&mut self.settings.loops).range(1..=u32::MAX));
                    ui.end_row();

                    ui.label("Tail");
                    let max_tail = f64::from(self.settings.max_frames())
                        / f64::from(self.settings.sample_rate);
                    ui.add(
                        egui::DragValue::new(&mut self.settings.tail_seconds)
                            .range(0.0..=max_tail)
                            .speed(0.05_f64)
                            .suffix(" s"),
                    );
                    ui.end_row();

                    ui.label("End fade (0 = off)");
                    ui.add(
                        egui::DragValue::new(&mut self.settings.end_fade_seconds)
                            .range(0.0..=MAX_END_FADE_SECONDS)
                            .speed(0.05_f64)
                            .suffix(" s"),
                    );
                    ui.end_row();
                });

            ui.small("End fade uses the final seconds of the export, including its tail; it adds no time.");
            ui.small("A fade longer than the file starts at the beginning. Audio fades together; ByteBus CV stays unchanged.");

            if !self.movie {
                ui.checkbox(&mut self.settings.stems, "Include stems")
                    .on_hover_text("Exports lanes, FX and AUX. With Mix buses enabled, also exports Direct, Delay and groups selected in the mixer.");
                let has_shader_take = shader.take_for(self.settings.source.target(selected)).is_some();
                if !has_shader_take {
                    self.settings.shader_cv = false;
                }
                ui.add_enabled(
                    has_shader_take,
                    egui::Checkbox::new(&mut self.settings.shader_cv, "Include shader ByteBus CV"),
                )
                .on_hover_text("Writes eight data channels, clock and reset beside the master WAV.")
                .on_disabled_hover_text("Keep a shader take for the selected pattern or chain first.");
            }
            #[cfg(not(target_os = "android"))]
            let (valid, enter, export_label) = {
                if !self.movie && self.path == previous_default {
                    self.path = default_path(self.settings).to_string();
                }
                ui.label(if self.release { "New release folder" } else if self.movie { "New MP4 file path" } else if self.settings.uses_folder() { "New folder path" } else { "WAV file path" });
                let path = ui.add(egui::TextEdit::singleline(&mut self.path).desired_width(400.0));
                if std::mem::take(&mut self.focus_path) {
                    path.request_focus();
                }
                let enter = (path.has_focus() || path.lost_focus())
                    && ui.input(|input| input.key_pressed(egui::Key::Enter));
                (!self.path.trim().is_empty(), enter, "Export")
            };
            #[cfg(target_os = "android")]
            let (valid, enter, export_label) = {
                ui.label(if self.settings.uses_folder() {
                    "Renders the WAVs, then Android Files will ask for a folder."
                } else {
                    "Renders the master, then Android Files will ask where to save it."
                });
                (true, false, "Render and choose location")
            };
            ui.horizontal(|ui| {
                let valid = valid && !optical_enabled;
                let confirmed = ui.add_enabled(valid, egui::Button::new(export_label)).clicked()
                    || (valid && enter);
                (confirmed, ui.button("Cancel").clicked())
            })
            .inner
        });
        let (confirmed, cancelled) = modal.inner;
        if confirmed {
            self.dialog = false;
            let mut destination = PathBuf::from(self.path.trim());
            let mut settings = self.settings;
            if self.movie {
                settings.stems &= self.release;
                settings.shader_cv = false;
            }
            let extension = if self.movie { "mp4" } else { "wav" };
            if !self.release && !settings.uses_folder()
                && !destination
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case(extension))
            {
                let mut name = destination.into_os_string();
                name.push(format!(".{extension}"));
                destination = PathBuf::from(name);
            }
            return Some(ExportRequest {
                settings,
                destination,
            });
        }
        if cancelled || modal.should_close() {
            self.dialog = false;
        }
        None
    }


    #[cfg(target_os = "android")]
    pub fn start_android(
        &mut self,
        ctx: &egui::Context,
        project: Project,
        fill: bool,
        mut request: ExportRequest,
        root: Option<PathBuf>,
    ) {
        self.result = None;
        if project.instruments.optical_reader.enabled {
            self.result = Some(Err(crate::export::LIVE_OPTICAL_EXPORT_MESSAGE.into()));
            return;
        }
        let stage = root.ok_or_else(|| std::io::Error::other("Private export storage unavailable"))
            .and_then(|root| crate::export::MobileStage::new(&root, request.settings.uses_folder()));
        match stage {
            Ok(stage) => {
                request.destination = stage.destination();
                self.start(ctx, project, fill, request);
                if self.job.is_some() {
                    self.staging = Some(stage);
                }
            }
            Err(error) => self.result = Some(Err(error.to_string())),
        }
    }

    #[cfg(target_os = "android")]
    pub fn take_rendered(&mut self) -> Option<crate::export::MobileStage> {
        self.rendered.take()
    }

    pub fn start(
        &mut self,
        ctx: &egui::Context,
        project: Project,
        fill: bool,
        request: ExportRequest,
    ) {
        self.result = None;
        #[cfg(not(target_os="android"))]
        let launch = if self.release { ExportJob::release } else if self.movie { ExportJob::movie } else { ExportJob::start };
        #[cfg(target_os="android")]
        let launch = ExportJob::start;
        match launch(project, fill, request) {
            Ok(job) => {
                self.job = Some(job);
                ctx.request_repaint_after(Duration::from_millis(50));
            }
            Err(error) => self.result = Some(Err(error.to_string())),
        }
    }
}

fn default_path(settings: ExportSettings) -> &'static str {
    if settings.stems {
        "leviathan-stems"
    } else if settings.shader_cv {
        "leviathan-bytebus"
    } else {
        "leviathan.wav"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::midi::{MidiEvent, MidiKey};
    use crate::LeviathanApp;
    use eframe::egui::{Event, Key, Modifiers, RawInput};

    #[test]
    fn opening_export_dialog_blocks_midi_step_recording_but_keeps_transport() {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app =
            LeviathanApp::with_audio(&cc, |_, _, _, _, _| Err("Offline test clock".into()));
        app.export_ui.dialog = true;
        app.midi.record_armed = true;
        let (lane, row) = (app.cursor.lane, app.cursor.row);
        let before = app.patterns[0].lanes[lane][row];
        app.midi.inject(MidiEvent::NoteOn {
            key: MidiKey {
                channel: 0,
                note: 67,
            },
            velocity: 91,
        });
        app.midi.inject(MidiEvent::Start);

        let _ = ctx.run(RawInput::default(), |ctx| {
            eframe::App::update(&mut app, ctx, &mut eframe::Frame::_new_kittest());
        });

        assert_eq!(app.patterns[0].lanes[lane][row], before);
        assert_eq!(app.cursor.row, row);
        assert!(app.export_ui.dialog_open());
        assert!(app.playing);
    }

    #[test]
    fn optical_export_dialog_explains_capture_and_rejects_enter() {
        let ctx = egui::Context::default();
        let mut dialog = ExportUi {
            path: "must-not-export.wav".into(), dialog: true, focus_path: true,
            ..Default::default()
        };
        let mut explained = false;
        for events in [vec![], vec![Event::Key {
            key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE,
        }]] {
            let mut request = None;
            let output = ctx.run(RawInput { events, ..Default::default() }, |ctx| {
                request = dialog.show_dialog(ctx, 0, false, &shader_bus::Patch::default(), true);
            });
            assert!(request.is_none());
            assert!(dialog.dialog_open());
            explained |= output.shapes.iter().any(|shape| matches!(&shape.shape,
                egui::Shape::Text(text) if text.galley.text().contains("Live optical audio")
                    && text.galley.text().contains("Keep capture")));
        }
        assert!(explained, "the modal explains why export is blocked and how to capture it");
    }

    #[test]
    fn export_dialog_submits_the_path_and_selected_options() {
        let shader = shader_bus::Patch {
            route: shader_bus::Route {
                lane: Some(0),
                ..Default::default()
            },
            take: Some(shader_bus::Take {
                target: shader_bus::Target::Chain,
                lane: 0,
                words: vec![256, 0xa5],
            }),
            ..Default::default()
        };
        for (shader_cv, take, destination) in [
            (false, &shader, "chain-bounce.wav"),
            (true, &shader, "chain-bounce"),
            (true, &shader_bus::Patch::default(), "chain-bounce.wav"),
        ] {
            let ctx = egui::Context::default();
            let mut dialog = ExportUi {
                settings: ExportSettings {
                    source: ExportSource::Chain,
                    encoding: WavEncoding::Float32,
                    sample_rate: 96_000,
                    loops: 3,
                    tail_seconds: 1.25,
                    end_fade_seconds: 0.75,
                    stems: false,
                    shader_cv,
                },
                dialog: true,
                focus_path: true,
                ..ExportUi::default()
            };
            let enter = Event::Key {
                key: Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            };
            let mut request = None;
            for events in [
                vec![],
                vec![Event::Text("chain-bounce".to_string())],
                vec![enter],
            ] {
                let _ = ctx.run(RawInput { events, ..Default::default() }, |ctx| {
                    request = dialog.show_dialog(ctx, 2, true, take, false);
                });
            }
            let request = request.expect("Enter in the path field submits the export");
            assert_eq!(request.destination, PathBuf::from(destination));
            assert_eq!(request.settings.shader_cv, shader_cv && take.take.is_some());
            assert!(request.settings.source == ExportSource::Chain);
            assert_eq!(request.settings.encoding, WavEncoding::Float32);
            assert_eq!(request.settings.sample_rate, 96_000);
            assert_eq!(request.settings.loops, 3);
            assert_eq!(request.settings.tail_seconds, 1.25);
            assert_eq!(request.settings.end_fade_seconds, 0.75);
            assert!(!dialog.dialog_open());
        }
    }
}
