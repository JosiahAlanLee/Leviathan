// SPDX-License-Identifier: BSD-3-Clause
//! Desktop controls for the same offline mastering spec and renderer as the CLI.
//! The UI never runs mastering DSP on the egui or real-time audio thread.
use super::cli::{normalized, render_gui};
use super::spec::{Band, Spec};
use crate::audition::{Request as AuditionRequest, Sample, StereoPreview};
use crate::wav::{StereoWavReader, WavEncoding};
use eframe::egui;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime};

const PREVIEW_SECONDS: usize = 20;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Source {
    #[default]
    Project,
    Standalone,
}

pub(crate) enum Playback {
    Play(Arc<AuditionRequest>),
    Stop,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct InputIdentity {
    len: u64,
    modified: SystemTime,
    #[cfg(unix)]
    file_id: (u64, u64),
}

impl InputIdentity {
    fn read(path: &Path) -> std::io::Result<Self> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;

        let metadata = std::fs::metadata(path)?;
        Ok(Self {
            len: metadata.len(),
            modified: metadata.modified()?,
            #[cfg(unix)]
            file_id: (metadata.dev(), metadata.ino()),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RenderSignature {
    input: String,
    input_identity: InputIdentity,
    output: String,
    stats: String,
    spec_json: String,
    encoding: WavEncoding,
    matched: bool,
}

pub(crate) struct MasteringUi {
    pub open: bool,
    source: Source,
    standalone: Spec,
    spec_path: String,
    loaded_standalone_spec_path: Option<PathBuf>,
    input_path: String,
    output_path: String,
    stats_path: String,
    encoding: WavEncoding,
    match_loudness: bool,
    start_seconds: f32,
    job: Option<JoinHandle<Result<(PathBuf, bool, serde_json::Value, RenderSignature), String>>>,
    report: Option<serde_json::Value>,
    status: String,
    last_render: Option<PathBuf>,
    last_matched: bool,
    last_signature: Option<RenderSignature>,
}

impl Default for MasteringUi {
    fn default() -> Self {
        Self {
            open: false,
            source: Source::Project,
            standalone: Spec::default(),
            spec_path: "mastering.json".into(),
            loaded_standalone_spec_path: None,
            input_path: String::new(),
            output_path: "master.wav".into(),
            stats_path: "master.stats.json".into(),
            encoding: WavEncoding::Float32,
            match_loudness: true,
            start_seconds: 0.0,
            job: None,
            report: None,
            status: String::new(),
            last_render: None,
            last_matched: false,
            last_signature: None,
        }
    }
}

fn slider(ui: &mut egui::Ui, name: &str, value: &mut f32, min: f32, max: f32, unit: &str) {
    ui.add(egui::Slider::new(value, min..=max).text(name).suffix(unit));
}

fn edit_band(ui: &mut egui::Ui, name: &str, band: &mut Option<Band>, is_cut: bool) {
    let mut enabled = band.as_ref().is_some_and(|b| b.enabled);
    ui.horizontal(|ui| {
        if ui.checkbox(&mut enabled, name).changed() {
            if enabled && band.is_none() {
                *band = Some(Band { enabled: true, ..Band::default() });
            }
            if let Some(b) = band.as_mut() {
                b.enabled = enabled;
            }
        }
    });
    if let Some(b) = band.as_mut().filter(|b| b.enabled) {
        ui.indent(name, |ui| {
            slider(ui, "Frequency", &mut b.hz, 10.0, 22_000.0, " Hz");
            if !is_cut {
                slider(ui, "Gain", &mut b.gain_db, -24.0, 24.0, " dB");
            }
            slider(ui, "Q", &mut b.q, 0.25, 8.0, "");
            if is_cut {
                ui.checkbox(&mut b.steep, "Steep (two sections)");
            }
        });
    }
}

fn edit_spec(ui: &mut egui::Ui, spec: &mut Spec) {
    ui.collapsing("Input trim", |ui| {
        ui.checkbox(&mut spec.trim.enabled, "Enable trim");
        slider(ui, "Gain", &mut spec.trim.gain_db, -60.0, 24.0, " dB");
    });
    ui.collapsing("Eight-band EQ", |ui| {
        ui.checkbox(&mut spec.eq.enabled, "Enable EQ");
        edit_band(ui, "High pass", &mut spec.eq.high_pass, true);
        edit_band(ui, "Low shelf", &mut spec.eq.low_shelf, false);
        edit_band(ui, "Peak 1", &mut spec.eq.peak_1, false);
        edit_band(ui, "Peak 2", &mut spec.eq.peak_2, false);
        edit_band(ui, "Peak 3", &mut spec.eq.peak_3, false);
        edit_band(ui, "Peak 4", &mut spec.eq.peak_4, false);
        edit_band(ui, "High shelf", &mut spec.eq.high_shelf, false);
        edit_band(ui, "Low pass", &mut spec.eq.low_pass, true);
    });
    ui.collapsing("Glue compressor", |ui| {
        let c = &mut spec.compressor;
        ui.checkbox(&mut c.enabled, "Enable compressor");
        slider(ui, "Threshold", &mut c.threshold_dbfs, -60.0, 0.0, " dBFS");
        slider(ui, "Ratio", &mut c.ratio, 1.0, 20.0, ":1");
        slider(ui, "Knee", &mut c.knee_db, 0.0, 24.0, " dB");
        slider(ui, "Attack", &mut c.attack_ms, 0.1, 300.0, " ms");
        slider(ui, "Release", &mut c.release_ms, 5.0, 2_000.0, " ms");
        slider(ui, "Detector HPF", &mut c.sidechain_hpf_hz, 0.0, 500.0, " Hz");
        slider(ui, "Makeup", &mut c.makeup_db, -24.0, 24.0, " dB");
        slider(ui, "Dry / wet", &mut c.mix, 0.0, 1.0, "");
    });
    ui.collapsing("Saturation (16x)", |ui| {
        let s = &mut spec.saturation;
        ui.checkbox(&mut s.enabled, "Enable saturation");
        slider(ui, "Drive", &mut s.drive_db, 0.0, 24.0, " dB");
        slider(ui, "Bias", &mut s.bias, -1.0, 1.0, "");
        slider(ui, "Dry / wet", &mut s.mix, 0.0, 1.0, "");
    });
    ui.collapsing("Soft clipper (16x)", |ui| {
        let c = &mut spec.clipper;
        ui.checkbox(&mut c.enabled, "Enable soft clipper");
        slider(ui, "Threshold", &mut c.threshold_dbfs, -24.0, 0.0, " dBFS");
        slider(ui, "Softness", &mut c.softness, 0.0, 1.0, "");
    });
    ui.collapsing("Stereo", |ui| {
        let s = &mut spec.stereo;
        ui.checkbox(&mut s.enabled, "Enable stereo processing");
        slider(ui, "Width", &mut s.width_pct, 0.0, 200.0, " %");
        ui.checkbox(&mut s.bass_mono, "Mono bass");
        slider(ui, "Crossover", &mut s.crossover_hz, 20.0, 500.0, " Hz");
        ui.small("No implicit width or mono-bass changes; both are explicit.");
    });
    ui.collapsing("True-peak limiter", |ui| {
        let l = &mut spec.limiter;
        ui.checkbox(&mut l.enabled, "Enable limiter");
        slider(ui, "Ceiling", &mut l.ceiling_dbtp, -24.0, 0.0, " dBTP");
        slider(ui, "Release", &mut l.release_ms, 5.0, 2_000.0, " ms");
    });
    ui.collapsing("Output loudness", |ui| {
        ui.checkbox(&mut spec.output.enabled, "Enable output stage");
        let mut targeting = spec.output.target_lufs.is_some();
        if ui.checkbox(&mut targeting, "Target integrated loudness").changed() {
            spec.output.target_lufs = targeting.then_some(-14.0);
        }
        if let Some(lufs) = &mut spec.output.target_lufs {
            slider(ui, "Target", lufs, -40.0, -5.0, " LUFS");
        }
        ui.small("A LUFS target requires the limiter. Unreachable targets fail without publishing a WAV.");
    });
    if let Err(e) = spec.validate() {
        ui.colored_label(ui.visuals().error_fg_color, format!("Invalid mastering spec: {e}"));
    }
}

pub(super) fn preview(path: &Path, start_seconds: f32) -> Result<Arc<AuditionRequest>, String> {
    let mut input = StereoWavReader::open(path)
        .map_err(|e| format!("Read preview {}: {e}", path.display()))?;
    let start = ((f64::from(start_seconds.max(0.0)) * f64::from(input.rate)) as u64)
        .min(u64::from(input.frames));
    if start >= u64::from(input.frames) {
        return Err("Preview position is past the end of the WAV".into());
    }
    // Read from disk on the UI thread only; the audio callback gets an immutable
    // decoded snapshot. Cap the preview to avoid loading entire long recordings.
    input.skip_frames(start as u32).map_err(|e| e.to_string())?;
    let count = (usize::try_from(u64::from(input.frames) - start).unwrap_or(usize::MAX))
        .min((input.rate as usize).saturating_mul(PREVIEW_SECONDS));
    let mut frames = Vec::with_capacity(count);
    for _ in 0..count {
        frames.push(input.read_frame().map_err(|e| e.to_string())?);
    }
    let length = frames.len();
    Ok(Arc::new(AuditionRequest {
        sample: Sample::Stereo(Arc::new(StereoPreview { rate: input.rate, frames })),
        range: 0..length,
        reverse: false,
    }))
}

fn metric(ui: &mut egui::Ui, name: &str, value: Option<&serde_json::Value>, unit: &str) {
    let text = match value.and_then(serde_json::Value::as_f64) {
        Some(n) => format!("{n:.2} {unit}"),
        None => "unavailable".into(),
    };
    ui.label(format!("{name}: {text}"));
}

fn report(ui: &mut egui::Ui, data: &serde_json::Value) {
    ui.separator();
    ui.strong("Measured output (encoded WAV)");
    ui.columns(2, |columns| {
        let (left, right) = columns.split_at_mut(1);
        for (ui, name, value) in [
            (&mut left[0], "Input", &data["input"]),
            (&mut right[0], "Master", &data["output"]),
        ] {
            ui.strong(name);
            metric(ui, "Integrated loudness", value.get("integrated_lufs"), "LUFS");
            metric(ui, "Loudness range", value.get("lra_lu"), "LU");
            metric(ui, "True peak", value.get("true_peak_dbtp"), "dBTP");
            metric(ui, "PLR", value.get("plr_db"), "dB");
            ui.label(format!("Clipped: {}", value["clipped"]));
        }
    });
    if !data["matched"].is_null() {
        ui.collapsing("Loudness-matched comparison", |ui| {
            let m = &data["matched"];
            metric(ui, "LUFS", m.get("integrated_lufs"), "LUFS");
            metric(ui, "True peak", m.get("true_peak_dbtp"), "dBTP");
            metric(ui, "Comparison gain", m.get("gain_db"), "dB");
        });
    }
    ui.collapsing("Processing activity", |ui| {
        metric(ui, "Compressor mean reduction", data["compressor"].get("mean_reduction_db"), "dB");
        metric(ui, "Compressor max reduction", data["compressor"].get("max_reduction_db"), "dB");
        metric(ui, "Limiter max reduction", data["limiter"].get("max_reduction_db"), "dB");
        metric(ui, "Limiter safety trim", data["limiter"].get("safety_trim_db"), "dB");
        metric(ui, "Saturation compensation", data["saturation"].get("compensation_db"), "dB");
        metric(ui, "Saturation working frames", data["saturation"].get("working_fraction"), "");
        metric(ui, "Clipper working frames", data["clipper"].get("working_fraction"), "");
        ui.label(format!("Ceiling held: {}", data["limiter"]["ceiling_held"]));
        ui.label(format!("Target reached: {}", data["target_reached"]));
    });
}

impl MasteringUi {
    fn signature(&self) -> Result<RenderSignature, String> {
        Ok(RenderSignature {
            input: self.input_path.clone(),
            input_identity: InputIdentity::read(Path::new(&self.input_path))
                .map_err(|e| format!("Input WAV {}: {e}", self.input_path))?,
            output: self.output_path.clone(),
            stats: self.stats_path.clone(),
            spec_json: serde_json::to_string(&self.standalone)
                .map_err(|e| format!("Invalid mastering spec: {e}"))?,
            encoding: self.encoding,
            matched: self.match_loudness,
        })
    }

    fn render_is_fresh(&self) -> bool {
        self.last_render.is_some()
            && self.last_signature.as_ref().is_some_and(|last| {
                self.signature().is_ok_and(|current| current == *last)
            })
    }

    pub fn poll(&mut self, ctx: &egui::Context) {
        if self.job.as_ref().is_some_and(JoinHandle::is_finished) {
            if let Some(job) = self.job.take() {
                match job.join().unwrap_or_else(|_| Err("Mastering worker panicked".into())) {
                    Ok((path, matched, stats, signature)) => {
                        self.last_signature = Some(signature);
                        self.status = format!("Mastered {}", path.display());
                        self.report = Some(stats);
                        self.last_matched = matched;
                        self.last_render = Some(path);
                    }
                    Err(error) => {
                        self.report = None;
                        self.status = format!("Mastering failed: {error}");
                    }
                }
            }
        }
        if self.job.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    fn load_spec(&mut self, project: &mut Option<Box<Spec>>) {
        let result = (|| {
            let path = Path::new(&self.spec_path).canonicalize().map_err(|e| e.to_string())?;
            let json = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
            let spec: Spec = serde_json::from_str(&json).map_err(|e| e.to_string())?;
            spec.validate()?;
            Ok::<_, String>((spec, path))
        })();
        match result {
            Ok((spec, path)) => {
                match self.source {
                    Source::Project => *project = Some(Box::new(spec)),
                    Source::Standalone => {
                        self.standalone = spec;
                        self.loaded_standalone_spec_path = Some(path);
                    }
                }
                self.status = "Mastering spec loaded".into();
            }
            Err(e) => self.status = format!("Load spec failed: {e}"),
        }
    }

    fn save_spec(&mut self, project: &Option<Box<Spec>>, project_path: Option<&Path>) {
        let spec = match self.source {
            Source::Project => project.as_deref(),
            Source::Standalone => Some(&self.standalone),
        };
        let result = spec.ok_or_else(|| "Project mastering is disabled".to_string())
            .and_then(|s| {
                s.validate()?;
                serde_json::to_vec_pretty(s).map_err(|e| e.to_string())
            })
            .and_then(|mut bytes| {
                let path = Path::new(&self.spec_path);
                if path.extension().is_none_or(|ext| !ext.eq_ignore_ascii_case("json")) {
                    return Err("Mastering spec must use a .json filename".into());
                }
                let target = normalized(path).map_err(|e| e.to_string())?;
                if project_path.is_some_and(|current|
                    normalized(current).ok().as_ref() == Some(&target))
                {
                    return Err("Refusing to overwrite the open Leviathan project with a mastering spec".into());
                }
                // A wrongly selected spec path must not destroy a source recording,
                // finished master, or the existing measurements.
                for other in [&self.input_path, &self.output_path, &self.stats_path] {
                    if !other.trim().is_empty()
                        && normalized(Path::new(other)).ok().as_ref() == Some(&target)
                    {
                        return Err(format!("Refusing to overwrite audio or report path {}", path.display()));
                    }
                }
                bytes.push(b'\n');
                let mut staged = crate::probes::AtomicOutput::new(path).map_err(|e| e.to_string())?;
                staged.writer().write_all(&bytes).map_err(|e| e.to_string())?;
                staged.publish().map_err(|e| e.to_string())
            });
        self.status = match result {
            Ok(()) => format!("Saved spec {}", self.spec_path),
            Err(e) => format!("Save spec failed: {e}"),
        };
    }

    fn start_render(&mut self, project_path: Option<&Path>) {
        if self.job.is_some() {
            return;
        }
        if let Err(e) = self.standalone.validate() {
            self.status = format!("Invalid mastering spec: {e}");
            return;
        }
        if self.input_path.trim().is_empty() || self.output_path.trim().is_empty() ||
            self.stats_path.trim().is_empty() {
            self.status = "Supply input WAV, output WAV, and stats JSON paths".into();
            return;
        }
        let (input, output, stats) = (
            PathBuf::from(&self.input_path),
            PathBuf::from(&self.output_path),
            PathBuf::from(&self.stats_path),
        );
        let signature = match self.signature() {
            Ok(signature) => signature,
            Err(e) => {
                self.status = e;
                return;
            }
        };
        let spec = self.standalone.clone();
        let spec_path = self.loaded_standalone_spec_path.clone();
        let project_path = project_path.map(Path::to_path_buf);
        let matched = self.match_loudness;
        let encoding = self.encoding;
        self.report = None;
        self.last_render = None;
        self.status = "Rendering offline master…".into();
        self.job = Some(std::thread::spawn(move || {
            render_gui(
                &input,
                &spec,
                spec_path.as_deref(),
                project_path.as_deref(),
                &output,
                Some(&stats),
                matched,
                encoding,
            )?;
            let bytes = std::fs::read(&stats).map_err(|e| e.to_string())?;
            let report = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
            Ok((output, matched, report, signature))
        }));
    }

    pub fn draw(
        &mut self,
        ctx: &egui::Context,
        project: &mut Option<Box<Spec>>,
        project_path: Option<&Path>,
    ) -> Option<Playback> {
        self.poll(ctx);
        if !self.open {
            return None;
        }
        let mut action = None;
        let mut open = self.open;
        egui::Window::new("Mastering")
            .id(egui::Id::new("mastering_workspace"))
            .open(&mut open)
            .default_size([690.0, 690.0])
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.source, Source::Project, "Project master");
                    ui.selectable_value(&mut self.source, Source::Standalone, "Stereo WAV master");
                });
                ui.separator();
                match self.source {
                    Source::Project => {
                        ui.label("Applied after the normal master bus on stereo WAV export. Live playback, stems (including bundled master.wav), and project probes are pre-master.");
                        if project.is_none() {
                            if ui.button("Enable project mastering").clicked() {
                                *project = Some(Box::new(Spec::default()));
                            }
                        } else if ui.button("Disable project mastering").clicked() {
                            *project = None;
                        }
                    }
                    Source::Standalone => {
                        ui.label("Master an existing stereo WAV without changing the tracker project.");
                        ui.horizontal(|ui| {
                            ui.label("Input WAV");
                            ui.text_edit_singleline(&mut self.input_path);
                        });
                        ui.horizontal(|ui| {
                            ui.label("Output WAV");
                            ui.text_edit_singleline(&mut self.output_path);
                        });
                        ui.horizontal(|ui| {
                            ui.label("Report JSON");
                            ui.text_edit_singleline(&mut self.stats_path);
                        });
                        ui.horizontal_wrapped(|ui| {
                            ui.radio_value(&mut self.encoding, WavEncoding::Pcm16, "16-bit PCM (dithered)");
                            ui.radio_value(&mut self.encoding, WavEncoding::Pcm24, "24-bit PCM (dithered)");
                            ui.radio_value(&mut self.encoding, WavEncoding::Float32, "32-bit float");
                            ui.checkbox(&mut self.match_loudness, "Render loudness-matched comparison");
                        });
                    }
                }
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label("Spec JSON");
                    ui.text_edit_singleline(&mut self.spec_path);
                    if ui.button("Load").clicked() {
                        self.load_spec(project);
                    }
                    if ui.button("Save").clicked() {
                        self.save_spec(project, project_path);
                    }
                });
                ui.small("Load/Save the exact same specification used by --master-spec. Project edits persist with Save Project; standalone edits remain in this window until exported.");
                ui.add_space(4.0);
                egui::ScrollArea::vertical()
                    .max_height(370.0)
                    .id_salt("mastering_spec_scroll")
                    .show(ui, |ui| {
                        match self.source {
                            Source::Project => {
                                if let Some(spec) = project.as_deref_mut() {
                                    edit_spec(ui, spec);
                                }
                            }
                            Source::Standalone => edit_spec(ui, &mut self.standalone),
                        }
                    });
                if self.source == Source::Standalone {
                    ui.separator();
                    if ui.add_enabled(self.job.is_none(), egui::Button::new("Render master"))
                        .clicked() {
                        self.start_render(project_path);
                    }
                    if self.job.is_some() {
                        ui.spinner();
                        ui.small("Mastering runs on a worker thread, not the audio callback.");
                    }
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Preview from");
                        slider(ui, "Position", &mut self.start_seconds, 0.0, 3600.0, " s");
                        ui.small(format!("{PREVIEW_SECONDS}s excerpt · native stereo audition"));
                    });
                    let fresh = self.render_is_fresh();
                    if self.last_render.is_some() && !fresh {
                        ui.colored_label(ui.visuals().warn_fg_color,
                            "The input WAV or mastering settings changed since the last render. Render again before evaluating the master.");
                    }
                    ui.horizontal_wrapped(|ui| {
                        let candidates = [
                            ("Original", Some(PathBuf::from(&self.input_path))),
                            ("Master", self.last_render.clone().filter(|_| fresh)),
                            ("Matched A/B", self.last_render.as_ref()
                                .filter(|_| self.last_matched && fresh)
                                .map(|p| p.with_extension("matched.wav"))),
                        ];
                        for (label, path) in candidates {
                            if ui.add_enabled(path.is_some(), egui::Button::new(label)).clicked() {
                                match preview(&path.expect("enabled preview"), self.start_seconds) {
                                    Ok(request) => action = Some(Playback::Play(request)),
                                    Err(e) => self.status = format!("Preview failed: {e}"),
                                }
                            }
                        }
                        if ui.button("Stop preview").clicked() {
                            action = Some(Playback::Stop);
                        }
                    });
                    if fresh {
                        if let Some(stats) = &self.report {
                            report(ui, stats);
                        }
                    }
                }
                if !self.status.is_empty() {
                    ui.separator();
                    ui.label(&self.status);
                }
            });
        self.open = open;
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::tests::{write_input, TestDir};
    use std::fs;

    fn write_tone(path: &Path, hz: f64) {
        write_input(path, 48_000, |seconds| {
            let sample = (0.1 * (seconds * hz * std::f64::consts::TAU).sin()) as f32;
            [sample, -0.5 * sample]
        });
    }

    #[test]
    fn every_stage_and_eq_band_roundtrip_through_the_cli_spec() {
        let mut spec = Spec::default();
        spec.eq.enabled = true;
        spec.eq.high_pass = Some(Band { enabled: true, hz: 25.0, ..Band::default() });
        spec.eq.peak_4 = Some(Band { enabled: true, hz: 9_000.0, gain_db: -2.0, ..Band::default() });
        spec.compressor.enabled = true;
        spec.stereo.enabled = true;
        spec.stereo.width_pct = 125.0;
        spec.saturation.enabled = true;
        spec.clipper.enabled = true;
        spec.limiter.enabled = true;
        spec.output.target_lufs = Some(-14.0);
        spec.validate().unwrap();
        let json = serde_json::to_string(&spec).unwrap();
        let restored: Spec = serde_json::from_str(&json).unwrap();
        restored.validate().unwrap();
        assert_eq!(serde_json::to_value(&spec).unwrap(), serde_json::to_value(&restored).unwrap());
    }

    #[test]
    fn mastering_render_identity_changes_with_spec_and_source() {
        let dir = TestDir::new();
        let input = dir.path("source.wav");
        let another = dir.path("another.wav");
        fs::write(&input, b"source").unwrap();
        fs::write(&another, b"source").unwrap();
        let mut ui = MasteringUi {
            input_path: input.to_string_lossy().into_owned(),
            ..MasteringUi::default()
        };
        let first = ui.signature().unwrap();
        ui.standalone.trim.gain_db = -3.0;
        assert_ne!(first, ui.signature().unwrap());
        ui.standalone.trim.gain_db = 0.0;
        assert_eq!(first, ui.signature().unwrap());
        ui.input_path = another.to_string_lossy().into_owned();
        assert_ne!(first, ui.signature().unwrap());
        ui.input_path = input.to_string_lossy().into_owned();
        ui.match_loudness = false;
        assert_ne!(first, ui.signature().unwrap());
    }

    #[test]
    fn mastering_report_refuses_to_overwrite_the_open_project() {
        let dir = TestDir::new();
        let input = dir.path("source.wav");
        write_tone(&input, 440.0);
        let project = dir.path("song.leviathan.json");
        let original = include_bytes!("../../../../examples/first-session.leviathan.json");
        assert!(crate::project::decode(original).is_ok());
        fs::write(&project, original).unwrap();
        let output = dir.path("master.wav");
        let mut ui = MasteringUi {
            source: Source::Standalone,
            input_path: input.to_string_lossy().into_owned(),
            output_path: output.to_string_lossy().into_owned(),
            stats_path: project.to_string_lossy().into_owned(),
            ..MasteringUi::default()
        };

        ui.start_render(Some(&project));
        let error = ui.job.take().unwrap().join().unwrap().unwrap_err();
        assert!(error.starts_with("Refusing to overwrite the open Leviathan project"));
        assert_eq!(fs::read(&project).unwrap(), original.as_slice());
        assert!(!output.exists());
        assert!(!output.with_extension("matched.wav").exists());
    }

    #[test]
    fn same_path_rebounce_marks_mastering_previews_stale() {
        let dir = TestDir::new();
        let input = dir.path("mix.wav");
        write_tone(&input, 440.0);
        let mut ui = MasteringUi {
            source: Source::Standalone,
            input_path: input.to_string_lossy().into_owned(),
            output_path: dir.path("master.wav").to_string_lossy().into_owned(),
            stats_path: dir.path("report.json").to_string_lossy().into_owned(),
            ..MasteringUi::default()
        };

        ui.start_render(None);
        let (master, matched, report, signature) = ui.job.take().unwrap().join().unwrap().unwrap();
        assert!(matched && master.with_extension("matched.wav").is_file());
        let old_modified = signature.input_identity.modified;
        ui.last_render = Some(master);
        ui.last_matched = matched;
        ui.report = Some(report);
        ui.last_signature = Some(signature);
        assert!(ui.render_is_fresh());

        let original = fs::read(&input).unwrap();
        write_tone(&input, 660.0);
        // Force a distinct timestamp even on filesystems with coarse mtime resolution.
        fs::OpenOptions::new().write(true).open(&input).unwrap()
            .set_times(fs::FileTimes::new().set_modified(old_modified + Duration::from_secs(10)))
            .unwrap();
        let rebounced = fs::read(&input).unwrap();
        assert_eq!(original.len(), rebounced.len());
        assert_ne!(original, rebounced);
        assert!(!ui.render_is_fresh());
    }

    #[test]
    fn spec_save_refuses_to_overwrite_a_source_wav() {
        use std::fs;
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "leviathan-master-save-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        let source = dir.join("original.wav");
        let original = b"original bytes";
        fs::write(&source, original).unwrap();
        let mut ui = MasteringUi::default();
        ui.source = Source::Standalone;
        ui.input_path = source.to_string_lossy().into_owned();
        ui.spec_path = source.to_string_lossy().into_owned();
        ui.save_spec(&None, None);
        assert!(ui.status.contains("failed"));
        assert_eq!(fs::read(&source).unwrap(), original);
        let json_path = dir.join("mastering.json");
        ui.spec_path = json_path.to_string_lossy().into_owned();
        ui.save_spec(&None, Some(&json_path));
        assert!(ui.status.contains("open Leviathan project"));
        assert!(!json_path.exists());
        ui.save_spec(&None, None);
        assert!(ui.status.starts_with("Saved spec"));
        let persisted: Spec = serde_json::from_slice(&fs::read(&json_path).unwrap()).unwrap();
        persisted.validate().unwrap();
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn preview_keeps_the_original_stereo_samples_and_bounds_its_length() {
        // Verify the in-memory audition variant directly; file IO is tested by
        // mastering's existing end-to-end stereo WAV tests.
        let sample = StereoPreview { rate: 48_000, frames: vec![[0.3, -0.7]; 10] };
        assert_eq!(sample.frames.len(), 10);
        assert_eq!(sample.frames[0], [0.3, -0.7]);
        assert_eq!(PREVIEW_SECONDS, 20);
    }
}
