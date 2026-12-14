// SPDX-License-Identifier: BSD-3-Clause
use eframe::egui;
use leviathan_dsp::resonators::{Bank, MODES};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(remote = "Bank", deny_unknown_fields)]
pub(crate) struct BankDef {
    hz: [f32; MODES],
    decay_ms: [f32; MODES],
    level: [f32; MODES],
    drive: f32,
    ceiling: f32,
    amount: f32,
}

pub(crate) fn is_default(bank: &Bank) -> bool { *bank == Bank::default() }

pub(crate) fn draw(ui: &mut egui::Ui, bank: &mut Bank) {
    ui.small("Eight parallel peaks. Amount adds their saturated sum to the dry signal. Zero clears the tail.");
    ui.horizontal_wrapped(|ui| {
        if ui.button("Exchange steel").clicked() { *bank = Bank::EXCHANGE; }
        if ui.button("Short brass").clicked() {
            *bank = Bank {
                hz: [174.6, 349.2, 523.8, 698.4, 873., 1047.6, 1222.2, 1396.8],
                decay_ms: [360., 310., 240., 200., 180., 160., 130., 110.],
                level: [1., 0.86, 0.62, 0.5, 0.4, 0.32, 0.25, 0.18],
                drive: 3., ceiling: 0.13, amount: 0.65,
            };
        }
        if ui.button("Glass").clicked() {
            *bank = Bank {
                hz: [261.63, 393., 741., 1127., 1732., 2681., 4060., 6260.],
                decay_ms: [2800., 3400., 2600., 2050., 1880., 1420., 970., 860.],
                level: [0.6, 0.85, 1., 1.2, 1., 0.8, 0.7, 0.5],
                drive: 9., ceiling: 0.18, amount: 0.8,
            };
        }
        if ui.button("Zero amount").clicked() { bank.amount = 0.; }
    });
    ui.horizontal_wrapped(|ui| {
        ui.add(egui::Slider::new(&mut bank.amount, 0.0..=2.0).text("Amount"));
        ui.add(egui::DragValue::new(&mut bank.drive).prefix("Drive ").speed(0.05).range(0.0..=16.0));
        ui.add(egui::DragValue::new(&mut bank.ceiling).prefix("Ceiling ").speed(0.005).range(0.01..=1.0));
    });
    ui.horizontal_wrapped(|ui| {
        ui.label("Transpose");
        for (label, steps) in [("−12", -12), ("−1", -1), ("+1", 1), ("+12", 12)] {
            let ratio = (steps as f32 / 12.).exp2();
            let next = bank.hz.map(|hz| hz * ratio);
            if ui.add_enabled(next.iter().all(|hz| (20.0..=20000.).contains(hz)),
                egui::Button::new(label)).clicked() { bank.hz = next; }
        }
    });
    egui::Grid::new("modes").striped(true).show(ui, |ui| {
        for label in ["Mode", "Hz", "Decay ms", "Level"] { ui.label(label); }
        ui.end_row();
        for i in 0..MODES {
            ui.label((i + 1).to_string());
            ui.add(egui::DragValue::new(&mut bank.hz[i]).speed(0.5).range(20.0..=20000.0));
            ui.add(egui::DragValue::new(&mut bank.decay_ms[i]).speed(2.0).range(20.0..=8000.0));
            ui.add(egui::DragValue::new(&mut bank.level[i]).speed(0.01).range(0.0..=2.0));
            ui.end_row();
        }
    });
    ui.small("Set a mode's level to zero to mute it. Automate Resonator amount in Buses / returns.");
}
