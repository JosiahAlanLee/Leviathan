// SPDX-License-Identifier: BSD-3-Clause
use eframe::egui;
use leviathan_dsp::cartridge::{
    cathedral::{Cathedral, Params, Settings},
    Cartridge,
};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(remote = "Settings")]
struct SettingsDef {
    root_hz: f32,
    chord: [f32; 4],
    intervals: [f32; 2],
    damping: f32,
    modulation: f32,
    rate_hz: f32,
    predelay_ms: f32,
    beats: f32,
    sync: bool,
    strings: f32,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Params")]
pub(crate) struct CathedralDef {
    program: f32,
    macros: [f32; 3],
    mix: f32,
    feedback: f32,
    freeze: bool,
    #[serde(with = "SettingsDef")]
    settings: Settings,
}

pub(crate) fn editor(ui: &mut egui::Ui, p: &mut Params, live: Option<u8>) -> bool {
    let before = *p;
    let names = Cathedral::PROGRAM_NAMES;
    let base = ((p.program + 0.5) as usize).min(7);
    let active = live.map_or(base, |v| usize::from(v & 7));
    ui.horizontal_wrapped(|ui| {
        ui.strong(format!("Live  {:02}  {}", active + 1, names[active]));
        ui.checkbox(&mut p.freeze, "Freeze");
    });
    ui.horizontal_wrapped(|ui| {
        for (i, name) in names.iter().enumerate() {
            if ui
                .selectable_label(i == base, format!("{}  {name}", i + 1))
                .clicked()
            {
                p.program = i as f32;
            }
        }
    });
    ui.small("Patched ByteBus bits 0–2 override the selected program.");
    for (value, name) in p.macros.iter_mut().zip(Cathedral::MACROS) {
        ui.add(egui::Slider::new(value, 0.0..=1.0).text(name));
    }
    ui.add(egui::Slider::new(&mut p.mix, 0.0..=1.0).text("Wet"));
    ui.add(egui::Slider::new(&mut p.feedback, 0.0..=1.0).text("FX return gain"));
    let s = &mut p.settings;
    ui.separator();
    ui.strong("Strings");
    ui.add(
        egui::Slider::new(&mut s.root_hz, 30.0..=880.0)
            .logarithmic(true)
            .text("Root Hz"),
    );
    ui.add(egui::Slider::new(&mut s.strings, 0.0..=1.0).text("Resonance mix"));
    ui.horizontal_wrapped(|ui| {
        for (label, notes) in [
            ("Minor", [0., 3., 7., 12.]),
            ("Major 7", [0., 4., 7., 11.]),
            ("Open", [0., 7., 12., 19.]),
            ("Cluster", [0., 0.12, 7., 7.18]),
        ] {
            if ui.small_button(label).clicked() {
                s.chord = notes;
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        for (i, note) in s.chord.iter_mut().enumerate() {
            ui.add(
                egui::DragValue::new(note)
                    .range(-12.0..=36.0)
                    .speed(0.05)
                    .suffix(" st"),
            )
            .on_hover_text(format!("String {} above root, in semitones", i + 1));
        }
    });
    ui.separator();
    ui.strong("Shimmer intervals");
    ui.horizontal_wrapped(|ui| {
        for shift in &mut s.intervals {
            ui.add(
                egui::DragValue::new(shift)
                    .range(-24.0..=24.0)
                    .speed(0.05)
                    .suffix(" st"),
            );
        }
    });
    ui.add(egui::Slider::new(&mut s.damping, 0.0..=1.0).text("Damping"));
    ui.add(egui::Slider::new(&mut s.modulation, 0.0..=1.0).text("Motion"));
    ui.add(
        egui::Slider::new(&mut s.rate_hz, 0.01..=12.0)
            .logarithmic(true)
            .text("Rate Hz"),
    );
    ui.checkbox(&mut s.sync, "Sync predelay to tempo");
    if s.sync || active == 7 {
        ui.add(
            egui::Slider::new(&mut s.beats, 0.0625..=2.0)
                .step_by(0.0625)
                .text("Beats"),
        );
    } else {
        ui.add(egui::Slider::new(&mut s.predelay_ms, 0.0..=1000.0).text("Predelay ms"));
    }
    *p != before
}
