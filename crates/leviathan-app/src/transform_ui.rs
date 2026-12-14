// SPDX-License-Identifier: BSD-3-Clause
use eframe::egui;
use leviathan_dsp::{aggregate::tau::Params as Tau, waveset::Params as Waveset};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(remote = "Waveset")]
pub(crate) struct WavesetDef {
    repeats: f32,
    depth: f32,
    exchange: f32,
    grid_ms: f32,
    min_ms: f32,
    threshold: f32,
    mix: f32,
    reverse: bool,
    hold: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Tau")]
pub(crate) struct TauDef {
    blend: [f32; 5],
    speed: [f32; 5],
    levels: [f32; 3],
    mix: f32,
    hold: bool,
}

pub(crate) fn waveset(ui: &mut egui::Ui, p: &mut Waveset) -> bool {
    let before = *p;
    ui.horizontal_wrapped(|ui| {
        ui.checkbox(&mut p.hold, "Hold cycles");
        ui.checkbox(&mut p.reverse, "Reverse");
    });
    ui.add(
        egui::Slider::new(&mut p.repeats, 1.0..=16.0)
            .step_by(1.0)
            .text("Repeats"),
    );
    ui.add(
        egui::Slider::new(&mut p.depth, 1.0..=16.0)
            .step_by(1.0)
            .text("History depth"),
    );
    ui.add(egui::Slider::new(&mut p.exchange, 0.0..=1.0).text("A → B"));
    ui.add(egui::Slider::new(&mut p.grid_ms, 0.0..=50.0).text("Duration grid ms"));
    ui.add(egui::Slider::new(&mut p.min_ms, 0.0..=10.0).text("Minimum ms"));
    ui.add(egui::Slider::new(&mut p.threshold, 0.0..=0.25).text("Threshold"));
    ui.add(egui::Slider::new(&mut p.mix, 0.0..=1.0).text("Wet"));
    ui.small("Grid 0 keeps the measured duration. Bits 0–3 select history, 4 flips direction, 5 selects B.");
    *p != before
}

pub(crate) fn tau(ui: &mut egui::Ui, p: &mut Tau) -> bool {
    let before = *p;
    ui.checkbox(&mut p.hold, "Hold and loop capture");
    ui.small("Blend 0 = A, 1 = B. Rates apply to the held loop. ByteBus bits 0–4 select B by row.");
    for (i, name) in [
        "Partials",
        "Residual noise",
        "Attacks",
        "Spectral envelope",
        "Pitch",
    ]
    .iter()
    .enumerate()
    {
        ui.push_id(i, |ui| {
            ui.label(*name);
            ui.add(egui::Slider::new(&mut p.blend[i], 0.0..=1.0).text("A → B"));
            ui.add(egui::Slider::new(&mut p.speed[i], 0.0..=2.0).text("Rate ×"));
            if i < 3 {
                ui.add(egui::Slider::new(&mut p.levels[i], 0.0..=2.0).text("Level"));
            }
        });
    }
    ui.add(egui::Slider::new(&mut p.mix, 0.0..=1.0).text("Wet"));
    *p != before
}
