use eframe::egui;
use leviathan_core::NUM_LANES;
use leviathan_dsp::LanePatch;

use crate::lane_mix::LaneMix;

fn format_percent(value: f64) -> String {
    format!("{:.1}%", value * 100.0)
}

fn parse_percent(input: &str) -> Option<f64> {
    let input = input.trim().replace('−', "-");
    let (number, scale) = if let Some(raw) = input.strip_suffix(['x', 'X']) {
        (raw, 1.0)
    } else {
        (input.strip_suffix('%').unwrap_or(&input), 0.01)
    };
    number.trim().parse::<f64>().ok()
        .map(|value| value * scale)
        .filter(|value| value.is_finite())
}

fn format_pan(value: f64) -> String {
    if value == 0.0 {
        "C".into()
    } else {
        format!("{} {:.1}%", if value < 0.0 { "L" } else { "R" }, value.abs() * 100.0)
    }
}

fn parse_pan(input: &str) -> Option<f64> {
    let input = input.trim().to_ascii_lowercase().replace('−', "-");
    if matches!(input.as_str(), "c" | "center" | "centre") {
        return Some(0.0);
    }
    if input.ends_with('x') {
        return parse_percent(&input);
    }
    let (number, direction) = if let Some(rest) = input.strip_prefix('l').or_else(|| input.strip_suffix('l')) {
        (rest, Some(-1.0))
    } else if let Some(rest) = input.strip_prefix('r').or_else(|| input.strip_suffix('r')) {
        (rest, Some(1.0))
    } else {
        (input.as_str(), None)
    };
    let value = parse_percent(number)?;
    match direction {
        Some(sign) if value >= 0.0 => Some(sign * value),
        Some(_) => None,
        None => Some(value),
    }
}

fn percent_control(ui: &mut egui::Ui, value: &mut f32, max: f64) -> egui::Response {
    let original = f64::from(*value);
    let displayed = format_percent(original);
    ui.add(
        egui::DragValue::new(value)
            .range(0.0..=max)
            .clamp_existing_to_range(false)
            .speed(0.005)
            .custom_formatter(|value, _| format_percent(value))
            .custom_parser(move |input| {
                // Focusing and dismissing a rounded display is not a parameter edit.
                if input.trim() == displayed { Some(original) } else { parse_percent(input) }
            })
            .update_while_editing(false),
    )
}

fn pan_control(ui: &mut egui::Ui, value: &mut f32) -> egui::Response {
    let original = f64::from(*value);
    let displayed = format_pan(original);
    ui.add(
        egui::DragValue::new(value)
            .range(-1.0..=1.0)
            .clamp_existing_to_range(false)
            .speed(0.01)
            .custom_formatter(|value, _| format_pan(value))
            .custom_parser(move |input| {
                if input.trim() == displayed { Some(original) } else { parse_pan(input) }
            })
            .update_while_editing(false),
    )
}

pub fn draw(ui: &mut egui::Ui, mix: &mut LaneMix, patches: &[LanePatch; NUM_LANES]) {
    egui::CollapsingHeader::new("Lane Mixer").default_open(true).show(ui, |ui| {
        egui::Grid::new("lane_mixer").striped(true).show(ui, |ui| {
            for label in ["Lane", "Level", "Pan", "Delay", "BEND"] {
                ui.strong(label);
            }
            ui.end_row();

            for (lane, (patch, channel)) in patches.iter().zip(&mut mix.channels).enumerate() {
                let channel = &mut channel.0;
                ui.monospace(format!("L{} {}", lane + 1, patch.machine.short_name()));
                percent_control(ui, &mut channel.level, 1.25)
                    .on_hover_text("Lane level · 100% is unity gain. Enter a percentage, or append x for an exact raw gain (e.g. 0.82462x).");
                pan_control(ui, &mut channel.pan)
                    .on_hover_text("Pan position · L / C / R. Enter L 25%, R 25%, or C. Signed percentages also work; append x for the exact −1 to +1 position.");
                percent_control(ui, &mut channel.delay_send, 1.0)
                    .on_hover_text("Delay send · percentage of the lane sent to the delay. Append x to enter the exact 0–1 value.");
                percent_control(ui, &mut channel.fx_send, 1.0)
                    .on_hover_text("BEND send · percentage of the lane sent to BEND. Append x to enter the exact 0–1 value.");
                ui.end_row();
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixer_text_accepts_units_direction_and_precise_raw_values() {
        assert_eq!(format_percent(0.824623), "82.5%");
        assert_eq!(format_pan(-0.6687), "L 66.9%");
        assert_eq!(format_pan(0.0), "C");
        assert_eq!(parse_percent(" 82.4623% "), Some(0.824623));
        assert_eq!(parse_percent("0.824623x"), Some(0.824623));
        assert_eq!(parse_pan("L 25%"), Some(-0.25));
        assert_eq!(parse_pan("25% R"), Some(0.25));
        assert_eq!(parse_pan("−25"), Some(-0.25));
        assert_eq!(parse_pan("−0.6687x"), Some(-0.6687));
        assert_eq!(parse_pan("center"), Some(0.0));
        assert_eq!(parse_pan("L -25"), None);
        for input in ["NaN", "inf", "NaN%", "infx", "1e999", "oops"] {
            assert_eq!(parse_percent(input), None, "{input}");
            assert_eq!(parse_pan(input), None, "{input}");
        }
    }

    #[test]
    fn drawing_and_dismissing_mixer_fields_preserves_exact_values() {
        for pan in [false, true] {
            let ctx = egui::Context::default();
            let mut value = if pan { -0.6687123_f32 } else { 0.82462347_f32 };
            let original = value.to_bits();
            let frame = |value: &mut f32, events| {
                let mut field = egui::Rect::NOTHING;
                let mut field_id = egui::Id::NULL;
                let mut defocus = egui::Rect::NOTHING;
                let _ = ctx.run(egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420.0, 200.0))),
                    events,
                    ..Default::default()
                }, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let response = if pan { pan_control(ui, value) } else { percent_control(ui, value, 1.25) };
                        field = response.rect;
                        field_id = response.id;
                        defocus = ui.button("Done").rect;
                    });
                });
                (field.center(), defocus.center(), field_id)
            };
            let click = |pos| vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE },
                egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE },
            ];
            let (field, _, field_id) = frame(&mut value, vec![]);
            frame(&mut value, click(field));
            let (_, done, _) = frame(&mut value, vec![]);
            assert!(ctx.memory(|memory| memory.has_focus(field_id)));
            frame(&mut value, click(done));
            frame(&mut value, vec![]);
            assert_eq!(value.to_bits(), original);

            // Entering a new percentage is still an edit, and preserves finer
            // precision than the compact resting display shows.
            let (field, _, _) = frame(&mut value, vec![]);
            frame(&mut value, click(field));
            frame(&mut value, vec![egui::Event::Text(if pan { "L 37.125%" } else { "37.125%" }.into())]);
            frame(&mut value, vec![egui::Event::Key {
                key: egui::Key::Enter, physical_key: None,
                pressed: true, repeat: false, modifiers: egui::Modifiers::NONE,
            }]);
            frame(&mut value, vec![]);
            assert_eq!(value, if pan { -0.37125_f32 } else { 0.37125_f32 });
        }

        let ctx = egui::Context::default();
        let mut mix = LaneMix::default();
        let before = mix;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| draw(ui, &mut mix, &leviathan_dsp::default_lane_patches()));
        });
        assert_eq!(mix, before);
    }
}
