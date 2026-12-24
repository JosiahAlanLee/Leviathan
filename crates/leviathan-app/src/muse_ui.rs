// SPDX-License-Identifier: BSD-3-Clause
use eframe::egui;
use leviathan_dsp::muse::{Config, Route, HISTORICAL_PRESETS};
use serde::{Deserialize, Serialize};
#[derive(Default, Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub enabled: bool,
    pub patch: u8,
    pub custom: bool,
    pub intervals: [u8; 4],
    pub themes: [u8; 4],
    pub rest: bool,
    pub output: u8,
    pub byte_bank: u8,
    pub lamps: [u8; 8],
    pub lanes: [u8; 8],
    pub knobs: [u8; 8],
    pub depths: [f32; 8],
    pub glide_ms: [u16; 8],
}
pub fn lamp(i: u8) -> String {
    match i {
        0 => "Off".into(),
        1 => "On".into(),
        2 => "C½".into(),
        3..=8 => format!("C{}", [1, 2, 4, 8, 3, 6][i as usize - 3]),
        _ => format!("B{}", i - 8),
    }
}
impl Settings {
    pub fn config(self) -> Config {
        Config {
            enabled: self.enabled,
            patch: self.patch,
            custom: self.custom,
            intervals: self.intervals,
            themes: self.themes,
            rest: self.rest,
            output: self.output,
            byte_bank: self.byte_bank,
            routes: core::array::from_fn(|i| Route {
                lamp: self.lamps[i],
                lane: self.lanes[i],
                knob: self.knobs[i],
                depth: self.depths[i],
                glide_ms: self.glide_ms[i],
            }),
        }
    }
    pub fn panel(&mut self, ui: &mut egui::Ui, lights: u64) -> bool {
        let old = *self;
        ui.collapsing("Triadex Muse · shared clock", |ui| {
            ui.checkbox(&mut self.enabled, "Follow transport");
            ui.add(
                egui::Slider::new(&mut self.byte_bank, 0..=5)
                    .text("ByteBus bank · 0 off")
                    .custom_formatter(|v, _| bank(v as u8)),
            );
            ui.add(
                egui::Slider::new(&mut self.output, 0..=8).text("Square output lane · 0 silent"),
            );
            egui::ComboBox::from_label("Panel")
                .selected_text(HISTORICAL_PRESETS[self.patch as usize].name)
                .show_ui(ui, |ui| {
                    for (i, p) in HISTORICAL_PRESETS.iter().enumerate() {
                        if ui
                            .selectable_value(&mut self.patch, i as u8, p.name)
                            .clicked()
                        {
                            self.custom = false;
                        }
                    }
                });
            if ui.checkbox(&mut self.custom, "Edit taps").changed() && self.custom {
                let p = HISTORICAL_PRESETS[self.patch as usize].patch;
                self.intervals = p.intervals.map(|t| t.index());
                self.themes = p.themes.map(|t| t.index());
                self.rest = p.rest_zero;
            }
            if self.custom {
                for (name, v) in ["A", "B", "C", "D", "W", "X", "Y", "Z"]
                    .iter()
                    .zip(self.intervals.iter_mut().chain(&mut self.themes))
                {
                    ui.add(
                        egui::Slider::new(v, 0..=39)
                            .text(*name)
                            .custom_formatter(|n, _| lamp(n as u8)),
                    );
                }
                ui.checkbox(&mut self.rest, "Rest on zero");
            }
            ui.small("Lamp → lane (1–8) / macro (0–7) / depth");
            for i in 0..8 {
                ui.push_id(i, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(if lights & (1 << self.lamps[i]) != 0 {
                            "●"
                        } else {
                            "○"
                        });
                        egui::ComboBox::from_id_salt("lamp")
                            .width(52.)
                            .selected_text(lamp(self.lamps[i]))
                            .show_ui(ui, |ui| {
                                for n in 0..40 {
                                    ui.selectable_value(&mut self.lamps[i], n, lamp(n));
                                }
                            });
                        let mut l = self.lanes[i] + 1;
                        ui.add(egui::DragValue::new(&mut l).range(1..=8).prefix("L"));
                        self.lanes[i] = l - 1;
                        ui.add(
                            egui::DragValue::new(&mut self.knobs[i])
                                .range(0..=7)
                                .prefix("P"),
                        );
                        ui.add(
                            egui::DragValue::new(&mut self.depths[i])
                                .range(-1.0..=1.0)
                                .speed(0.01),
                        );
                        ui.add(
                            egui::DragValue::new(&mut self.glide_ms[i])
                                .speed(5.)
                                .range(0..=8000)
                                .suffix(" ms"),
                        )
                        .on_hover_text("Glide time constant. Zero uses the original 8 ms.");
                    })
                });
            }
        });
        old != *self
    }
}

pub fn bank(n: u8) -> String {
    if n == 0 {
        return "Off".into();
    }
    format!("{}–{}", lamp((n - 1) * 8), lamp(n * 8 - 1))
}
