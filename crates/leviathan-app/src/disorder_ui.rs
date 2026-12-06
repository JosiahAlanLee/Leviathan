// SPDX-License-Identifier: BSD-3-Clause
//! Saved controls and editor for the finite disordered resonator body.

use eframe::egui;
use leviathan_dsp::disorder_resonator::{DisorderParams, Topology};
use serde::{Deserialize, Serialize};

pub(crate) fn default_base_hz() -> f32 {
    261.625_58
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoredTopology {
    Chain,
    Ring,
    #[default]
    Grid,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StoredDisorder {
    pub topology: StoredTopology,
    pub seed: u32,
    pub coupling: f32,
    pub disorder: f32,
    pub decay_s: f32,
    pub excite_position: f32,
    pub excite_width: f32,
    pub pickup_position: f32,
    pub pickup_spread: f32,
    pub input_gain: f32,
    pub strike_level: f32,
}

impl Default for StoredDisorder {
    fn default() -> Self {
        DisorderParams::default().into()
    }
}

impl From<DisorderParams> for StoredDisorder {
    fn from(p: DisorderParams) -> Self {
        Self {
            topology: match p.topology {
                Topology::Chain => StoredTopology::Chain,
                Topology::Ring => StoredTopology::Ring,
                Topology::Grid => StoredTopology::Grid,
            },
            seed: p.seed,
            coupling: p.coupling,
            disorder: p.disorder,
            decay_s: p.decay_s,
            excite_position: p.excite_position,
            excite_width: p.excite_width,
            pickup_position: p.pickup_position,
            pickup_spread: p.pickup_spread,
            input_gain: p.input_gain,
            strike_level: p.strike_level,
        }
    }
}

impl From<StoredDisorder> for DisorderParams {
    fn from(p: StoredDisorder) -> Self {
        // Preserve invalid values here: project validation must reject them,
        // rather than silently changing an authored or imported instrument.
        Self {
            topology: match p.topology {
                StoredTopology::Chain => Topology::Chain,
                StoredTopology::Ring => Topology::Ring,
                StoredTopology::Grid => Topology::Grid,
            },
            seed: p.seed,
            coupling: p.coupling,
            disorder: p.disorder,
            decay_s: p.decay_s,
            excite_position: p.excite_position,
            excite_width: p.excite_width,
            pickup_position: p.pickup_position,
            pickup_spread: p.pickup_spread,
            input_gain: p.input_gain,
            strike_level: p.strike_level,
        }
    }
}

pub(crate) fn editor(
    ui: &mut egui::Ui,
    base_hz: &mut f32,
    params: &mut DisorderParams,
    energy: Option<&[f32; 32]>,
) -> bool {
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        egui::ComboBox::from_id_salt("disorder_topology")
            .selected_text(params.topology.name())
            .show_ui(ui, |ui| {
                for topology in Topology::ALL {
                    changed |= ui
                        .selectable_value(&mut params.topology, topology, topology.name())
                        .changed();
                }
            });
        changed |= ui
            .add(egui::DragValue::new(&mut params.seed).prefix("Seed "))
            .changed();
    });
    ui.small("32 sites. Seed and topology edits retain the ringing body. Pulse Reset to clear it.");

    changed |= ui
        .add(
            egui::Slider::new(base_hz, 20.0..=2000.0)
                .logarithmic(true)
                .clamping(egui::SliderClamping::Edits)
                .text("Centre Hz"),
        )
        .changed();
    ui.small("V/Oct transposes this centre: 0 V = the displayed frequency. Coupling and disorder change the individual resonances.");
    changed |= ui
        .add(
            egui::Slider::new(&mut params.coupling, 0.0..=1.0)
                .clamping(egui::SliderClamping::Edits)
                .text("Coupling"),
        )
        .changed();
    changed |= ui
        .add(
            egui::Slider::new(&mut params.disorder, 0.0..=1.0)
                .clamping(egui::SliderClamping::Edits)
                .text("Disorder"),
        )
        .changed();
    changed |= ui
        .add(
            egui::Slider::new(&mut params.decay_s, 0.05..=20.0)
                .logarithmic(true)
                .clamping(egui::SliderClamping::Edits)
                .text("Decay to −60 dB / s"),
        )
        .changed();

    ui.separator();
    ui.strong("Excitation");
    changed |= ui
        .add(
            egui::Slider::new(&mut params.excite_position, 0.0..=1.0)
                .clamping(egui::SliderClamping::Edits)
                .text("Position"),
        )
        .changed();
    changed |= ui
        .add(
            egui::Slider::new(&mut params.excite_width, 0.0..=1.0)
                .clamping(egui::SliderClamping::Edits)
                .text("Width"),
        )
        .changed();
    changed |= ui
        .add(
            egui::Slider::new(&mut params.strike_level, 0.0..=1.0)
                .clamping(egui::SliderClamping::Edits)
                .text("Strike level"),
        )
        .changed();
    changed |= ui
        .add(
            egui::Slider::new(&mut params.input_gain, 0.0..=2.0)
                .clamping(egui::SliderClamping::Edits)
                .text("External input gain"),
        )
        .changed();
    ui.small("Strike injects at Position. External L enters there; external R enters at 1 − Position. Both excite the same body independently.");

    ui.separator();
    ui.strong("Stereo pickups");
    changed |= ui
        .add(
            egui::Slider::new(&mut params.pickup_position, 0.0..=1.0)
                .clamping(egui::SliderClamping::Edits)
                .text("Pickup centre"),
        )
        .changed();
    changed |= ui
        .add(
            egui::Slider::new(&mut params.pickup_spread, 0.0..=1.0)
                .clamping(egui::SliderClamping::Edits)
                .text("Pickup separation"),
        )
        .changed();
    ui.small("Separation 0 gives identical L/R. Separated pickups can have different levels as resonances concentrate in different sites.");

    let available = ui.available_width().max(120.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(available, 142.0), egui::Sense::hover());
    paint_body(ui.painter(), rect, params, energy);
    ui.small("Relative site energy · amber: strike · cyan: left pickup · green: right pickup. Positions follow site order.");
    if let Some(energy) = energy {
        let total: f32 = energy.iter().copied().sum();
        ui.monospace(format!("State energy {total:.6}"));
    } else {
        ui.small("Live site energy appears when the audio engine publishes this node.");
    }
    changed
}

fn paint_body(
    painter: &egui::Painter,
    rect: egui::Rect,
    p: &DisorderParams,
    energy: Option<&[f32; 32]>,
) {
    painter.rect_filled(rect, 4.0, crate::ui_style::BG_WELL);
    let body = rect.shrink(15.0);
    let positions: [egui::Pos2; 32] = core::array::from_fn(|i| {
        let point = match p.topology {
            Topology::Grid => {
                let row = i / 8;
                let col = if row % 2 == 0 { i % 8 } else { 7 - i % 8 };
                egui::vec2(col as f32 / 7.0, row as f32 / 3.0)
            }
            Topology::Chain => {
                let col = if i < 16 { i } else { 31 - i };
                egui::vec2(col as f32 / 15.0, if i < 16 { 0.2 } else { 0.8 })
            }
            Topology::Ring => {
                let angle = i as f32 * std::f32::consts::TAU / 32.0;
                egui::vec2(0.5 + angle.cos() * 0.48, 0.5 + angle.sin() * 0.48)
            }
        };
        body.min + egui::vec2(point.x * body.width(), point.y * body.height())
    });
    let edge = |a: usize, b: usize| {
        painter.line_segment(
            [positions[a], positions[b]],
            egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(50, 67, 77)),
        );
    };
    match p.topology {
        Topology::Chain | Topology::Ring => {
            for i in 0..31 {
                edge(i, i + 1);
            }
            if p.topology == Topology::Ring {
                edge(31, 0);
            }
        }
        Topology::Grid => {
            for i in 0..32 {
                if i % 8 < 7 {
                    edge(i, i + 1);
                }
                if i + 8 < 32 {
                    edge(i, (i / 8 + 1) * 8 + 7 - i % 8);
                }
            }
        }
    }
    let maximum = energy
        .map(|values| values.iter().copied().fold(0.0_f32, f32::max))
        .unwrap_or(0.0);
    for (i, point) in positions.into_iter().enumerate() {
        let value = energy.map_or(0.0, |v| {
            if maximum > 1.0e-16 {
                (v[i] / maximum).sqrt().clamp(0.0, 1.0)
            } else {
                0.0
            }
        });
        let color = egui::Color32::from_rgb(
            (55.0 + 130.0 * value) as u8,
            (70.0 + 155.0 * value) as u8,
            (78.0 + 150.0 * value) as u8,
        );
        painter.circle_filled(point, 2.6 + value * 2.0, color);
    }
    for (position, radius, color) in [
        (p.excite_position, 6.0, crate::ui_style::ACCENT_AMBER),
        (
            (p.pickup_position - p.pickup_spread * 0.5).clamp(0.0, 1.0),
            7.0,
            crate::ui_style::ACCENT_CYAN,
        ),
        (
            (p.pickup_position + p.pickup_spread * 0.5).clamp(0.0, 1.0),
            9.0,
            crate::ui_style::ACCENT_EMERALD,
        ),
    ] {
        let index = if p.topology == Topology::Ring {
            ((position.clamp(0.0, 1.0) * 32.0).round() as usize) % 32
        } else {
            (position.clamp(0.0, 1.0) * 31.0).round() as usize
        };
        painter.circle_stroke(positions[index], radius, egui::Stroke::new(1.3_f32, color));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serialization_preserves_every_control_and_rejects_unknown_topology() {
        for topology in Topology::ALL {
            let original = DisorderParams {
                topology,
                seed: u32::MAX,
                coupling: 0.125,
                disorder: 0.875,
                decay_s: 0.375,
                excite_position: 0.75,
                excite_width: 0.25,
                pickup_position: 0.625,
                pickup_spread: 0.5,
                input_gain: 1.75,
                strike_level: 0.375,
            };
            let encoded = serde_json::to_vec(&StoredDisorder::from(original)).unwrap();
            let decoded: StoredDisorder = serde_json::from_slice(&encoded).unwrap();
            assert_eq!(DisorderParams::from(decoded), original);
        }
        let default: StoredDisorder = serde_json::from_str("{}").unwrap();
        assert_eq!(DisorderParams::from(default), DisorderParams::default());
        assert!(serde_json::from_str::<StoredDisorder>(r#"{"topology":"unknown"}"#).is_err());
        let invalid: StoredDisorder = serde_json::from_str(r#"{"decay_s":-1}"#).unwrap();
        assert!(!DisorderParams::from(invalid).is_valid());
    }
}
