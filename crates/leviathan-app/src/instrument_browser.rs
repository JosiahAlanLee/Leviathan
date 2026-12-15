//! A single catalogue for lane instruments and per-step overrides.
use eframe::egui;
use leviathan_dsp::{MachineKind, MACHINE_SPECS};

fn tags(kind: MachineKind) -> &'static str {
    use MachineKind::*;
    match kind {
        KickDrum | AnalogDrum | FmPercussion | ElectroPerc => "drum percussion rhythm",
        FourOpFm => "fm opm opz tx81z yamaha",
        SubBass | Bass | PolivoksSub | AcidLead => "bass synth",
        NoiseWash | Gendyn => "noise texture",
        PrismHarp => "string pluck resonance physical model rainbow av",
        VarSampler => "sample wav bank jungle grain",
        OtisKit => "sample wav slices drum kit",
        ChordStab | Ensemble => "chord poly",
        CzPhaseDist => "casio cz phase distortion",
        VastFunSynth | VastTriple => "kurzweil k2000 k2600 vast",
        WestCoastLpg => "low pass gate",
        OtisTranswave | OtisTwin | DigitalWave => "wavetable",
        ByteBusR2r | Sid => "chip",
        Fs77FormantFm => "vocal formant",
        DroidFoldedPhase | DroidFm | DroidInharmonic | DroidPhaseFeedback | DroidResonator
        | DroidCoupledPhase | DroidNeural | DroidRecurrent => "droid synthesis",
        DroidGranular | DroidImprint => "sample capture memory",
        Esq1Hybrid => "ensoniq esq1",
        Ion => "analog",
    }
}

fn matches(kind: MachineKind, query: &str) -> bool {
    if query.trim().is_empty() {
        return true;
    }
    let spec = kind.spec();
    let text = format!("{} {} {} {}", spec.name, spec.badge, spec.slug, tags(kind)).to_lowercase();
    query
        .split_whitespace()
        .all(|term| text.contains(&term.to_lowercase()))
}

// None is only offered for a step, where it means inherit the lane patch.
pub fn choose(ui: &mut egui::Ui, current: Option<MachineKind>, step: bool) -> Option<MachineKind> {
    let salt = if step { "step_machine" } else { "lane_machine" };
    let key = ui.make_persistent_id((salt, "search"));
    let mut selected = current;
    let popup = egui::ComboBox::from_id_salt(salt)
        .selected_text(current.map_or("Inherit lane", MachineKind::display_name))
        .close_behavior(egui::popup::PopupCloseBehavior::CloseOnClickOutside)
        .height(320.)
        .show_ui(ui, |ui| {
            let previous = ui.data_mut(|d| d.get_temp::<String>(key));
            let fresh = previous.is_none();
            let mut query = previous.unwrap_or_default();
            let field = ui.add(
                egui::TextEdit::singleline(&mut query)
                    .hint_text("Find a sound · drum, FM, WAV")
                    .desired_width(212.),
            );
            if fresh && !cfg!(target_os = "android") {
                field.request_focus();
            }
            let mut pick = |value, name| {
                if ui.selectable_label(current == value, name).clicked() {
                    selected = value;
                    field.surrender_focus();
                    ui.memory_mut(|m| m.close_popup());
                }
            };
            if step {
                pick(None, "Inherit lane");
            }
            let mut count = 0;
            for spec in &MACHINE_SPECS {
                if matches(spec.kind, &query) {
                    pick(Some(spec.kind), spec.name);
                    count += 1;
                }
            }
            if count == 0 {
                ui.weak("No matching instruments");
            }
            ui.data_mut(|d| d.insert_temp(key, query));
        });
    if popup.inner.is_none() {
        ui.data_mut(|d| d.remove::<String>(key));
    }
    selected
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalogue_matches_names_badges_and_multi_word_search() {
        for spec in &MACHINE_SPECS {
            assert!(matches(spec.kind, spec.name));
            assert!(matches(spec.kind, spec.badge));
            assert!(matches(spec.kind, spec.slug));
        }
        assert!(matches(MachineKind::FourOpFm, "TX81Z  fm"));
        assert!(matches(MachineKind::OtisKit, "drum wav"));
        assert!(!matches(MachineKind::VarSampler, "drum wav"));
    }
}
