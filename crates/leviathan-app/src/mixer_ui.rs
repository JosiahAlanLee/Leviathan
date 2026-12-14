use eframe::egui;
use leviathan_core::{modulation::ModulationShape, NUM_LANES};
use leviathan_dsp::lane_dynamics::LaneDynamics;
use leviathan_dsp::lane_fx::{InsertKind, LaneInsert};
use leviathan_dsp::{LanePatch, LaneSweep, DEFAULT_LANE_CHANNELS};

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

pub(crate) fn draw_dynamics(ui: &mut egui::Ui, lane: usize, settings: &mut LaneDynamics) {
    let high_pass = &mut settings.high_pass;
    ui.checkbox(&mut high_pass.enabled, "High-pass");
    ui.add_enabled_ui(high_pass.enabled, |ui| {
        ui.add(
            egui::DragValue::new(&mut high_pass.frequency_hz)
                .range(10.0..=22_000.0)
                .suffix(" Hz"),
        );
        ui.horizontal(|ui| {
            ui.selectable_value(&mut high_pass.slope_db_per_octave, 12, "12 dB/oct");
            ui.selectable_value(&mut high_pass.slope_db_per_octave, 24, "24 dB/oct");
        });
    });

    ui.separator();
    let compressor = &mut settings.compressor;
    ui.checkbox(&mut compressor.enabled, "Compressor");
    ui.add_enabled_ui(compressor.enabled, |ui| {
        let lane_label = |index| format!("Lane {}", index + 1);
        let detector_label = settings.sidechain_from_lane
            .map_or_else(|| "Self".to_owned(), |source| lane_label(usize::from(source)));
        egui::ComboBox::from_id_salt("detector")
            .selected_text(detector_label)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut settings.sidechain_from_lane, None, "Self");
                for source in 0..NUM_LANES {
                    if source != lane {
                        ui.selectable_value(&mut settings.sidechain_from_lane, Some(source as u8), lane_label(source));
                    }
                }
            });
        for (label, value, range, unit) in [
            ("Threshold", &mut compressor.threshold_dbfs, -60.0..=0.0, " dBFS"),
            ("Ratio", &mut compressor.ratio, 1.0..=20.0, ":1"),
            ("Knee", &mut compressor.knee_db, 0.0..=24.0, " dB"),
            ("Attack", &mut compressor.attack_ms, 0.1..=300.0, " ms"),
            ("Release", &mut compressor.release_ms, 5.0..=2_000.0, " ms"),
            ("Makeup", &mut compressor.makeup_db, -24.0..=24.0, " dB"),
            ("Detector HPF", &mut compressor.sidechain_hpf_hz, 0.0..=500.0, " Hz"),
        ] {
            ui.horizontal(|ui| {
                ui.label(label);
                ui.add(egui::DragValue::new(value).range(range).speed(0.1).suffix(unit));
            });
        }
        ui.horizontal(|ui| {
            ui.label("Mix");
            percent_control(ui, &mut compressor.mix, 1.0);
        });
    });

    ui.separator();
    let width = &mut settings.width;
    ui.checkbox(&mut width.enabled, "Stereo width");
    ui.add_enabled_ui(width.enabled, |ui| {
        ui.add(egui::DragValue::new(&mut width.width_pct).range(0.0..=200.0).suffix("%"));
        ui.checkbox(&mut width.bass_mono, "Mono bass");
        ui.add_enabled(
            width.bass_mono,
            egui::DragValue::new(&mut width.crossover_hz).range(20.0..=500.0).suffix(" Hz"),
        );
    });
}

pub fn draw(
    ui: &mut egui::Ui, mix: &mut LaneMix, patches: &[LanePatch; NUM_LANES],
    meters: &[Option<leviathan_dsp::audio_analysis::ProbeReading>; NUM_LANES],
    drive: &mut [leviathan_dsp::drive::Params; NUM_LANES],
) {
    crate::audio_widgets::section_card(ui, "Lane Mixer", crate::ui_style::ACCENT_CYAN, |ui| {
        let avail = ui.available_width();
        let gap = 4.0_f32;
        let strip_w = ((avail - gap * (NUM_LANES as f32 - 1.0) - 2.0) / NUM_LANES as f32).clamp(60.0, 84.0);
        egui::ScrollArea::horizontal()
            .id_salt("lane_mixer_strips")
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    let mut mix_action = None;
                    for (lane, (patch, channel)) in patches.iter().zip(&mut mix.channels).enumerate() {
                        let accent = crate::ui_style::lane_color(lane);
                        let channel = &mut channel.0;
                        let bit = 1 << lane;
                        let muted = mix.mute_mask & bit != 0;
                        let soloed = mix.solo_mask & bit != 0;
                        egui::Frame::NONE
                            .fill(crate::ui_style::BG_CHASSIS)
                            .stroke(egui::Stroke::new(1.0_f32, crate::ui_style::BORDER_SUBTLE))
                            .corner_radius(egui::CornerRadius::same(3))
                            .inner_margin(egui::Margin::symmetric(4, 5))
                            .show(ui, |ui| {
                                ui.set_width((strip_w - 10.0).max(52.0));
                                ui.vertical_centered(|ui| {
                                    ui.spacing_mut().item_spacing.y = 4.0;
                                    let (bar, _) = ui.allocate_exact_size(
                                        egui::vec2(ui.available_width(), 2.5),
                                        egui::Sense::hover(),
                                    );
                                    ui.painter().rect_filled(
                                        bar,
                                        1.0,
                                        if muted { crate::ui_style::TEXT_DIM } else { accent },
                                    );
                                    ui.label(
                                        egui::RichText::new(format!("L{} {}", lane + 1, patch.machine.short_name()))
                                            .monospace()
                                            .size(11.0)
                                            .strong()
                                            .color(if muted { crate::ui_style::TEXT_DIM } else { crate::ui_style::TEXT_PRIMARY }),
                                    );
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 4.0;
                                        if crate::audio_widgets::pad_toggle(
                                            ui,
                                            "M",
                                            muted,
                                            crate::ui_style::ACCENT_AMBER_BG,
                                            crate::ui_style::ACCENT_AMBER,
                                        )
                                        .on_hover_text(format!("Mute lane (Alt+{})", lane + 1))
                                        .clicked()
                                        {
                                            mix_action = Some(crate::lane_mix::LaneMixAction::Mute(lane));
                                        }
                                        if crate::audio_widgets::pad_toggle(
                                            ui,
                                            "S",
                                            soloed,
                                            crate::ui_style::ACCENT_EMERALD_BG,
                                            crate::ui_style::ACCENT_EMERALD,
                                        )
                                        .on_hover_text(format!("Solo lane (Alt+Shift+{})", lane + 1))
                                        .clicked()
                                        {
                                            mix_action = Some(crate::lane_mix::LaneMixAction::Solo(lane));
                                        }
                                    });
                                    crate::probe_ui::meter(ui, meters[lane].as_ref(), false);
                                    ui.push_id(("lane_drive", lane), |ui| {
                                        ui.menu_button("Drive", |ui| crate::drive_ui::draw(ui, &mut drive[lane]));
                                    });
                                    ui.push_id(("lane_dynamics", lane), |ui| {
                                        ui.menu_button("Dynamics", |ui| {
                                            draw_dynamics(ui, lane, &mut mix.lane_dynamics[lane].0);
                                        });
                                    });
                                    // Pan bar + exact DragValue
                                    crate::audio_widgets::bipolar_pan_bar(
                                        ui,
                                        &mut channel.pan,
                                        accent,
                                        ui.available_width(),
                                    )
                                    .on_hover_text("Drag to pan · double-click to center");
                                    pan_control(ui, &mut channel.pan)
                                        .on_hover_text("Pan position · L / C / R. Enter L 25%, R 25%, or C. Signed percentages also work; append x for the exact −1 to +1 position.");

                                    // Vertical level fader + exact DragValue
                                    crate::audio_widgets::vertical_fader(
                                        ui,
                                        &mut channel.level,
                                        0.0,
                                        1.25,
                                        Some(1.0),
                                        accent,
                                        egui::vec2(28.0, 96.0),
                                    )
                                    .on_hover_text("Drag vertically for lane level (Shift for fine) · tick = 100% unity");
                                    percent_control(ui, &mut channel.level, 1.25)
                                        .on_hover_text("Lane level · 100% is unity gain. Enter a percentage, or append x for an exact raw gain (e.g. 0.82462x).");

                                    // Sends (DLY / BND)
                                    ui.add_space(2.0);
                                    ui.label(egui::RichText::new("DLY").small().color(crate::ui_style::TEXT_MUTED));
                                    percent_control(ui, &mut channel.delay_send, 1.0)
                                        .on_hover_text("Delay send · percentage of the lane sent to the delay. Append x to enter the exact 0–1 value.");
                                    ui.label(egui::RichText::new("BND").small().color(crate::ui_style::TEXT_MUTED));
                                    percent_control(ui, &mut channel.fx_send, 1.0)
                                        .on_hover_text("BEND send · percentage of the lane sent to BEND. Append x to enter the exact 0–1 value.");
                                    if ui.small_button("Reset")
                                        .on_hover_text("Reset channel level, pan, and sends")
                                        .clicked()
                                    {
                                        *channel = DEFAULT_LANE_CHANNELS[lane];
                                    }
                                });
                            });
                    }
                    if let Some(act) = mix_action {
                        mix.apply(act);
                    }
                });
            });
    });
}

pub fn draw_lane_sweep(ui: &mut egui::Ui, lane: usize, sweep: &mut Option<LaneSweep>) -> bool {
    let before = *sweep;
    ui.collapsing(format!("Lane {} sweep", lane + 1), |ui| {
        let mut enabled = sweep.is_some();
        if ui.checkbox(&mut enabled, "Enable sweep").changed() {
            *sweep = enabled.then(|| LaneSweep { cutoff_hz: Some([3200.0, 420.0]), ..Default::default() });
        }
        let Some(sweep) = sweep.as_mut() else { return; };
        ui.horizontal_wrapped(|ui| {
            ui.add(egui::DragValue::new(&mut sweep.bars).range(1.0 / 16.0..=32.0)
                .speed(0.025).max_decimals(4).suffix(" bars"));
            egui::ComboBox::from_id_salt("sweep_period").selected_text("Period presets").show_ui(ui, |ui| {
                for (label, bars) in [
                    ("¼ bar", 0.25), ("½ bar", 0.5), ("¾ bar", 0.75), ("1 bar", 1.0),
                    ("Dotted quarter", 0.375), ("Dotted bar", 1.5),
                    ("Quarter triplet", 1.0 / 6.0), ("Half triplet", 1.0 / 3.0), ("Whole triplet", 2.0 / 3.0),
                ] {
                    ui.selectable_value(&mut sweep.bars, bars, label);
                }
            });
            egui::ComboBox::from_id_salt("sweep_shape").selected_text(sweep.shape.label()).show_ui(ui, |ui| {
                for shape in ModulationShape::ALL {
                    ui.selectable_value(&mut sweep.shape, shape, shape.label());
                }
            });
            ui.add(egui::DragValue::new(&mut sweep.phase).range(-1.0..=1.0)
                .speed(0.01).prefix("Phase ").suffix(" turns"));
        });
        for (label, range, seed, endpoints) in [
            ("Cutoff (Hz)", 20.0..=20_000.0, [3200.0, 420.0], &mut sweep.cutoff_hz),
            ("Level (×)", 0.0..=2.0, [1.0, 0.5], &mut sweep.level),
        ] {
            ui.horizontal(|ui| {
                let mut enabled = endpoints.is_some();
                if ui.checkbox(&mut enabled, label).changed() {
                    *endpoints = enabled.then_some(seed);
                }
                if let Some([start, end]) = endpoints {
                    ui.add(egui::DragValue::new(start).range(range.clone()).prefix("Start "));
                    ui.add(egui::DragValue::new(end).range(range).prefix("End "));
                }
            });
        }
    });
    *sweep != before
}

pub fn draw_lane_insert(ui: &mut egui::Ui, lane: usize, insert: &mut LaneInsert) -> bool {
    let previous = *insert;
    ui.horizontal_wrapped(|ui| {
        ui.label(egui::RichText::new("Stereo insert").small().color(crate::ui_style::TEXT_MUTED))
            .on_hover_text("Independent left/right processing. Mix 0% preserves dry audio. Processes the final lane source, including modular returns, before the fader and sends.");
        egui::ComboBox::from_id_salt(("lane_fx_insert", lane))
            .width(76.0)
            .selected_text(insert.kind.label())
            .show_ui(ui, |ui| {
                for kind in InsertKind::ALL {
                    ui.selectable_value(&mut insert.kind, kind, kind.label());
                }
            });
        if insert.kind != InsertKind::Off {
            ui.label(egui::RichText::new("Mix").small().color(crate::ui_style::TEXT_MUTED));
            percent_control(ui, &mut insert.mix, 1.0);
            ui.label(egui::RichText::new("Rate").small().color(crate::ui_style::TEXT_MUTED));
            percent_control(ui, &mut insert.rate, 1.0);
            if insert.kind != InsertKind::RingMod {
                ui.label(egui::RichText::new("Depth").small().color(crate::ui_style::TEXT_MUTED));
                percent_control(ui, &mut insert.depth, 1.0);
            }
            if insert.kind == InsertKind::Phaser {
                ui.label(egui::RichText::new("Tone").small().color(crate::ui_style::TEXT_MUTED));
                percent_control(ui, &mut insert.tone, 1.0);
            }
        }
    });
    *insert = insert.sanitized();
    *insert != previous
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
        let before = mix.clone();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| draw(ui, &mut mix, &leviathan_dsp::default_lane_patches(), &[None; NUM_LANES], &mut Default::default()));
        });
        assert_eq!(mix, before);
    }
}
