// SPDX-License-Identifier: BSD-3-Clause
use crate::{drive_file::StoredDrive, lane_mix::StoredLaneDynamics, master_ui::MasterMeters};
use eframe::egui;
use leviathan_core::NUM_LANES;
use leviathan_dsp::buses::{Settings, Strip, GROUPS, IR, STRIPS};
use serde::{Deserialize, Serialize};
use leviathan_dsp::control::BUS_PARAMETERS;
use leviathan_dsp::rhythmic_gain::Shape;

#[derive(Serialize, Deserialize)]
#[serde(remote = "Shape", deny_unknown_fields)]
struct ShapeDef {
    depth: f32,
    ticks: u8,
    offset: f32,
    hold: f32,
    recovery: f32,
    lead: f32,
    bend: f32,
}

fn default_shape(shape: &Shape) -> bool { *shape == Shape::default() }

fn draw_shape(ui: &mut egui::Ui, s: &mut Shape) {
    ui.horizontal_wrapped(|ui| {
        for (label, amount) in [("Exchange", 1.), ("Keys", 0.64), ("Drums", 0.26)] {
            if ui.button(label).clicked() {
                *s = Shape::EXCHANGE;
                s.depth *= amount;
            }
        }
        if ui.button("Zero depth").clicked() { s.depth = 0.; }
    });
    ui.horizontal_wrapped(|ui| {
        ui.add(egui::Slider::new(&mut s.depth, 0.0..=1.0).text("Depth"));
        let periods = [(3, "1/16"), (4, "1/8 triplet"), (6, "1/8"), (8, "1/4 triplet"),
            (9, "Dotted 1/8"), (12, "1/4"), (18, "Dotted 1/4"), (24, "1/2"),
            (48, "4 beats"), (96, "8 beats")];
        let current = periods.iter().find(|(ticks, _)| *ticks == s.ticks)
            .map_or_else(|| format!("{}/12 beat", s.ticks), |(_, label)| label.to_string());
        egui::ComboBox::from_id_salt("cycle").selected_text(current).show_ui(ui, |ui| {
            for (ticks, label) in periods {
                ui.selectable_value(&mut s.ticks, ticks, label);
            }
        });
    });
    ui.small("Timing in fractions of one cycle. Offset delays the dip. Lead starts it before the next hit.");
    ui.horizontal_wrapped(|ui| {
        ui.add(egui::DragValue::new(&mut s.offset).prefix("Offset ").speed(0.005).range(0.0..=1.0));
        ui.add(egui::DragValue::new(&mut s.hold).prefix("Hold ").speed(0.005)
            .range(0.0..=(s.recovery - 0.02).clamp(0., 0.75)));
        ui.add(egui::DragValue::new(&mut s.recovery).prefix("Full by ").speed(0.005)
            .range(s.hold + 0.02..=1. - s.lead));
        ui.add(egui::DragValue::new(&mut s.lead).prefix("Lead ").speed(0.005)
            .range(0.02..=(1. - s.recovery).clamp(0.02, 0.5)));
        ui.add(egui::DragValue::new(&mut s.bend).prefix("Bend ").speed(0.005).range(0.0..=1.0))
            .on_hover_text("Higher values bring the sound back sooner");
    });
    // Keep dependent endpoints valid after floating-point rounding at a limit.
    s.recovery = (s.hold + 0.02).max(s.recovery.min(1. - s.lead));
    if s.recovery > 1. - s.lead { s.lead = (1. - s.recovery - f32::EPSILON).max(0.02); }
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width().clamp(12., 460.), 64.), egui::Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 3., ui.visuals().extreme_bg_color);
    let graph = rect.shrink(3.);
    for i in 1..4 {
        let x = graph.left() + graph.width() * i as f32 / 4.;
        painter.line_segment([egui::pos2(x, graph.top()), egui::pos2(x, graph.bottom())],
            ui.visuals().widgets.noninteractive.bg_stroke);
    }
    let points = (0..=192).map(|i| {
        let t = i as f32 / 192.;
        egui::pos2(graph.left() + graph.width() * t, graph.bottom() - graph.height() * s.gain(t, s.depth))
    }).collect();
    painter.add(egui::Shape::line(points, egui::Stroke::new(2.0_f32, ui.visuals().selection.stroke.color)));
    ui.small("One cycle at the saved depth. Automate Duck depth in Buses / returns.");
}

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
    #[serde(default, with = "ShapeDef", skip_serializing_if = "default_shape")]
    pub shape: Shape,
    #[serde(default, with = "crate::resonator_ui::BankDef", skip_serializing_if = "crate::resonator_ui::is_default")]
    pub resonators: leviathan_dsp::resonators::Bank,
    #[serde(default, with = "crate::eq_file::strip", skip_serializing_if = "crate::eq_file::strip::is_default")]
    pub eq: leviathan_dsp::eq::EqSettings,
    #[serde(skip_serializing_if = "fully_wet")]
    pub insert_mix: f32,
}

fn fully_wet(mix: &f32) -> bool { *mix == 1. }

impl Default for BusStrip {
    fn default() -> Self {
        Self { print_stem: true, level: 1., balance: 0., mute: false, solo: false,
            dynamics: Default::default(), drive: Default::default(), shape: Shape::default(),
            resonators: Default::default(), eq: Default::default(), insert_mix: 1. }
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
                    dynamics: s.dynamics.0, drive: s.drive.0, shape: s.shape,
                    resonators: s.resonators, eq: s.eq, insert_mix: s.insert_mix,
                }
            }),
        }
    }

    pub fn draw(&mut self, ui: &mut egui::Ui, meters: &[MasterMeters; STRIPS], rate: u32,
        editor: &mut crate::convolution::Editor, impulse: &mut Option<std::sync::Arc<crate::capture::Take>>) {
        let now = ui.input(|i| i.time);
        let groups = ["Direct", "A", "B", "C", "D"];
        ui.collapsing("Mix buses & FX returns", |ui| {
            ui.checkbox(&mut self.enabled, "Enable bus mixer");
            ui.small("Grouped lanes use group sends instead of lane sends. Direct keeps the lane sends.");
            ui.small("Choose Buses / returns in C1–C8 or Morph to automate levels, sends, resonators, ducking and insert mix. Disabled buses ignore automation.");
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
                        ui.horizontal_wrapped(|ui| {
                            ui.add(egui::Slider::new(&mut strip.insert_mix, 0.0..=1.0).text("Insert mix"))
                                .on_hover_text("0 = strip input, 1 = processed. Rhythmic gain and fader follow the blend.");
                            if ui.button("Dry").clicked() { strip.insert_mix = 0.; }
                            if ui.button("Wet").clicked() { strip.insert_mix = 1.; }
                        });
                        ui.collapsing("Parametric EQ", |ui| {
                            ui.small("After resonators, before insert mix. The curve shows the wet EQ alone.");
                            ui.horizontal_wrapped(|ui| {
                                if ui.button("Exchange clicks").on_hover_text("Replace EQ with a 522 Hz cut and a high shelf").clicked() {
                                    strip.eq = Default::default();
                                    strip.eq.enabled = true;
                                    strip.eq.bands[2].hz = 522.;
                                    strip.eq.bands[2].gain_db = -6.5;
                                    strip.eq.bands[2].q = 8.;
                                    strip.eq.bands[4].hz = 1900.;
                                    strip.eq.bands[4].gain_db = 1.7;
                                }
                                if ui.button("Reset EQ").clicked() { strip.eq = Default::default(); }
                            });
                            crate::probe_ui::spectrum_eq(ui, &mut strip.eq, None, rate);
                        });
                        ui.collapsing("Tuned resonators", |ui| crate::resonator_ui::draw(ui, &mut strip.resonators));
                        ui.collapsing("Rhythmic gain", |ui| draw_shape(ui, &mut strip.shape));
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
