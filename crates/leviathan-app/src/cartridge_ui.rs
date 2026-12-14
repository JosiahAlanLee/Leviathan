// SPDX-License-Identifier: BSD-3-Clause
use eframe::egui;
use leviathan_dsp::cartridge::{
    cathedral::{Cathedral, Params, Settings, Voicings, FACTORY},
    Cartridge,
};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(remote = "Settings")]
struct SettingsDef {
    root_hz: f32,
    chord: [f32; 4],
    #[serde(default)]
    voicing: f32,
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

pub(crate) fn editor(
    ui: &mut egui::Ui,
    p: &mut Params,
    live: Option<u8>,
    bank: &mut Voicings,
) -> bool {
    let previous = *bank;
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
    ui.small("Voicing 0 uses manual tuning. Slots 1–16 are shared by every pattern. A tracker Voicing lane overrides this selection.");
    ui.horizontal_wrapped(|ui| {
        ui.selectable_value(&mut s.voicing, 0., "Manual");
        for (i, notes) in bank.iter().enumerate() {
            ui.selectable_value(&mut s.voicing, (i + 1) as f32, format!("{:02}", i + 1))
                .on_hover_text(format!("{notes:.3?} st"));
        }
    });
    let slot = s.voicing as usize;
    if s.voicing != slot as f32 {
        ui.label(format!(
            "Blended tuning at {:.3}. Select a slot to edit.",
            s.voicing
        ));
    } else {
        if slot != 0 {
            ui.horizontal_wrapped(|ui| {
                if ui.small_button("Copy manual into slot").clicked() {
                    bank[slot - 1] = s.chord;
                }
                if ui.small_button("Copy slot to manual").clicked() {
                    s.chord = bank[slot - 1];
                }
                if ui.small_button("Restore factory slot").clicked() {
                    bank[slot - 1] = FACTORY[slot - 1];
                }
            });
        }
        let chord = if slot == 0 {
            &mut s.chord
        } else {
            &mut bank[slot - 1]
        };
        ui.horizontal_wrapped(|ui| {
            for (label, notes) in [
                ("Minor", [0., 3., 7., 12.]),
                ("Major 7", [0., 4., 7., 11.]),
                ("Open", [0., 7., 12., 19.]),
                ("Cluster", [0., 0.12, 7., 7.18]),
            ] {
                if ui.small_button(label).clicked() {
                    *chord = notes;
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            for (label, step) in [("−1 st", -1.), ("+1 st", 1.)] {
                let allowed = chord.iter().all(|v| (-12.0..=36.0).contains(&(v + step)));
                if ui.add_enabled(allowed, egui::Button::new(label)).clicked() {
                    *chord = chord.map(|v| v + step);
                }
            }
            if ui.small_button("Rotate").clicked() {
                chord.rotate_left(1);
            }
            if ui
                .add_enabled(chord[0] <= 24., egui::Button::new("Invert ↑"))
                .on_hover_text("Move the first string to the end and raise it an octave")
                .clicked()
            {
                chord.rotate_left(1);
                chord[3] += 12.;
            }
        });
        for (i, note) in chord.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                ui.label(format!("String {}", i + 1));
                ui.add(
                    egui::DragValue::new(note)
                        .range(-12.0..=36.0)
                        .speed(0.05)
                        .suffix(" st"),
                );
                for (label, step) in [("−8ve", -12.), ("+8ve", 12.)] {
                    if ui
                        .add_enabled(
                            (-12.0..=36.0).contains(&(*note + step)),
                            egui::Button::new(label),
                        )
                        .clicked()
                    {
                        *note += step;
                    }
                }
            });
        }
    }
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
    *p != before || *bank != previous
}
