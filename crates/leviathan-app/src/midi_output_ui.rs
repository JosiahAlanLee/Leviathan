//! Session-only MIDI output controls. Device work belongs to the output worker;
//! this UI only submits requests and reads its nonblocking status snapshot.

use std::time::{Duration, Instant};

use eframe::egui;
use leviathan_core::NUM_LANES;

use crate::midi_output::{Config, Controller, Producer, Status};
use crate::ui_style;

pub struct MidiOutputControls {
    controller: Controller,
    config: Config,
    status: Status,
    pending_port: Option<Option<String>>,
    poll_until: Option<Instant>,
    notice: Option<String>,
}

impl MidiOutputControls {
    pub fn new() -> (Self, Producer) {
        let (mut controller, producer) = Controller::new();
        let status = controller.status();
        (
            Self {
                controller,
                config: Config { clock: false, channels: [None; NUM_LANES], offset_ms: 0 },
                status,
                pending_port: None,
                poll_until: None,
                notice: None,
            },
            producer,
        )
    }

    pub(crate) fn monitor_status(&self) -> &Status { &self.status }

    fn refresh_status(&mut self) {
        self.status = self.controller.status();
        if !self.status.busy && self.pending_port.as_ref().is_some_and(|requested| {
            *requested == self.status.connected || self.status.error.is_some()
        }) {
            self.pending_port = None;
        }
    }

    fn watch_request(&mut self) {
        self.poll_until = Some(Instant::now() + Duration::from_secs(3));
    }

    /// Called every app frame, even when the MIDI menu is closed.
    pub fn poll(&mut self, ctx: &egui::Context, audio_ready: bool, follow_clock: bool) {
        self.refresh_status();
        if self.status.armed && (!audio_ready || (self.config.clock && follow_clock)) {
            self.disarm();
            self.notice = Some(if !audio_ready {
                "MIDI output disabled because audio is unavailable."
            } else {
                "MIDI output disabled because Follow MIDI clock is on."
            }.into());
        }
        if self.status.connected.is_some() || self.status.armed || self.status.busy || self.pending_port.is_some()
            || self.poll_until.is_some_and(|until| Instant::now() < until)
        {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    pub fn disarm(&mut self) {
        self.controller.disarm();
        self.refresh_status();
        self.watch_request();
    }

    fn panic(&mut self) {
        self.controller.panic();
        self.refresh_status();
        self.watch_request();
        self.notice = Some("Panic requested; MIDI output is disabled.".into());
    }

    pub fn shutdown(&mut self) {
        self.controller.shutdown();
    }

    fn arm_problem(&self, audio_ready: bool, playing: bool, follow_clock: bool, transport_settled: bool) -> Option<&'static str> {
        if !audio_ready {
            Some("Start audio before enabling MIDI output.")
        } else if playing {
            Some("Pause playback before enabling MIDI output.")
        } else if !transport_settled {
            Some("Wait for audio to apply the transport change.")
        } else if self.status.busy || self.pending_port.is_some() {
            Some("Wait for the MIDI device action to finish.")
        } else if self.status.connected.is_none() {
            Some("Choose an output device first.")
        } else if self.config.clock && follow_clock {
            Some("Turn off Follow MIDI clock to send clock and transport.")
        } else if !self.config.clock && self.config.channels.iter().all(Option::is_none) {
            Some("Select clock and transport or a lane channel.")
        } else {
            None
        }
    }

    fn try_arm(&mut self, audio_ready: bool, playing: bool, follow_clock: bool, transport_settled: bool) {
        if let Some(problem) = self.arm_problem(audio_ready, playing, follow_clock, transport_settled) {
            self.notice = Some(problem.into());
            return;
        }
        match self.controller.arm(self.config) {
            Ok(()) => self.notice = None,
            Err(error) => self.notice = Some(error),
        }
        self.refresh_status();
        self.watch_request();
    }

    fn device_label(&self) -> String {
        let selected = self.pending_port.as_ref().unwrap_or(&self.status.connected);
        selected.as_ref().map_or_else(|| "Off".into(), |id| {
            self.status.ports.iter().find(|port| port.id == *id)
                .map_or_else(|| id.clone(), |port| port.name.clone())
        })
    }

    pub fn draw_indicator(&mut self, ui: &mut egui::Ui) {
        let (label, color) = if self.status.busy {
            ("MIDI OUT · busy", ui_style::ACCENT_AMBER)
        } else if self.status.fault.is_some() || self.status.error.is_some() {
            ("MIDI OUT · error", ui_style::ACCENT_RED)
        } else if self.status.armed {
            ("MIDI OUT · armed", ui_style::ACCENT_EMERALD)
        } else {
            ("MIDI OUT · off", ui_style::TEXT_MUTED)
        };
        ui.label(egui::RichText::new(label).color(color))
            .on_hover_text(format!("Output: {}. Configure in the MIDI menu.", self.device_label()));
        if self.status.armed && ui.button("Panic").on_hover_text("Release MIDI notes and disable output").clicked() {
            self.panic();
        }
    }

    pub(crate) fn led_candidates(&self) -> impl Iterator<Item = &crate::midi_output::Port> {
        self.status.ports.iter().filter(|port| {
            !self.status.busy && self.pending_port.is_none()
                && self.status.connected.as_ref() != Some(&port.id)
        })
    }

    pub fn draw(&mut self, ui: &mut egui::Ui, audio_ready: bool, playing: bool, follow_clock: bool, transport_settled: bool, led_port: Option<&str>) {
        self.poll(ui.ctx(), audio_ready, follow_clock);
        ui.strong("Output");
        ui.horizontal(|ui| {
            let previous = self.pending_port.as_ref().unwrap_or(&self.status.connected).clone();
            let mut selected = previous.clone();
            ui.add_enabled_ui(!self.status.busy, |ui| {
                egui::ComboBox::from_id_salt("midi_output_device")
                    .selected_text(self.device_label())
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut selected, None, "Off");
                        for port in &self.status.ports {
                            ui.add_enabled_ui(led_port != Some(port.id.as_str()), |ui| {
                                ui.selectable_value(&mut selected, Some(port.id.clone()), &port.name);
                            });
                        }
                    });
            });
            if selected != previous {
                self.disarm();
                match &selected {
                    Some(id) => self.controller.connect(id.clone()),
                    None => self.controller.disconnect(),
                }
                self.pending_port = Some(selected);
                self.notice = None;
                self.watch_request();
                self.refresh_status();
            }
            if ui.add_enabled(!self.status.armed && !self.status.busy, egui::Button::new("Refresh outputs"))
                .on_disabled_hover_text("Disable output before refreshing devices.").clicked()
            {
                self.controller.refresh();
                self.watch_request();
                self.refresh_status();
            }
        });
        if self.status.busy {
            let label = match &self.pending_port {
                Some(Some(_)) => "Connecting output…",
                Some(None) => "Disconnecting output…",
                None => "Refreshing outputs…",
            };
            ui.label(label);
        }

        let previous = self.config;
        ui.checkbox(&mut self.config.clock, "Clock + transport")
            .on_hover_text("Send MIDI clock, Start, Continue and Stop. Follow MIDI clock must be off.");
        egui::Grid::new("midi_output_lanes").num_columns(2).show(ui, |ui| {
            for (lane, channel) in self.config.channels.iter_mut().enumerate() {
                ui.label(format!("Lane {} notes", lane + 1));
                egui::ComboBox::from_id_salt(("midi_output_channel", lane))
                    .selected_text(channel.map_or_else(|| "Off".into(), |value| format!("Channel {}", value + 1)))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(channel, None, "Off");
                        for value in 0..16 {
                            ui.selectable_value(channel, Some(value), format!("Channel {}", value + 1));
                        }
                    });
                ui.end_row();
            }
        });
        ui.horizontal(|ui| {
            ui.label("Timing offset");
            ui.add(egui::DragValue::new(&mut self.config.offset_ms).range(-100..=100).suffix(" ms"))
                .on_hover_text("Negative sends earlier; positive sends later. Changing the offset disables output.");
        });
        if self.config != previous {
            self.disarm();
            self.notice = Some("Settings changed; enable MIDI output when ready.".into());
        }

        ui.horizontal(|ui| {
            let mut enabled = self.status.armed;
            let problem = self.arm_problem(audio_ready, playing, follow_clock, transport_settled);
            let response = ui.add_enabled(enabled || problem.is_none(), egui::Checkbox::new(&mut enabled, "Enable output"));
            if let Some(problem) = problem {
                response.clone().on_disabled_hover_text(problem);
            }
            if response.changed() {
                if enabled {
                    self.try_arm(audio_ready, playing, follow_clock, transport_settled);
                } else {
                    self.disarm();
                    self.notice = None;
                }
            }
            if ui.add_enabled(self.status.connected.is_some(), egui::Button::new("Panic"))
                .on_hover_text("Release MIDI notes and disable output").clicked()
            {
                self.panic();
            }
        });
        if !self.status.armed {
            if let Some(problem) = self.arm_problem(audio_ready, playing, follow_clock, transport_settled) {
                ui.label(egui::RichText::new(problem).color(ui_style::TEXT_MUTED));
            }
        }
        if let Some(error) = &self.status.error {
            ui.colored_label(ui_style::ACCENT_RED, error);
        }
        if let Some(fault) = &self.status.fault {
            ui.colored_label(ui_style::ACCENT_RED, fault.to_string());
        }
        if let Some(notice) = &self.notice {
            ui.label(notice);
        }
        if self.status.connected.is_some() {
            ui.label(format!("{} messages sent · {} late · max {:.1} ms",
                self.status.sent, self.status.late, self.status.max_lateness_us as f64 / 1_000.0));
        }
        ui.label(egui::RichText::new("Output settings last for this session. Opening a project disables output.")
            .small().color(ui_style::TEXT_MUTED));
    }

    #[cfg(test)]
    pub(crate) fn test_arm(&mut self, config: Config) {
        self.controller.test_connect();
        self.config = config;
        self.controller.arm(config).unwrap();
        self.refresh_status();
    }

    #[cfg(test)]
    pub(crate) fn test_armed(&mut self) -> bool {
        self.refresh_status();
        self.status.armed
    }

    #[cfg(test)]
    pub(crate) fn test_config(&self) -> Config { self.config }

    #[cfg(test)]
    pub(crate) fn test_try_arm(&mut self, transport_settled: bool) -> bool {
        self.try_arm(true, false, false, transport_settled);
        self.test_armed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draw_frame(
        ctx: &egui::Context,
        controls: &mut MidiOutputControls,
        events: Vec<egui::Event>,
        audio_ready: bool,
        playing: bool,
        follow_clock: bool,
    ) -> egui::FullOutput {
        ctx.run(egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 650.0))),
            events,
            ..Default::default()
        }, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                controls.draw(ui, audio_ready, playing, follow_clock, true, None);
            });
        })
    }

    fn click(ctx: &egui::Context, controls: &mut MidiOutputControls, label: &str) {
        let frame = draw_frame(ctx, controls, Vec::new(), true, false, false);
        let position = frame.shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == label => Some(text.visual_bounding_rect().center()),
            _ => None,
        }).unwrap_or_else(|| panic!("missing output control: {label}"));
        for pressed in [true, false] {
            draw_frame(ctx, controls, vec![
                egui::Event::PointerMoved(position),
                egui::Event::PointerButton {
                    pos: position,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ], true, false, false);
        }
    }

    #[test]
    fn midi_output_ui_only_arms_a_connected_paused_audio_session_with_a_route() {
        let (mut controls, _producer) = MidiOutputControls::new();
        assert!(!controls.test_armed());
        assert_eq!(controls.config, Config::default());
        controls.config.clock = true;
        controls.try_arm(true, false, false, true);
        assert!(!controls.test_armed(), "a disconnected device cannot arm");

        controls.controller.test_connect();
        controls.refresh_status();
        controls.status.busy = true;
        controls.try_arm(true, false, false, true);
        assert!(!controls.test_armed(), "a pending device action cannot arm");
        for (audio, playing, follow) in [(false, false, false), (true, true, false), (true, false, true)] {
            controls.try_arm(audio, playing, follow, true);
            assert!(!controls.test_armed(), "audio={audio}, playing={playing}, follow={follow}");
        }
        controls.try_arm(true, false, false, false);
        assert!(!controls.test_armed(), "a pending audio transport change cannot arm");
        controls.config.clock = false;
        controls.try_arm(true, false, false, true);
        assert!(!controls.test_armed(), "an empty route cannot arm");
        controls.config.channels[2] = Some(15);
        controls.try_arm(true, false, true, true);
        assert!(controls.test_armed(), "notes alone can coexist with an incoming clock");
    }

    #[test]
    fn midi_output_ui_config_edit_and_panic_require_explicit_rearming() {
        let ctx = egui::Context::default();
        let (mut controls, _producer) = MidiOutputControls::new();
        controls.controller.test_connect();
        controls.config.channels[0] = Some(0);
        click(&ctx, &mut controls, "Enable output");
        assert!(controls.test_armed());

        click(&ctx, &mut controls, "Clock + transport");
        assert!(controls.config.clock);
        assert!(!controls.test_armed(), "editing a live route disarms it");
        click(&ctx, &mut controls, "Enable output");
        assert!(controls.test_armed());
        click(&ctx, &mut controls, "Panic");
        assert!(!controls.test_armed());
        assert!(controls.config.clock);
        assert_eq!(controls.config.channels[0], Some(0), "panic keeps visible route choices");
    }

    #[test]
    fn midi_output_ui_closed_menu_still_disarms_clock_conflicts_and_missing_audio() {
        let ctx = egui::Context::default();
        let (mut controls, _producer) = MidiOutputControls::new();
        controls.test_arm(Config { clock: true, ..Default::default() });
        controls.poll(&ctx, true, true);
        assert!(!controls.test_armed());

        controls.test_arm(Config { channels: [Some(0), None, None, None, None, None, None, None], ..Default::default() });
        controls.poll(&ctx, false, false);
        assert!(!controls.test_armed());
    }
}
