use std::path::PathBuf;
use std::time::Duration;

use eframe::egui;

use crate::export::ExportSource;
use crate::heavy::{
    heavy_namespace, locate_hvcc, sanitize_score_name, HeavyExportJob, HeavyExportReport,
    HeavyRequest, HeavySettings,
};
use crate::project::Project;

pub struct HeavyExportUi {
    settings: HeavySettings,
    path: String,
    dialog: bool,
    focus_path: bool,
    hvcc_available: bool,
    job: Option<HeavyExportJob>,
    result: Option<Result<HeavyExportReport, String>>,
}

impl Default for HeavyExportUi {
    fn default() -> Self {
        let hvcc_available = locate_hvcc(None).is_some();
        let settings = HeavySettings {
            compile_c: hvcc_available,
            ..HeavySettings::default()
        };
        Self {
            settings,
            path: String::new(),
            dialog: false,
            focus_path: false,
            hvcc_available,
            job: None,
            result: None,
        }
    }
}

impl HeavyExportUi {
    pub fn poll(&mut self, ctx: &egui::Context) {
        if self.job.as_ref().is_some_and(HeavyExportJob::is_finished) {
            if let Some(job) = self.job.take() {
                self.result = Some(job.finish().map_err(|err| err.to_string()));
            }
        }
        if self.job.is_some() {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }

    #[cfg_attr(target_os = "android", allow(dead_code))]
    pub fn toolbar(&mut self, ui: &mut egui::Ui, available: bool) {
        if self.job.is_some() {
            ui.label("Rendering…");
            return;
        }
        if ui
            .add_enabled(available, egui::Button::new("Export Heavy…"))
            .on_hover_text("Export a UZDoom-ready Heavy score suite (nr_score.pd, lane patches, and optional hvcc C/C++).")
            .clicked()
        {
            self.hvcc_available = locate_hvcc(None).is_some();
            if !self.hvcc_available {
                self.settings.compile_c = false;
            }
            if self.path.is_empty() {
                self.path = default_folder(&self.settings.score_name);
            }
            self.dialog = true;
            self.focus_path = true;
        }
    }

    pub fn status(&self, ui: &mut egui::Ui) {
        if let Some(job) = &self.job {
            let progress = job.progress();
            let label = if progress < 1.0 {
                format!("Heavy {:.0}%", progress * 100.0)
            } else {
                "Finalizing Heavy export".to_string()
            };
            ui.add(
                egui::ProgressBar::new(progress)
                    .desired_width(152.0)
                    .text(label),
            );
        }
        match &self.result {
            Some(Ok(report)) => {
                ui.label(format!("Heavy: {}", report.namespace))
                    .on_hover_text(format!(
                        "{} · {} (gain {:.2}x, {:.1} BPM)",
                        report.cmake_score_entry,
                        report.factory_symbol,
                        report.recommended_gain,
                        report.bpm
                    ));
            }
            Some(Err(error)) => {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    format!("Heavy export failed — {error}"),
                );
            }
            None => {}
        }
    }

    pub fn dialog_open(&self) -> bool {
        self.dialog
    }

    pub fn show_dialog(
        &mut self,
        ctx: &egui::Context,
        selected: usize,
        has_chain: bool,
    ) -> Option<HeavyRequest> {
        if !self.dialog {
            return None;
        }
        if !has_chain {
            self.settings.source = ExportSource::Pattern;
        }
        let previous_default = default_folder(&self.settings.score_name);
        let modal = egui::Modal::new(egui::Id::new("heavy_export")).show(ctx, |ui| {
            ui.heading("Export Heavy Score (UZDoom)");
            egui::Grid::new("heavy_export_settings")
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

                    ui.label("Score name");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.settings.score_name)
                            .desired_width(240.0)
                            .hint_text("leviathan"),
                    );
                    ui.end_row();
                });

            let clean_name = sanitize_score_name(&self.settings.score_name);
            let namespace = heavy_namespace(&self.settings.score_name);
            if self.path == previous_default && !clean_name.is_empty() {
                self.path = default_folder(&self.settings.score_name);
            }
            if !namespace.is_empty() {
                ui.small(format!(
                    "Namespace: {namespace} · Factory: hv_{namespace}_new_with_options · Entrypoint: nr_score.pd"
                ));
            }

            if !self.hvcc_available {
                self.settings.compile_c = false;
            }
            ui.add_enabled(
                self.hvcc_available,
                egui::Checkbox::new(
                    &mut self.settings.compile_c,
                    "Compile C/C++ sources with hvcc (-g c)",
                ),
            )
            .on_hover_text("Invokes hvcc to emit heavy/c/Heavy_<namespace>.{h,hpp,cpp} alongside nr_score.pd.")
            .on_disabled_hover_text(
                "hvcc was not found on PATH or LEVIATHAN_HVCC; UZDoom's CMake build compiles nr_score.pd directly.",
            );

            ui.label("New folder path");
            let path = ui.add(egui::TextEdit::singleline(&mut self.path).desired_width(400.0));
            if std::mem::take(&mut self.focus_path) {
                path.request_focus();
            }
            let enter = (path.has_focus() || path.lost_focus())
                && ui.input(|input| input.key_pressed(egui::Key::Enter));
            let valid = !clean_name.is_empty() && !self.path.trim().is_empty();
            ui.horizontal(|ui| {
                let confirmed = ui.add_enabled(valid, egui::Button::new("Export")).clicked()
                    || (valid && enter);
                (confirmed, ui.button("Cancel").clicked())
            })
            .inner
        });

        let (confirmed, cancelled) = modal.inner;
        if confirmed {
            self.dialog = false;
            return Some(HeavyRequest {
                settings: self.settings.clone(),
                destination: PathBuf::from(self.path.trim()),
            });
        }
        if cancelled || modal.should_close() {
            self.dialog = false;
        }
        None
    }

    pub fn start(&mut self, ctx: &egui::Context, project: Project, fill: bool, request: HeavyRequest) {
        self.result = None;
        match HeavyExportJob::start(project, fill, request) {
            Ok(job) => {
                self.job = Some(job);
                ctx.request_repaint_after(Duration::from_millis(50));
            }
            Err(error) => self.result = Some(Err(error.to_string())),
        }
    }
}

fn default_folder(score_name: &str) -> String {
    let ns = heavy_namespace(score_name);
    if ns.is_empty() {
        "nr_leviathan".to_string()
    } else {
        ns
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Event, Key, Modifiers, RawInput};

    #[test]
    fn heavy_dialog_submits_sanitized_score_and_folder() {
        let ctx = egui::Context::default();
        let mut ui_state = HeavyExportUi {
            settings: HeavySettings {
                source: ExportSource::Chain,
                score_name: "Cistern Boss".to_string(),
                compile_c: false,
                hvcc_path: None,
            },
            path: "nr_cistern_boss".to_string(),
            dialog: true,
            focus_path: true,
            hvcc_available: false,
            job: None,
            result: None,
        };
        let enter = Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let mut request = None;
        for events in [vec![], vec![enter]] {
            let _ = ctx.run(RawInput { events, ..Default::default() }, |ctx| {
                request = ui_state.show_dialog(ctx, 0, true);
            });
        }
        let req = request.expect("Enter submits the Heavy export dialog");
        assert_eq!(req.destination, PathBuf::from("nr_cistern_boss"));
        assert!(req.settings.source == ExportSource::Chain);
        assert!(!ui_state.dialog_open());
    }

    #[test]
    fn opening_heavy_dialog_blocks_midi_step_recording_and_cli_exports_project() {
        use crate::midi::{MidiEvent, MidiKey};
        use crate::LeviathanApp;

        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app =
            LeviathanApp::with_audio(&cc, |_, _, _, _, _| Err("Offline test clock".into()));
        app.heavy_ui.dialog = true;
        app.midi.record_armed = true;
        let (lane, row) = (app.cursor.lane, app.cursor.row);
        let before = app.patterns[0].lanes[lane][row];
        app.midi.inject(MidiEvent::NoteOn {
            key: MidiKey {
                channel: 0,
                note: 64,
            },
            velocity: 100,
        });
        app.midi.inject(MidiEvent::Start);

        let _ = ctx.run(RawInput::default(), |ctx| {
            eframe::App::update(&mut app, ctx, &mut eframe::Frame::_new_kittest());
        });

        assert_eq!(app.patterns[0].lanes[lane][row], before);
        assert!(app.heavy_ui.dialog_open());
        assert!(app.playing);

        #[cfg(not(target_os = "android"))]
        {
            let temp = std::env::temp_dir().join(format!(
                "leviathan-heavy-cli-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir_all(&temp).unwrap();
            let proj_file = temp.join("test.leviathan.json");
            crate::project::save(&proj_file, app.project_snapshot()).unwrap();
            let out_dir = temp.join("nr_cli_test");
            let args = [
                "--export-heavy".to_string(),
                proj_file.to_string_lossy().into_owned(),
                out_dir.to_string_lossy().into_owned(),
                "--name".to_string(),
                "cli_test".to_string(),
            ];
            // Native OPM cannot be represented by the legacy Heavy generator.
            let error = crate::try_run_cli(args.clone()).unwrap_err();
            assert!(error.contains("Heavy/hvcc does not yet implement native OPM FM4"), "{error}");
            assert!(!out_dir.exists(), "rejected export must not create output");
            // The explicit compatibility choice must still support the full
            // CLI export path; never silently change a native project.
            let mut project = app.project_snapshot();
            project.instruments.opm.legacy_lanes = ((1u16 << leviathan_core::NUM_LANES) - 1) as u8;
            crate::project::save(&proj_file, project).unwrap();
            let handled = crate::try_run_cli(args).unwrap();
            assert!(handled);
            assert!(out_dir.join("nr_score.pd").is_file());
            assert!(out_dir.join("uzdoom_manifest.json").is_file());
            let _ = std::fs::remove_dir_all(&temp);
        }
    }
}
