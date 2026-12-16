use eframe::egui;
use leviathan_dsp::otis_kit::{self, VelocityCurve};
use leviathan_dsp::{MachineKind, MachineSpec, TwinLoopMode};

mod units;

pub(crate) fn macro_suffix(machine: MachineKind, slot: usize, value: f32) -> String {
    units::read(machine, slot, value)
        .map(|r| format!(" · {}", r.compact))
        .unwrap_or_default()
}

pub(crate) fn describe_macro(machine: MachineKind, slot: usize, value: f32) -> String {
    match units::read(machine, slot, value) {
        Some(r) => format!("{} · {value:.3}", r.detail),
        None => format!("{value:.3}"),
    }
}

// Paint over the bar without changing its drag target or the inspector width.
fn paint_reading(ui: &egui::Ui, rect: egui::Rect, text: &str) {
    let painter = ui.painter();
    let layout = |text: &str| painter.layout_no_wrap(
        text.to_owned(),
        egui::FontId::proportional(11.0),
        egui::Color32::WHITE,
    );
    let mut label = layout(text);
    if label.size().x + 6.0 > rect.width() {
        // Keep the vowel visible in narrow drawers.
        if let Some((vowel, _)) = text.split_once("  ") {
            label = layout(vowel);
        }
    }
    if label.size().x + 6.0 <= rect.width() {
        let bounds = egui::Rect::from_center_size(rect.center(), label.size());
        painter.rect_filled(bounds.expand2(egui::vec2(2., 0.)), 2., egui::Color32::from_black_alpha(155));
        painter.galley(bounds.min, label, egui::Color32::WHITE);
    }
}

pub const MODE_GRIT_SLOT: usize = 7;
const KIT_GAIN_HELP: &str =
    "Relative hit gain at the stored MIDI velocity, before slot level and mixing.";

pub fn draw_macro(
    ui: &mut egui::Ui,
    machine: &MachineSpec,
    slot: usize,
    value: &mut f32,
    inherited: Option<f32>,
) -> bool {
    draw_macro_styled(ui, machine, slot, value, inherited, false)
}

pub fn draw_macro_styled(
    ui: &mut egui::Ui,
    machine: &MachineSpec,
    slot: usize,
    value: &mut f32,
    inherited: Option<f32>,
    locked: bool,
) -> bool {
    if machine.kind == MachineKind::OtisTwin && slot == MODE_GRIT_SLOT {
        return draw_mode_grit(ui, value, inherited);
    }

    let accent = if locked {
        crate::ui_style::ACCENT_AMBER
    } else if inherited.is_some() {
        crate::ui_style::TEXT_MUTED
    } else {
        crate::ui_style::ACCENT_CYAN
    };
    let name = machine.params[slot].name;
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let label_text = egui::RichText::new(name)
            .size(12.0)
            .color(if locked {
                crate::ui_style::ACCENT_AMBER
            } else {
                crate::ui_style::TEXT_PRIMARY
            });
        ui.add_sized([74.0, 18.0], egui::Label::new(label_text).truncate());

        let bar_w = (ui.available_width() - 58.0).clamp(64.0, 150.0);
        let bar_resp = crate::audio_widgets::filled_param_bar(ui, value, 0.0, 1.0, accent, bar_w);
        changed |= bar_resp.changed();

        let dv = egui::DragValue::new(value)
            .range(0.0..=1.0)
            .clamp_existing_to_range(inherited.is_none())
            .speed(0.005)
            .fixed_decimals(2)
            .update_while_editing(false);
        let dv_resp = ui.add_sized([46.0, 18.0], dv);
        let mut tip = format!(
            "Parameter P{slot} ({name}) · normalized value 0–1. Drag the bar or click the value for precise entry."
        );
        if let Some(reading) = units::read(machine.kind, slot, *value) {
            paint_reading(ui, bar_resp.rect, &reading.compact);
            tip.push_str(&format!("\n{} · {:.3}", reading.detail, *value));
        }
        if machine.kind == MachineKind::Fs77FormantFm && slot == 3 {
            tip.push_str("\nVowels /u/ → /o/ → /a/ → /e/ → /i/. F1 spans 290–730 Hz and F2 spans 870–2290 Hz.");
        }
        if machine.kind == MachineKind::PrismHarp {
            tip.push_str("\n");
            tip.push_str([
                "Pick position. Center suppresses even harmonics.",
                "Ring time, from short plucks to sustained chords.",
                "Higher values let the upper partials decay more slowly.",
                "Sympathetic excitation across strings with shared harmonics.",
                "Stretch the tuning of upper partials.",
                "Low, middle or high register. The middle register begins at D3.",
                "Damp the last plucked string on gate release. Zero lets it ring.",
                "Output gain before the lane mixer.",
            ][slot]);
        }
        if let Some(meaning) = droid_macro_help(machine.kind, slot, *value) {
            tip.push_str("\n");
            tip.push_str(&meaning);
        }
        bar_resp.on_hover_text(&tip);
        let mut dv_resp = dv_resp.on_hover_text(&tip);
        if let Some(base) = inherited {
            dv_resp = dv_resp.on_hover_text(format!("Unlocked value · {}", describe_macro(machine.kind, slot, base)));
        }
        changed |= dv_resp.changed();
    });
    changed
}

fn droid_macro_help(machine: MachineKind, slot: usize, value: f32) -> Option<String> {
    if matches!(machine, MachineKind::DroidResonator | MachineKind::DroidCoupledPhase
        | MachineKind::DroidNeural | MachineKind::DroidRecurrent
        | MachineKind::DroidGranular | MachineKind::DroidImprint)
    {
        return droid_graph_macro_help(machine, slot, value);
    }
    use MachineKind::{DroidFm, DroidFoldedPhase, DroidInharmonic, DroidPhaseFeedback};
    if !matches!(machine, DroidFoldedPhase | DroidFm | DroidInharmonic | DroidPhaseFeedback) {
        return None;
    }
    let p = value.clamp(0.0, 1.0);
    Some(match (machine, slot) {
        (DroidFoldedPhase, 0) => format!("Phase-warp knee: {:.1}% of the cycle.", 100.0 * (0.12 + 0.76 * p)),
        (DroidFoldedPhase, 1) => format!("Sine-fold angle: {:.2} radians.", 1.57 + 5.0 * p),
        (DroidFm, 0) => format!("Phase-modulation index: {:.2} radians.", 0.1 + 7.0 * p),
        (DroidFm, 1) => format!("Modulator frequency: {:.2} times the note frequency.", 1.0 + 5.0 * p),
        (DroidInharmonic, 0) => format!("Second partial: {:.3} times the note frequency.", 2.01 + 1.5 * p),
        (DroidInharmonic, 1) => format!("Third partial: {:.3} times the note frequency.", 3.79 + 2.0 * p),
        (DroidPhaseFeedback, 0) => format!("One-sample phase feedback: {:.2} radians.", 3.0 * p),
        (DroidPhaseFeedback, 1) => format!("Modulator frequency: {:.2} times the note frequency; depth: {:.2} radians.", 0.5 + 3.0 * p, 1.5 * p),
        (_, 2) => format!("Attack time constant: {:.1} ms. Default: 4 ms.", 1.0 + 300.0 * p * p),
        (_, 3) => format!("Release time constant: {:.1} ms. Default: 85 ms.", 5.0 + 2000.0 * p * p),
        (_, 4) => format!("Pitch bend: {:+.2} semitones. Center (0.5) leaves pitch unchanged.", 4.0 * p - 2.0),
        (_, 5) => format!("Phase offset: {:+.1} degrees. Center (0.5) adds no offset.", 180.0 * p - 90.0),
        (_, 6) => format!("Amplitude multiplier: {:.2}. Center (0.5) is unity.", 0.5 + p),
        (_, 7) => format!("Voice level: {:.0}%, before the lane mixer.", 100.0 * p),
        _ => return None,
    })
}

fn droid_graph_macro_help(machine: MachineKind, slot: usize, value: f32) -> Option<String> {
    use leviathan_dsp::droid_graph::{Filter, Shaper};
    use MachineKind::{DroidCoupledPhase, DroidNeural, DroidRecurrent, DroidResonator, DroidGranular, DroidImprint};

    let p = value.clamp(0.0, 1.0);
    let learned = matches!(machine, DroidNeural | DroidRecurrent);
    Some(match slot {
        0 => {
            let source = match machine {
                DroidResonator => format!("Excitation at each note-phase wrap: {:.3}.", 0.35 + 0.65 * p),
                DroidCoupledPhase => format!("Coupled-oscillator phase interaction: {:.3}.", 0.8 * p),
                DroidGranular | DroidImprint => format!("Lookback through available captured history: {:.0}%. Zero reads the newest complete grain/window; one the oldest.", 100.0 * p),
                _ => "First control of the factory spectral model.".to_owned(),
            };
            format!("{source} Also sets filter cutoff: {:.0} Hz before the cap at 40% of the sample rate.", 30.0 * 600.0_f32.powf(p))
        }
        1 => {
            let source = match machine {
                DroidGranular => format!("Grain duration: {:.1} ms, shortened to fit available history. ", 12.0 + 168.0 * p * p),
                DroidImprint => format!("Harmonic tilt exponent: {:+.2}; higher brightens the eight-harmonic imprint. ", 1.5 * (p - 0.5)),
                _ if learned => "Second control of the factory spectral model. ".to_owned(),
                _ => String::new(),
            };
            format!("{source}Shaper drive: {:.0}%. Sine-fold depth {:.2} cycles; ring wet mix {:.0}%; saturation gain {:.2}.",
                100.0 * p, 0.25 + 1.75 * p, 100.0 * p, 1.0 + 12.0 * p)
        }
        2 => {
            let source = match machine {
                DroidResonator => format!("Resonator neighbor coupling: {:.3}.", 0.12 * p),
                DroidCoupledPhase => format!("Secondary oscillator ratio: {:.2} times the note frequency.", 0.5 + 2.0 * p),
                DroidGranular => format!("Grain pitch offset: {:+.1} semitones relative to the note (C4 is original speed), bounded to 1/8–4×.", 24.0 * (p - 0.5)),
                DroidImprint => format!("Imprint phase offset: {:+.1} degrees.", 90.0 * (p - 0.5)),
                _ => "Third control of the factory spectral model.".to_owned(),
            };
            format!("{source} Ring-modulator ratio: {:.2} times the note frequency, capped at high notes.", 1.0 + 3.0 * p)
        }
        3 => {
            let source = match machine {
                DroidResonator => format!("Resonator damping per sample: {:.5}; larger values ring longer.", 0.985 + 0.0148 * p),
                DroidCoupledPhase => format!("Secondary phase influence: {:.1} degrees.", 90.0 * p),
                DroidGranular => format!("Position jitter: ±{:.0}% of lookback; new grain every {:.0}% of a grain's duration. At most two sine-squared windows overlap.", 18.0 * p, 100.0 * (1.0 - 0.5 * p)),
                DroidImprint => format!("Imprint persistence: {:.0}%; each 256-sample ramp moves {:.0}% toward the new analysis.", 100.0 * p, 100.0 * (1.0 - 0.9 * p)),
                _ => "Fourth control of the factory spectral model.".to_owned(),
            };
            format!("{source} Also sets filter resonance: {:.0}%.", 100.0 * p)
        }
        4 => format!("Shaper: {}. Nearest setting: 0 = Bypass, 1/3 = Sine fold, 2/3 = Ring, 1 = Saturate. Y controls drive; Z sets the ring-modulator ratio.",
            Shaper::from_index((3.0 * p + 0.5) as usize).label()),
        5 => format!("Filter: {}. Nearest setting: 0 = Bypass, 1/3 = Low pass, 2/3 = Band pass, 1 = High pass. X controls cutoff; W controls resonance.",
            Filter::from_index((3.0 * p + 0.5) as usize).label()),
        6 if learned => format!("Learned-spectrum wet mix: {:.0}%. Zero gives the source's sine fallback; full mix uses the factory harmonic model. Coefficients and mix interpolate over 32 samples.", 100.0 * p),
        6 if matches!(machine, DroidGranular | DroidImprint) => format!("Read live memory bank {}. Nearest of eight banks; use Droid memory to choose a capture source and Record/Overdub. Empty banks are silent; captured audio is session-only.", (p * 7.0 + 0.5) as usize + 1),
        6 => format!("Attack time constant: {:.1} ms. Default: 4 ms.", 1.0 + 300.0 * p * p),
        7 if machine == DroidRecurrent => format!("Recurrent control depth: {:.0}%. The four-state model evolves at 100 Hz and retains history through retriggers and releases; zero depth uses the direct X/Y/Z/W controls.", 100.0 * p),
        7 if machine == DroidGranular => format!("Grain direction: {}. Values below 0.5 play forward; 0.5 and above reverse newly spawned grains.", if p >= 0.5 { "Reverse" } else { "Forward" }),
        7 => format!("Release time constant: {:.1} ms. Default: 85 ms.", 5.0 + 2000.0 * p * p),
        _ => return None,
    })
}

pub(crate) fn scan_label(mode: TwinLoopMode) -> &'static str {
    match mode {
        TwinLoopMode::OneShot => "One shot",
        TwinLoopMode::Bidir => "Bidirectional",
        TwinLoopMode::FwdWrap => "Forward loop",
    }
}

fn draw_mode_grit(ui: &mut egui::Ui, value: &mut f32, inherited: Option<f32>) -> bool {
    let (original_mode, grit) = TwinLoopMode::decode(*value);
    let mut mode = original_mode;
    let original_percent = grit * 100.0;
    let mut percent = original_percent;
    let response = ui.horizontal_wrapped(|ui| {
        ui.label("Scan mode");
        egui::ComboBox::from_id_salt("otis_twin_scan_mode")
            .selected_text(scan_label(mode))
            .width(100.0)
            .show_ui(ui, |ui| {
                for item in [
                    TwinLoopMode::OneShot,
                    TwinLoopMode::Bidir,
                    TwinLoopMode::FwdWrap,
                ] {
                    ui.selectable_value(&mut mode, item, scan_label(item));
                }
            });
        ui.label("Grit");
        ui.add(
            egui::DragValue::new(&mut percent)
                .range(0.0..=100.0)
                .speed(0.5)
                .fixed_decimals(2)
                .suffix("%")
                .update_while_editing(false),
        )
        .on_hover_text("Reduces the oscillator's update rate and resolution.");
        if percent >= 50.0 {
            ui.weak("Strong lo-fi coloration");
        }
    });
    if let Some(base) = inherited {
        response.response.on_hover_ui(|ui| {
            let (mode, grit) = TwinLoopMode::decode(base);
            ui.label(format!(
                "Unlocked setting · {} · {:.2}% grit",
                scan_label(mode),
                grit * 100.0
            ));
        });
    }
    // Opening and dismissing the number editor can round the displayed value.
    let grit_edited = (percent * 100.0).round() != (original_percent * 100.0).round();
    if mode == original_mode && !grit_edited {
        return false;
    }
    let encoded = mode.encode(if grit_edited { percent / 100.0 } else { grit });
    let changed = *value != encoded;
    *value = encoded;
    changed
}

fn kit_velocity_db(velocity: u8, curve: VelocityCurve) -> Option<f32> {
    otis_kit::velocity_gain_db_with(f32::from(velocity.min(127)) / 127.0, curve)
}

pub fn format_kit_velocity(velocity: u8, curve: VelocityCurve) -> String {
    match kit_velocity_db(velocity, curve) {
        None => "Silent".into(),
        Some(db) if db == 0.0 => "0 dB".into(),
        Some(db) => format!("{db:.2} dB"),
    }
}

fn parse_kit_velocity(input: &str, curve: VelocityCurve) -> Option<u8> {
    let input = input.trim().to_ascii_lowercase().replace('−', "-");
    let value = input.strip_suffix("db").unwrap_or(&input).trim_end();
    if matches!(value, "silent" | "-inf" | "-infinity" | "-∞") {
        return Some(0);
    }
    let db = value.parse::<f32>().ok().filter(|db| db.is_finite())?;
    let db = db.clamp(kit_velocity_db(1, curve).unwrap(), 0.0);
    (1..=127).min_by(|&left, &right| {
        let error = |velocity| (kit_velocity_db(velocity, curve).unwrap() - db).abs();
        error(left).total_cmp(&error(right))
    })
}

pub fn draw_kit_velocity(ui: &mut egui::Ui, velocity: &mut u8, curve: VelocityCurve) -> bool {
    let original = *velocity;
    ui.horizontal_wrapped(|ui| {
        ui.label("Kit velocity gain").on_hover_text(KIT_GAIN_HELP);
        ui.add(
            egui::DragValue::new(velocity)
                .range(0..=127)
                .custom_formatter(|value, _| format_kit_velocity(value as u8, curve))
                .custom_parser(|input| parse_kit_velocity(input, curve).map(f64::from))
                .update_while_editing(false),
        )
        .on_hover_text(KIT_GAIN_HELP);
    });
    *velocity != original
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_midi_velocity_round_trips_through_the_display() {
        for curve in VelocityCurve::ALL {
            for velocity in 0..=127 {
                assert_eq!(
                    parse_kit_velocity(&format_kit_velocity(velocity, curve), curve),
                    Some(velocity)
                );
            }
        }
        let chip = VelocityCurve::Chip;
        assert_eq!(parse_kit_velocity("−18.75 dB", chip), Some(94));
        assert_eq!(parse_kit_velocity("-9.8", chip), Some(110));
        assert_eq!(parse_kit_velocity("1e20", chip), Some(127));
        assert_eq!(parse_kit_velocity("-1e20", chip), Some(1));
        assert_eq!(parse_kit_velocity("-∞ dB", chip), Some(0));
        assert_eq!(parse_kit_velocity("NaN", chip), None);
        let soft = VelocityCurve::Soft;
        assert_eq!(format_kit_velocity(94, soft), "-6.25 dB");
        assert_eq!(parse_kit_velocity("-6.25 dB", soft), Some(94));
        assert_eq!(parse_kit_velocity("-1e20", soft), Some(1));
    }
}
