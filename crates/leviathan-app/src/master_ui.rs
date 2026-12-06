use eframe::egui;
use leviathan_dsp::{BenderParams, DelayMode, MasterPeaks, BENDER_MAX_SHIFT_HZ};

const LEVEL_FLOOR: f32 = 0.001;
const CLIP_HOLD_SECONDS: f64 = 1.0;

pub fn draw_delay_mode(ui: &mut egui::Ui, mode: &mut DelayMode) -> bool {
    let before = *mode;
    let label = match mode {
        DelayMode::Slapback => "Slapback",
        DelayMode::LongPingPong => "Long Ping-Pong",
    };
    egui::ComboBox::from_label("Delay mode")
        .selected_text(label)
        .show_ui(ui, |ui| {
            ui.selectable_value(mode, DelayMode::Slapback, "Slapback");
            ui.selectable_value(mode, DelayMode::LongPingPong, "Long Ping-Pong")
                .on_hover_text("Fixed 125 / 166.7 ms taps through 96 kHz");
        })
        .response
        .on_hover_text("Switching modes clears the delay tail.");
    *mode != before
}

pub fn draw_bender(ui: &mut egui::Ui, params: &mut BenderParams) -> bool {
    let before = *params;
    crate::audio_widgets::section_card(ui, "BEND", crate::ui_style::ACCENT_AMBER, |ui| {
        ui.columns(3, |cols| {
            let mut shift_hz = params.shift_hz();
            let shift_txt = format!("{shift_hz:+.0} Hz");
            if crate::audio_widgets::rotary_knob(
                &mut cols[0],
                "SHIFT",
                &mut shift_hz,
                -BENDER_MAX_SHIFT_HZ,
                BENDER_MAX_SHIFT_HZ,
                0.0,
                crate::ui_style::ACCENT_AMBER,
                &shift_txt,
            )
            .on_hover_text("Drag vertically to shift frequency (Shift = fine, double-click = 0 Hz)")
            .changed()
            {
                params.shift_norm = 0.5 * (shift_hz.round() / BENDER_MAX_SHIFT_HZ + 1.0);
            }

            let fb_txt = format!("{:.0}%", params.feedback * 100.0);
            crate::audio_widgets::rotary_knob(
                &mut cols[1],
                "FDBK",
                &mut params.feedback,
                0.0,
                1.0,
                0.32,
                crate::ui_style::ACCENT_AMBER,
                &fb_txt,
            )
            .on_hover_text("Feedback amount (drag vertically, double-click = default)");

            let dec_txt = format!("{:.0}%", params.decay * 100.0);
            crate::audio_widgets::rotary_knob(
                &mut cols[2],
                "DECAY",
                &mut params.decay,
                0.0,
                1.0,
                0.40,
                crate::ui_style::ACCENT_AMBER,
                &dec_txt,
            )
            .on_hover_text("Tank decay (drag vertically, double-click = default)");
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if crate::audio_widgets::accent_button(
                ui,
                "FREEZE",
                params.freeze,
                crate::ui_style::ACCENT_CYAN_DIM,
                crate::ui_style::ACCENT_CYAN,
                crate::ui_style::ACCENT_CYAN,
            )
            .on_hover_text("Hold the current tail, or capture the start of the next send if the tank is empty.")
            .clicked()
            {
                params.freeze = !params.freeze;
            }
        });
    });
    *params != before
}

#[derive(Default)]
pub struct MasterMeters {
    levels: [f32; 2],
    clip_until: [f64; 2],
    last_update: f64,
}

impl MasterMeters {
    pub fn update(&mut self, peaks: MasterPeaks, now: f64) {
        let decay = (-7.0 * (now - self.last_update).max(0.0) as f32).exp();
        self.last_update = now;
        for channel in 0..2 {
            let level = (self.levels[channel] * decay).max(peaks.output[channel]);
            self.levels[channel] = if level >= LEVEL_FLOOR { level } else { 0.0 };
            if peaks.clipped[channel] {
                self.clip_until[channel] = now + CLIP_HOLD_SECONDS;
            }
        }
    }

    pub fn is_active(&self, now: f64) -> bool {
        self.levels.iter().any(|&level| level > 0.0) || self.clip_until.iter().any(|&end| end > now)
    }

    pub fn draw(&self, ui: &mut egui::Ui, now: f64) {
        let clipping = [self.clip_until[0] > now, self.clip_until[1] > now];
        crate::audio_widgets::stereo_peak_meter(ui, self.levels, clipping, LEVEL_FLOOR);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_peaks_across_packets_and_holds_clip_after_levels_decay() {
        let mut peaks = MasterPeaks {
            output: [0.98, 0.23],
            clipped: [true, false],
        };
        peaks.merge(MasterPeaks {
            output: [0.02, 0.6],
            clipped: [false, false],
        });
        let mut meters = MasterMeters::default();
        meters.update(peaks, 5.0);
        assert_eq!(meters.levels, [0.98, 0.6]);
        assert_eq!(meters.clip_until, [6.0, 0.0]);

        meters.update(MasterPeaks::default(), 5.5);
        assert!(meters.levels[0] < 0.1 && meters.is_active(5.5));
        meters.update(MasterPeaks::default(), 7.0);
        assert!(!meters.is_active(7.0));
    }
}

pub fn draw_echo(
    ui: &mut egui::Ui,
    params: &mut leviathan_dsp::echo::Params,
    timing: leviathan_dsp::echo::Timing,
    bpm: f64,
) -> bool {
    use leviathan_dsp::{echo, esp};
    let before = *params;
    crate::audio_widgets::section_card(ui, "Echo & ESP", crate::ui_style::ACCENT_CYAN, |ui| {
        ui.label(
            egui::RichText::new("Send → Echo → Space → Return")
                .small()
                .color(crate::ui_style::TEXT_MUTED),
        );
        ui.add_space(2.0);
        ui.columns(3, |cols| {
            let em = format!("{:.0}%", params.echo_mix * 100.0);
            crate::audio_widgets::rotary_knob(
                &mut cols[0],
                "ECHO",
                &mut params.echo_mix,
                0.0,
                1.0,
                0.0,
                crate::ui_style::ACCENT_CYAN,
                &em,
            )
            .on_hover_text("Echo wet mix");

            let sm = format!("{:.0}%", params.space_mix * 100.0);
            crate::audio_widgets::rotary_knob(
                &mut cols[1],
                "SPACE",
                &mut params.space_mix,
                0.0,
                1.0,
                1.0,
                crate::ui_style::ACCENT_CYAN,
                &sm,
            )
            .on_hover_text("Space / reverb mix");

            let fb = format!("{:.0}%", params.feedback * 100.0);
            crate::audio_widgets::rotary_knob(
                &mut cols[2],
                "FDBK",
                &mut params.feedback,
                0.0,
                1.10,
                0.38,
                crate::ui_style::ACCENT_AMBER,
                &fb,
            )
            .on_hover_text("Echo feedback (above 100% self-oscillates)");
        });
        ui.add(egui::Slider::new(&mut params.space_level, 0.0..=4.0).text("Space level").suffix("×"));
        ui.add_space(2.0);
        ui.columns(3, |cols| {
            let tn = format!("{:.0}%", params.tone * 100.0);
            crate::audio_widgets::rotary_knob(
                &mut cols[0],
                "TONE",
                &mut params.tone,
                0.0,
                1.0,
                0.50,
                crate::ui_style::ACCENT_CYAN,
                &tn,
            )
            .on_hover_text("Echo tone filter");

            let sp = format!("{:.0}%", params.spread * 100.0);
            crate::audio_widgets::rotary_knob(
                &mut cols[1],
                "SPREAD",
                &mut params.spread,
                0.0,
                1.0,
                0.0,
                crate::ui_style::ACCENT_CYAN,
                &sp,
            )
            .on_hover_text("Stereo spread");

            let sh = format!("{:+.0} Hz", params.shift_hz);
            crate::audio_widgets::rotary_knob(
                &mut cols[2],
                "SHIFT",
                &mut params.shift_hz,
                -200.0,
                200.0,
                0.0,
                crate::ui_style::ACCENT_AMBER,
                &sh,
            )
            .on_hover_text("Echo frequency shift (-200..+200 Hz)");
        });
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut params.sync, echo::Sync::Free, "Free");
            ui.selectable_value(&mut params.sync, echo::Sync::Transport, "Transport");
            ui.selectable_value(&mut params.sync, echo::Sync::ByteBus, "ByteBus");
        });
        let (target, effective, waiting) = if timing.effective_seconds > 0.0 && *params == before {
            (timing.target_seconds, timing.effective_seconds, timing.awaiting_clock)
        } else {
            let (n, d) = echo::RATIOS[usize::from(params.ratio)];
            let target = if params.sync == echo::Sync::Transport {
                f32::from(n) / f32::from(d) * 60.0 / bpm as f32
            } else {
                params.free_seconds()
            };
            (target, target.min(params.max_seconds(48_000.0)), params.sync == echo::Sync::ByteBus)
        };
        let timing_str = if effective + 0.000001 < target {
            format!("{:.1} ms · capped from {:.1} ms", effective * 1000.0, target * 1000.0)
        } else if waiting {
            format!("{:.1} ms · waiting for two edges", effective * 1000.0)
        } else {
            format!("{:.1} ms", effective * 1000.0)
        };
        ui.horizontal_wrapped(|ui| {
            if params.sync == echo::Sync::Free {
                let w = (ui.available_width() - 78.0).clamp(60.0, 120.0);
                crate::audio_widgets::filled_param_bar(
                    ui,
                    &mut params.time,
                    0.0,
                    1.0,
                    crate::ui_style::ACCENT_CYAN,
                    w,
                )
                .on_hover_text("Free echo delay time");
            } else {
                let label = |ratio: (u8, u8)| {
                    if ratio.1 == 1 { format!("{}×", ratio.0) } else { format!("{}/{}×", ratio.0, ratio.1) }
                };
                egui::ComboBox::from_id_salt("echo_ratio")
                    .selected_text(label(echo::RATIOS[usize::from(params.ratio)]))
                    .show_ui(ui, |ui| {
                        for (i, ratio) in echo::RATIOS.into_iter().enumerate() {
                            ui.selectable_value(&mut params.ratio, i as u8, label(ratio));
                        }
                    });
            }
            ui.label(
                egui::RichText::new(timing_str)
                    .monospace()
                    .color(crate::ui_style::ACCENT_CYAN),
            );
        });
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut params.shift_in_loop, true, "LOOP").on_hover_text("Shift accumulates on each repeat");
            ui.selectable_value(&mut params.shift_in_loop, false, "POST").on_hover_text("Shift each outgoing echo once");
            egui::ComboBox::from_id_salt("esp_rate")
                .selected_text(esp_label(params.esp))
                .show_ui(ui, |ui| {
                    for mode in esp::Mode::ALL {
                        ui.selectable_value(&mut params.esp, mode, esp_label(mode));
                    }
                });
        });
        ui.add_enabled_ui(params.esp != esp::Mode::Off, |ui| {
            ui.checkbox(&mut params.limit_64k, "64K echo memory limit");
        });
    });
    *params != before
}

fn esp_label(mode: leviathan_dsp::esp::Mode) -> String {
    mode.rate().map_or_else(|| "ESP Off".into(), |rate| format!("ESP {:.1} kHz", rate / 1000.0))
}
