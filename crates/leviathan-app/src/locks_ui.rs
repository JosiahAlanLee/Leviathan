use eframe::egui;
use leviathan_core::SOUND_PARAMS;
use leviathan_dsp::{LanePatch, MACHINE_SPECS};

use crate::param_ui;

pub fn draw_lane_patch_inspector(
    ui: &mut egui::Ui,
    lane: usize,
    patch: &mut LanePatch,
    calibrated: bool,
    native_fm: bool,
    grain_sampler: bool,
    perc_engine: crate::perc_ui::Engine,
) -> bool {
    let defaults = |machine| {
        if calibrated {
            LanePatch::for_machine_with_calibration(machine)
        } else {
            LanePatch::for_machine(machine)
        }
    };
    let mut dirty = false;
    let title = format!("Lane {} · {}", lane + 1, patch.machine.short_name());
    crate::audio_widgets::section_card(ui, &title, crate::ui_style::lane_color(lane), |ui| {
        ui.horizontal_wrapped(|ui| {
            let mut machine = patch.machine;
            egui::ComboBox::from_id_salt("lane_machine")
                .selected_text(machine.display_name())
                .show_ui(ui, |ui| {
                    for spec in &MACHINE_SPECS {
                        ui.selectable_value(&mut machine, spec.kind, spec.name);
                    }
                });
            let reset = ui
                .button("Reset patch")
                .on_hover_text("Restore default macro knobs for this machine")
                .clicked();
            if machine != patch.machine || reset {
                *patch = defaults(machine);
                dirty = true;
            }
        });
        let spec = crate::perc_ui::macro_spec(patch.machine, perc_engine);
        if native_fm && spec.kind == leviathan_dsp::MachineKind::FourOpFm {
            ui.small("Native OPM/OPZ: these knobs bend the register patch (edit it in the OPM editor) and leave it as it is at their defaults.");
        }
        let grain = grain_sampler && spec.kind == leviathan_dsp::MachineKind::VarSampler;
        for slot in 0..SOUND_PARAMS {
            ui.add_enabled_ui(!grain || (3..=5).contains(&slot), |ui| {
                dirty |= param_ui::draw_macro(ui, &spec, slot, &mut patch.params[slot], None);
            });
        }
    });
    dirty
}
