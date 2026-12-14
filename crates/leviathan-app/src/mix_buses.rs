// SPDX-License-Identifier: BSD-3-Clause
use crate::{drive_file::StoredDrive, lane_mix::StoredLaneDynamics, master_ui::MasterMeters};
use eframe::egui;
use leviathan_core::NUM_LANES;
use leviathan_dsp::buses::{Settings, Strip, GROUPS, IR, STRIPS};
use serde::{Deserialize, Serialize};
use leviathan_dsp::control::BUS_PARAMETERS;

pub const TARGETS: [(u16, &str); BUS_PARAMETERS.len()] = {
    let mut entries = [(0, ""); BUS_PARAMETERS.len()];
    let mut i = 0;
    while i < entries.len() {
        entries[i] = (BUS_PARAMETERS[i].id, BUS_PARAMETERS[i].name);
        i += 1;
    }
    entries
};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BusStrip {
    pub print_stem: bool,
    pub level: f32,
    pub balance: f32,
    pub mute: bool,
    pub solo: bool,
    pub dynamics: StoredLaneDynamics,
    pub drive: StoredDrive,
}

impl Default for BusStrip {
    fn default() -> Self {
        Self { print_stem: true, level: 1., balance: 0., mute: false, solo: false,
            dynamics: Default::default(), drive: Default::default() }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MixBuses {
    pub enabled: bool,
    pub routes: [u8; NUM_LANES],
    pub sends: [[f32; 2]; GROUPS],
    // Keep the original six-element array readable without migrations.
    pub strips: [BusStrip; IR],
    #[serde(skip_serializing_if = "zero_sends")]
    pub ir_sends: [f32; GROUPS],
    #[serde(skip_serializing_if = "default_return")]
    pub ir_return: BusStrip,
}

fn zero_sends(values: &[f32; GROUPS]) -> bool { *values == [0.; GROUPS] }
fn default_return(strip: &BusStrip) -> bool { *strip == BusStrip::default() }

impl MixBuses {
    pub fn is_default(&self) -> bool { *self == Self::default() }

    pub fn settings(&self) -> Settings {
        Settings {
            enabled: self.enabled,
            routes: self.routes,
            sends: self.sends,
            ir_sends: self.ir_sends,
            strips: std::array::from_fn(|i| {
                let s = self.strips.get(i).unwrap_or(&self.ir_return);
                Strip {
                    level: s.level, balance: s.balance, mute: s.mute, solo: s.solo,
                    dynamics: s.dynamics.0, drive: s.drive.0,
                }
            }),
        }
    }

    pub fn draw(&mut self, ui: &mut egui::Ui, meters: &[MasterMeters; STRIPS],
        editor: &mut crate::convolution::Editor, impulse: &mut Option<std::sync::Arc<crate::capture::Take>>) {
        let now = ui.input(|i| i.time);
        let groups = ["Direct", "A", "B", "C", "D"];
        ui.collapsing("Mix buses & FX returns", |ui| {
            ui.checkbox(&mut self.enabled, "Enable bus mixer");
            ui.small("Grouped lanes use group sends instead of lane sends. Direct keeps the lane sends.");
            ui.small("Choose Buses / returns in C1–C8 or Morph to automate level, balance and group sends. Disabled buses ignore automation.");
            ui.add_enabled_ui(self.enabled, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for (lane, route) in self.routes.iter_mut().enumerate() {
                        ui.vertical(|ui| {
                            ui.label(format!("Lane {}", lane + 1));
                            egui::ComboBox::from_id_salt(("route", lane))
                                .width(66.).selected_text(groups[*route as usize])
                                .show_ui(ui, |ui| {
                                    for (i, name) in groups.iter().enumerate() {
                                        ui.selectable_value(route, i as u8, *name);
                                    }
                                });
                        });
                    }
                });
                ui.small("Solo a return to hear wet audio alone. Group solo selects which groups feed it.");
                editor.draw(ui, impulse);
                if impulse.is_none() { self.ir_return.solo = false; }
                for (i, strip) in self.strips.iter_mut().chain(std::iter::once(&mut self.ir_return)).enumerate() {
                    if i == IR && impulse.is_none() { continue; }
                    let name = ["Group A", "Group B", "Group C", "Group D", "Delay", "Echo / BEND", "Convolution"][i];
                    ui.push_id(("bus", i), |ui| {
                        ui.separator();
                        ui.horizontal_wrapped(|ui| {
                            ui.strong(name);
                            meters[i].draw(ui, now);
                            ui.toggle_value(&mut strip.mute, "Mute");
                            ui.toggle_value(&mut strip.solo, "Solo");
                            ui.add(egui::DragValue::new(&mut strip.level).prefix("Level ").speed(0.01).range(0.0..=2.0));
                            ui.add(egui::DragValue::new(&mut strip.balance).prefix("Bal ").speed(0.01).range(-1.0..=1.0));
                            if let Some(sends) = self.sends.get_mut(i) {
                                ui.add(egui::DragValue::new(&mut self.ir_sends[i]).prefix("IR ").speed(0.01).range(0.0..=1.0));
                                ui.checkbox(&mut strip.print_stem, "Stem").on_hover_text("Include this group in stem bundles");
                                for (value, label) in sends.iter_mut().zip(["Delay ", "FX "]) {
                                    ui.add(egui::DragValue::new(value).prefix(label).speed(0.01).range(0.0..=1.0));
                                }
                            }
                        });
                        ui.collapsing("Inserts", |ui| {
                            ui.small("High-pass → Compressor → Drive → Stereo width");
                            crate::mixer_ui::draw_dynamics(ui, NUM_LANES, &mut strip.dynamics.0);
                            ui.collapsing("Drive", |ui| crate::drive_ui::draw(ui, &mut strip.drive.0));
                        });
                    });
                }
            });
        });
    }
}
