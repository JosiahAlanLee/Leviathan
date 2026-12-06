// SPDX-License-Identifier: BSD-3-Clause
use eframe::egui;
use leviathan_dsp::drive::{Mode, Oversampling, Params};

pub fn draw(ui: &mut egui::Ui, params: &mut Params) {
    let modes = [
        (Mode::Tape, "Soft / Tape"),
        (Mode::Tube, "Tube"),
        (Mode::Diode, "Hard / Diode"),
        (Mode::Fold, "Fold"),
        (Mode::Crush, "Crush"),
    ];
    egui::ComboBox::from_id_salt("drive_mode")
        .selected_text(
            modes
                .iter()
                .find(|(mode, _)| *mode == params.mode)
                .unwrap()
                .1,
        )
        .show_ui(ui, |ui| {
            for (mode, label) in modes {
                ui.selectable_value(&mut params.mode, mode, label);
            }
        });
    ui.horizontal_wrapped(|ui| {
        ui.add(
            egui::DragValue::new(&mut params.drive_db)
                .range(0.0..=36.0)
                .speed(0.2)
                .prefix("Drive ")
                .suffix(" dB"),
        );
        ui.add(
            egui::DragValue::new(&mut params.mix)
                .range(0.0..=1.0)
                .speed(0.01)
                .prefix("Mix "),
        );
        ui.add(
            egui::DragValue::new(&mut params.tone)
                .range(0.0..=1.0)
                .speed(0.01)
                .prefix("Tone "),
        );
        ui.add_enabled(
            params.mode == Mode::Tube,
            egui::DragValue::new(&mut params.bias)
                .range(-1.0..=1.0)
                .speed(0.01)
                .prefix("Bias "),
        );
        ui.add(
            egui::DragValue::new(&mut params.output_db)
                .range(-60.0..=24.0)
                .speed(0.2)
                .prefix("Out ")
                .suffix(" dB"),
        );
        ui.checkbox(&mut params.auto_gain, "Auto gain");
    });
    if params.mode != Mode::Crush {
        ui.horizontal(|ui| {
            ui.label("Oversampling");
            for (rate, label) in [
                (Oversampling::X1, "1×"),
                (Oversampling::X2, "2×"),
                (Oversampling::X4, "4×"),
            ] {
                ui.selectable_value(&mut params.oversampling, rate, label);
            }
        });
    }
}
