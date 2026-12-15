use std::path::Path;
use std::sync::Arc;

use eframe::egui;
use leviathan_dsp::sampler::{SampleRegion, SamplerWindow, EXTENDED_BANKS, EXTENDED_FRAMES, MAX_WAVE_LEN, NUM_BANKS, ROM_WAVE_LEN};

use crate::project::ExtendedSampler;
use crate::wav::{decode_sampler_wav, load_wav_file, DecodedWav};

const ROM_LABELS: [&str; NUM_BANKS] = [
    "ROM 0: Anvil Clang",
    "ROM 1: 9-Bit Formant",
    "ROM 2: Minor-7th Chord",
    "ROM 3: Crunch Snare",
];

fn is_wgsl_file(name: &str, path: Option<&Path>) -> bool {
    leviathan_gpu::is_wgsl_filename(name)
        || path
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .is_some_and(leviathan_gpu::is_wgsl_filename)
}

#[derive(Clone, Debug)]
pub enum BankAction {
    Extended(Arc<ExtendedSampler>),
    SetWindow(SamplerWindow),
    Load {
        bank: usize,
        samples: Arc<[i16]>,
        c4_rate_hz: f32,
    },
    ResetRom {
        bank: usize,
    },
    SetRegion {
        bank: usize,
        region: SampleRegion,
    },
}

#[derive(Clone, Debug)]
pub struct BankSlotMeta {
    pub label: String,
    pub frames: usize,
    pub sample_rate: u32,
    pub peaks: [f32; 64],
}

impl BankSlotMeta {
    fn from_wav(wav: &DecodedWav) -> Self {
        Self { label: wav.name.clone(), frames: wav.samples.len(), sample_rate: wav.original_sr, peaks: wav.peaks }
    }

    fn rom_default(bank: usize) -> Self {
        let mut peaks = [0.0_f32; 64];
        for (i, slot) in peaks.iter_mut().enumerate() {
            let t = i as f32 / 64.0;
            *slot = match bank {
                0 => (1.0 - 0.75 * t) * 0.85,
                1 => {
                    if (i % 8) < 3 {
                        0.80
                    } else {
                        0.45
                    }
                }
                2 => 0.55 + 0.30 * (t * core::f32::consts::TAU * 2.0).sin().abs(),
                _ => (1.0 - 0.80 * t) * 0.90,
            };
        }
        Self {
            label: ROM_LABELS[bank.min(NUM_BANKS - 1)].to_string(),
            frames: ROM_WAVE_LEN,
            sample_rate: 48_000,
            peaks,
        }
    }
}

pub struct SamplerBankUi {
    pub active_bank: usize,
    pub path_input: String,
    pub status_msg: String,
    pub slots: [BankSlotMeta; NUM_BANKS],
    pub samples: [Option<DecodedWav>; NUM_BANKS],
    pub regions: [SampleRegion; NUM_BANKS],
    pub extended: Option<Arc<ExtendedSampler>>,
    pub window: SamplerWindow,
}

impl Default for SamplerBankUi {
    fn default() -> Self {
        Self {
            active_bank: 0,
            path_input: String::new(),
            status_msg: "Drop .wav file(s) anywhere on window to load into B0-B3.".to_string(),
            slots: core::array::from_fn(BankSlotMeta::rom_default),
            samples: core::array::from_fn(|_| None),
            regions: [SampleRegion::default(); NUM_BANKS],
            extended: None,
            window: SamplerWindow::Off,
        }
    }
}

impl SamplerBankUi {
    fn extended_enabled(&self) -> bool {
        self.extended.as_deref().is_some_and(|sampler| sampler.enabled)
    }

    fn bank_count(&self) -> usize {
        if self.extended_enabled() { EXTENDED_BANKS } else { NUM_BANKS }
    }

    pub fn lane_bank(&self, patch: &leviathan_dsp::LanePatch) -> usize {
        leviathan_dsp::sampler::window_bank(&patch.resolve_lock(&Default::default()), self.bank_count())
    }

    pub fn bank_label(&self, bank: usize) -> Option<&str> {
        if let Some(memory) = self.extended.as_deref().filter(|m| m.enabled) {
            memory.banks.get(bank)?.as_ref().map(|wav| wav.name.as_str())
        } else {
            self.slots.get(bank).map(|slot| slot.label.as_str())
        }
    }

    pub fn assign_bank(&self, patch: &mut leviathan_dsp::LanePatch) -> bool {
        if patch.machine != leviathan_dsp::MachineKind::VarSampler
            || self.bank_label(self.active_bank).is_none()
            || self.lane_bank(patch) == self.active_bank {
            return false;
        }
        // Use the centre of the bank's normalized interval, away from quantization edges.
        patch.params[3] = (self.active_bank as f32 + 0.5) / self.bank_count() as f32;
        true
    }

    fn frame_limit(&self) -> usize {
        if self.extended_enabled() { EXTENDED_FRAMES } else { MAX_WAVE_LEN }
    }

    fn apply_decoded(&mut self, bank: usize, wav: DecodedWav) -> BankAction {
        if let Some(sampler) = self.extended.as_mut().filter(|sampler| sampler.enabled) {
            self.status_msg = format!("Loaded B{bank}: {}", wav.name);
            Arc::make_mut(sampler).banks[bank] = Some(wav);
            return BankAction::Extended(Arc::clone(sampler));
        }
        let b = bank % NUM_BANKS;
        let action = BankAction::Load {
            bank: b,
            samples: Arc::clone(&wav.samples),
            c4_rate_hz: wav.c4_rate_hz,
        };
        self.set_sample(b, wav);
        action
    }

    fn set_sample(&mut self, b: usize, wav: DecodedWav) {
        self.slots[b] = BankSlotMeta::from_wav(&wav);
        self.status_msg = format!(
            "Loaded B{}: {} ({} -> {} fr @ {} Hz)",
            b,
            wav.name,
            wav.original_frames,
            wav.samples.len(),
            wav.original_sr
        );
        self.samples[b] = Some(wav);
    }

    pub fn restore(
        &mut self,
        samples: [Option<DecodedWav>; NUM_BANKS],
        regions: [SampleRegion; NUM_BANKS],
        extended: Option<Arc<ExtendedSampler>>,
        window: SamplerWindow,
    ) {
        *self = Self::default();
        self.regions = regions;
        self.extended = extended;
        self.window = window;
        for (bank, sample) in samples.into_iter().enumerate() {
            if let Some(sample) = sample {
                self.set_sample(bank, sample);
            }
        }
        self.status_msg = "Restored project sample banks.".to_string();
    }

    pub fn poll_drag_and_drop(&mut self, ctx: &egui::Context) -> (bool, Vec<BankAction>) {
        let hovering = ctx.input(|i| {
            i.raw
                .hovered_files
                .iter()
                .any(|f| !is_wgsl_file("", f.path.as_deref()))
        });
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        let mut actions = Vec::new();
        let mut wav_offset = 0usize;

        for df in &dropped {
            if is_wgsl_file(&df.name, df.path.as_deref()) {
                continue;
            }
            let target_bank = (self.active_bank + wav_offset) % self.bank_count();
            wav_offset += 1;
            let res = if let Some(bytes) = df.bytes.as_deref() {
                let label = if df.name.is_empty() {
                    "dropped.wav"
                } else {
                    &df.name
                };
                decode_sampler_wav(label, bytes, self.frame_limit())
            } else if let Some(path) = df.path.as_deref() {
                load_wav_file(path, self.frame_limit())
            } else {
                Err("Dropped file had no path or bytes".to_string())
            };

            match res {
                Ok(wav) => actions.push(self.apply_decoded(target_bank, wav)),
                Err(err) => {
                    self.status_msg = format!("WAV drop error (B{target_bank}): {err}");
                }
            }
        }

        (hovering, actions)
    }

    pub fn draw(&mut self, ui: &mut egui::Ui, hovering_file: bool) -> Vec<BankAction> {
        let mut actions = Vec::new();
        ui.separator();
        ui.heading("VarSampler Banks (WAV Drag & Drop)");

        let mut extended = self.extended_enabled();
        if ui.checkbox(&mut extended, "Extended banks").changed() {
            let sampler = self.extended.get_or_insert_with(|| Arc::new(ExtendedSampler::default()));
            Arc::make_mut(sampler).enabled = extended;
            if !extended { self.active_bank = self.active_bank.min(NUM_BANKS - 1); }
            actions.push(BankAction::Extended(Arc::clone(sampler)));
        }
        let before_window = self.window;
        let modes = [(SamplerWindow::Off, "Off"), (SamplerWindow::Trim, "Trim"),
            (SamplerWindow::Slices4, "4 slices"), (SamplerWindow::Slices8, "8 slices"),
            (SamplerWindow::Slices16, "16 slices")];
        let selected = modes.iter().find(|(mode, _)| *mode == self.window).map_or("Off", |(_, label)| *label);
        egui::ComboBox::from_label("Step playback window").selected_text(selected).show_ui(ui, |ui| {
            for (mode, label) in modes { ui.selectable_value(&mut self.window, mode, label); }
        });
        if self.window != before_window { actions.push(BankAction::SetWindow(self.window)); }

        if hovering_file {
            ui.colored_label(
                egui::Color32::from_rgb(110, 220, 255),
                format!(
                    ">> Release to load .wav into Bank B{} (multi-file fills B0-B{}) <<",
                    self.active_bank, self.bank_count() - 1
                ),
            );
        }

        ui.horizontal_wrapped(|ui| {
            for b in 0..self.bank_count() {
                if ui
                    .selectable_label(self.active_bank == b, format!("B{b}"))
                    .clicked()
                {
                    self.active_bank = b;
                }
            }
            if ui.button(if extended { "Clear Bank" } else { "Reset ROM" }).clicked() {
                let b = self.active_bank;
                if let Some(sampler) = self.extended.as_mut().filter(|sampler| sampler.enabled) {
                    Arc::make_mut(sampler).banks[b] = None;
                    self.status_msg = format!("Cleared B{b}.");
                    actions.push(BankAction::Extended(Arc::clone(sampler)));
                } else {
                    self.slots[b] = BankSlotMeta::rom_default(b);
                    self.samples[b] = None;
                    self.status_msg = format!("Restored B{b} to procedural ROM wave.");
                    actions.push(BankAction::ResetRom { bank: b });
                }
            }
        });

        let bank = self.active_bank;
        let (meta, before) = if let Some(sampler) = self.extended.as_deref().filter(|sampler| sampler.enabled) {
            let meta = sampler.banks[bank].as_ref().map(BankSlotMeta::from_wav).unwrap_or_else(|| BankSlotMeta {
                label: "Empty".into(), frames: 0, sample_rate: 0, peaks: [0.0; 64],
            });
            (meta, sampler.regions[bank])
        } else {
            (self.slots[bank].clone(), self.regions[bank])
        };
        ui.monospace(format!(
            "B{}: {} ({} fr @ {} Hz)",
            bank, meta.label, meta.frames, meta.sample_rate
        ));

        let mut region = before;
        ui.horizontal_wrapped(|ui| {
            let mut start = region.trim_start * 100.0;
            let mut end = region.trim_end * 100.0;
            ui.label("Start");
            if ui
                .add(
                    egui::DragValue::new(&mut start)
                        .range(0.0..=end)
                        .speed(0.25)
                        .suffix("%"),
                )
                .changed()
            {
                region.trim_start = (start / 100.0).min(region.trim_end);
            }
            ui.label("End");
            if ui
                .add(
                    egui::DragValue::new(&mut end)
                        .range(region.trim_start * 100.0..=100.0)
                        .speed(0.25)
                        .suffix("%"),
                )
                .changed()
            {
                region.trim_end = (end / 100.0).max(region.trim_start);
            }
            ui.checkbox(&mut region.loop_enabled, "Sustain Loop")
                .on_hover_text("Repeat the trimmed region while the lane gate is high");
        });
        if before != region {
            if let Some(sampler) = self.extended.as_mut().filter(|sampler| sampler.enabled) {
                Arc::make_mut(sampler).regions[bank] = region;
                actions.push(BankAction::Extended(Arc::clone(sampler)));
            } else {
                self.regions[bank] = region;
                actions.push(BankAction::SetRegion { bank, region });
            }
        }
        let trim = region.frames(meta.frames);
        egui::Frame::canvas(ui.style()).show(ui, |ui| {
            let (resp, painter) =
                ui.allocate_painter(egui::vec2(ui.available_width(), 38.0), egui::Sense::hover());
            let rect = resp.rect;
            let mid_y = rect.center().y;
            let half_h = rect.height() * 0.44;
            let stroke = egui::Stroke::new(1.5_f32, egui::Color32::from_rgb(95, 195, 250));
            let width = rect.width() / meta.frames.max(1) as f32;
            let start_x = rect.left() + trim.start as f32 * width;
            let end_x = rect.left() + trim.end as f32 * width;

            for (i, &pk) in meta.peaks.iter().enumerate() {
                let x = rect.left() + (i as f32 + 0.5) * (rect.width() / 64.0);
                let dy = (pk * half_h).max(1.0);
                let color = if x >= start_x && x < end_x {
                    stroke.color
                } else {
                    stroke.color.gamma_multiply(0.3)
                };
                painter.line_segment(
                    [egui::pos2(x, mid_y - dy), egui::pos2(x, mid_y + dy)],
                    egui::Stroke::new(stroke.width, color),
                );
            }
            for (x, color) in [
                (start_x, egui::Color32::LIGHT_GREEN),
                (end_x, egui::Color32::LIGHT_RED),
            ] {
                painter.line_segment(
                    [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
                    egui::Stroke::new(1.0_f32, color),
                );
            }
        });

        ui.horizontal_wrapped(|ui| {
            let path_width = (ui.available_width() - 80.0).max(120.0);
            ui.add(
                egui::TextEdit::singleline(&mut self.path_input)
                    .desired_width(path_width)
                    .hint_text("/path/to/sample.wav"),
            );
            if ui.button("Load WAV").clicked() {
                let trimmed = self.path_input.trim().to_string();
                if !trimmed.is_empty() {
                    match load_wav_file(Path::new(&trimmed), self.frame_limit()) {
                        Ok(wav) => {
                            let b = self.active_bank;
                            actions.push(self.apply_decoded(b, wav));
                        }
                        Err(err) => {
                            self.status_msg = format!("Load failed: {err}");
                        }
                    }
                }
            }
        });

        ui.small(&self.status_msg);
        actions
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn studio_bank_assignment_round_trips_through_dsp_and_preserves_other_macros() {
        use leviathan_dsp::{MachineKind, LanePatch};
        let mut ui = SamplerBankUi::default();
        let mut patch = LanePatch::for_machine_with_calibration(MachineKind::VarSampler);
        let defaults = patch.params;
        for extended in [false, true] {
            if extended {
                ui.extended = Some(Arc::new(ExtendedSampler::default()));
            }
            for bank in 0..ui.bank_count() {
                ui.active_bank = bank;
                if extended {
                    assert!(!ui.assign_bank(&mut patch));
                    ui.apply_decoded(bank, DecodedWav {
                        name: format!("{bank}.wav"), samples: Arc::from([0, 1, 2]),
                        c4_rate_hz: 48000., original_frames: 3, original_sr: 48000, peaks: [0.; 64],
                    });
                }
                ui.assign_bank(&mut patch);
                assert_eq!(ui.lane_bank(&patch), bank);
                assert!(!ui.assign_bank(&mut patch));
                let mut params = patch.params;
                params[3] = defaults[3];
                assert_eq!(params, defaults);
            }
        }
        let mut other = LanePatch::for_machine(MachineKind::SubBass);
        assert!(!ui.assign_bank(&mut other));
    }

    #[test]
    fn wgsl_file_drops_do_not_trigger_wav_bank_errors() {
        let mut bank_ui = SamplerBankUi::default();
        let initial_status = bank_ui.status_msg.clone();
        let ctx = egui::Context::default();

        let mut raw = egui::RawInput::default();
        raw.hovered_files.push(egui::HoveredFile {
            path: Some(std::path::PathBuf::from("live_patch.wgsl")),
            ..Default::default()
        });
        raw.dropped_files.push(egui::DroppedFile {
            name: "live_patch.wgsl".to_string(),
            bytes: Some(Arc::from(
                leviathan_gpu::STARTER_SHADER_TEMPLATE_WGSL.as_bytes(),
            )),
            ..Default::default()
        });

        let mut hovering_wav = true;
        let mut actions = Vec::new();
        let _ = ctx.run(raw, |ctx| {
            let (hov, act) = bank_ui.poll_drag_and_drop(ctx);
            hovering_wav = hov;
            actions = act;
        });

        assert!(!hovering_wav, ".wgsl hover must not trigger WAV hover banner");
        assert!(actions.is_empty(), ".wgsl drop must not emit WAV BankAction");
        assert_eq!(
            bank_ui.status_msg, initial_status,
            ".wgsl drop must not overwrite status_msg with WAV drop error"
        );
    }
}
