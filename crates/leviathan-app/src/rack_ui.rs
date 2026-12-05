use eframe::egui;
use leviathan_core::rack_routing::{ByteLookup, LaneInput, RackRouting};
use leviathan_core::NUM_LANES;
use leviathan_dsp::CaptureTap;

use crate::capture::{Plan, Stage, Take, Timing, MAX_CAPTURE_BEATS};

pub struct RackPanel {
    source: CaptureTap,
    beats: u8,
    pub stage: Stage,
    pub beats_left: Option<f64>,
    pub timing: Option<Timing>,
    pub status: &'static str,
    pub routing_error: bool,
}

impl Default for RackPanel {
    fn default() -> Self {
        Self {
            source: CaptureTap::Lane(0),
            beats: 4,
            stage: Stage::Idle,
            beats_left: None,
            timing: None,
            status: "",
            routing_error: false,
        }
    }
}

pub enum CaptureAction {
    Arm(CaptureTap, u8),
    Cancel,
}

impl RackPanel {
    pub fn busy_text(&self, playing: bool) -> String {
        match (self.stage, self.beats_left, playing) {
            (Stage::Recording, Some(beats), _) => format!("Recording · {beats:.1} beats left"),
            (Stage::Recording, None, _) => "Recording".into(),
            (_, Some(beats), true) => format!("Armed · starts in {beats:.1} beats"),
            (_, None, true) => "Armed for next beat".into(),
            _ => "Armed · waiting for Play".into(),
        }
    }

    pub fn draw_capture(
        &mut self,
        ui: &mut egui::Ui,
        take: Option<&Take>,
        has_audio: bool,
        busy: bool,
        playing: bool,
        kit_slot: Option<usize>,
    ) -> Option<CaptureAction> {
        egui::CollapsingHeader::new("Capture sample")
            .default_open(true)
            .show(ui, |ui| {
                ui.add_enabled_ui(!busy, |ui| {
                    egui::ComboBox::from_label("Capture source")
                        .height(300.0)
                        .selected_text(tap_name(self.source))
                        .show_ui(ui, |ui| {
                            for lane in 0..NUM_LANES as u8 {
                                let tap = CaptureTap::Lane(lane);
                                ui.selectable_value(&mut self.source, tap, tap_name(tap));
                            }
                            ui.selectable_value(&mut self.source, CaptureTap::Bend, "BEND return");
                            ui.selectable_value(&mut self.source, CaptureTap::Master, "Master mix");
                            ui.selectable_value(&mut self.source, CaptureTap::PatchAux, "Modular aux");
                        });
                    match self.source {
                        CaptureTap::Master => { ui.small("Stereo master after effects and limiter; excludes monitor audition."); }
                        CaptureTap::PatchAux => { ui.small("Stereo modular aux at its current gain, before master effects and limiter. Audio above full scale clips in the recording."); }
                        _ => {}
                    }
                    ui.add(
                        egui::DragValue::new(&mut self.beats)
                            .range(1..=MAX_CAPTURE_BEATS)
                            .suffix(" beats"),
                    );
                });
                let plan = Plan::new(self.beats, self.timing);
                if let (Some(plan), Some(timing)) = (plan, self.timing) {
                    ui.small(format!(
                        "Requested {:.2} s · capacity {:.2} s (192,000 frames)",
                        plan.requested_seconds, plan.capacity_seconds,
                    ));
                    ui.small(format!("Audio timing · {} Hz · {:.2} BPM", timing.sample_rate, timing.bpm));
                    if !plan.fits {
                        ui.label("Reduce beats to fit the capture buffer.");
                    }
                } else {
                    ui.small("Waiting for valid audio sample rate and tempo.");
                }
                if let Some(slot) = kit_slot {
                    ui.small(format!("Target · OtisKit slot {} · mono (L + R) / 2", slot + 1));
                    ui.small("Replaces this slot only when you Keep capture after review.");
                } else {
                    ui.small("Target · Stereo take · left and right preserved");
                    ui.small("Replaces the previous take only when you Keep capture after review.");
                    if let Some(take) = take {
                        ui.label(format!(
                            "{:.2} s stereo · {} Hz",
                            take.frames.len() as f64 / f64::from(take.rate),
                            take.rate
                        ));
                    }
                }
                if busy {
                    ui.label(self.busy_text(playing));
                    if ui.button("Cancel capture").clicked() {
                        return Some(CaptureAction::Cancel);
                    }
                } else if ui
                    .add_enabled(has_audio && plan.is_some_and(|plan| plan.fits), egui::Button::new("Arm capture"))
                    .clicked()
                {
                    return Some(CaptureAction::Arm(self.source, self.beats));
                }
                if !self.status.is_empty() {
                    ui.label(self.status);
                }
                ui.small("If a tempo change makes the take too long, capture stops and keeps the previous target.");
                None
            })
            .body_returned
            .flatten()
    }
}

pub(crate) fn tap_name(tap: CaptureTap) -> String {
    match tap {
        CaptureTap::Lane(lane) => format!("Lane {}", lane + 1),
        CaptureTap::Bend => "BEND return".to_string(),
        CaptureTap::Master => "Master mix".to_string(),
        CaptureTap::PatchAux => "Modular aux".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(ctx: &egui::Context, panel: &mut RackPanel, slot: Option<usize>, events: Vec<egui::Event>)
        -> (egui::FullOutput, Option<CaptureAction>)
    {
        let mut action = None;
        let output = ctx.run(egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(700.0, 500.0))),
            events, ..Default::default()
        }, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                action = panel.draw_capture(ui, None, true, false, false, slot);
            });
        });
        (output, action)
    }

    #[test]
    fn arm_button_obeys_preflight_and_destination_labels_explain_conversion() {
        for (timing, beats, slot, allowed) in [
            (None, 4, None, false),
            (Timing::new(48_000, 120.0), 16, None, false),
            (Timing::new(96_000, 120.0), 4, Some(2), true),
        ] {
            let ctx = egui::Context::default();
            let mut panel = RackPanel { timing, beats, ..Default::default() };
            frame(&ctx, &mut panel, slot, Vec::new());
            let (output, _) = frame(&ctx, &mut panel, slot, Vec::new());
            let labels: Vec<_> = output.shapes.iter().filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text.galley.text()), _ => None,
            }).collect();
            assert!(labels.contains(&if slot.is_some() {
                "Target · OtisKit slot 3 · mono (L + R) / 2"
            } else { "Target · Stereo take · left and right preserved" }));
            if timing.is_none() {
                assert!(labels.contains(&"Waiting for valid audio sample rate and tempo."));
            } else {
                assert!(labels.iter().any(|label| label.starts_with("Requested ") && label.contains("capacity ")));
            }
            let position = output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == "Arm capture" =>
                    Some(text.visual_bounding_rect().center()), _ => None,
            }).expect("capture arm control");
            let pointer = |pressed| vec![egui::Event::PointerMoved(position), egui::Event::PointerButton {
                pos: position, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
            }];
            frame(&ctx, &mut panel, slot, pointer(true));
            let (_, action) = frame(&ctx, &mut panel, slot, pointer(false));
            assert_eq!(matches!(action, Some(CaptureAction::Arm(_, _))), allowed);
        }
    }
}

pub fn draw_routing(
    ui: &mut egui::Ui,
    routing: &mut RackRouting,
    lane: usize,
    allow_lane_source: bool,
    has_take: bool,
    live_word: Option<u8>,
    shader_uses_lookup: bool,
    routing_error: bool,
) {
    egui::CollapsingHeader::new("Sample and ByteBus routing").default_open(true).show(ui, |ui| {
        let input = &mut routing.inputs[lane];
        egui::ComboBox::new(("routing-input", lane), format!("Lane {} input", lane + 1))
            .selected_text(match *input {
                LaneInput::Instrument => "Instrument".to_string(),
                LaneInput::Capture => "Capture sample".to_string(),
                LaneInput::Lane(source) => format!("Lane {} into VAST", source + 1),
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(input, LaneInput::Instrument, "Instrument");
                ui.selectable_value(
                    input,
                    LaneInput::Capture,
                    "Capture sample (SMPL, OTIS, OT2, VAST)",
                );
                if allow_lane_source || matches!(input, LaneInput::Lane(_)) {
                    for source in 0..NUM_LANES {
                        if source != lane {
                            ui.selectable_value(
                                input,
                                LaneInput::Lane(source as u8),
                                format!("Lane {} into VAST", source + 1),
                            );
                        }
                    }
                }
            });
        if has_take {
            let region = &mut routing.region;
            ui.horizontal(|ui| {
                ui.add(
                    egui::DragValue::new(&mut region.trim_start)
                        .range(0.0..=1.0)
                        .speed(0.005)
                        .prefix("Start "),
                );
                ui.add(
                    egui::DragValue::new(&mut region.trim_end)
                        .range(0.0..=1.0)
                        .speed(0.005)
                        .prefix("End "),
                );
                ui.checkbox(&mut region.loop_enabled, "Sustain loop");
            });
            ui.add(
                egui::DragValue::new(&mut routing.frame_size)
                    .range(2..=u16::MAX)
                    .suffix(" samples per frame"),
            );
        }
        ui.checkbox(&mut routing.frame_bytebus, "Clock OTIS frames from ByteBus");
        ui.separator();
        ui.checkbox(&mut routing.bytebus.enabled, "Register → Lookup → BBUS");
        if routing.bytebus.enabled || routing.frame_bytebus || shader_uses_lookup {
            ui.add(egui::DragValue::new(&mut routing.bytebus.reset_word).prefix("Reset word "));
            let label = |lookup| match lookup {
                ByteLookup::Identity => "Identity",
                ByteLookup::Invert => "Invert",
                ByteLookup::Square => "Square",
                ByteLookup::Fold => "Fold",
            };
            egui::ComboBox::from_label("Lookup")
                .selected_text(label(routing.bytebus.lookup))
                .show_ui(ui, |ui| {
                    for lookup in [
                        ByteLookup::Identity,
                        ByteLookup::Invert,
                        ByteLookup::Square,
                        ByteLookup::Fold,
                    ] {
                        ui.selectable_value(&mut routing.bytebus.lookup, lookup, label(lookup));
                    }
                });
            if let Some(word) = live_word {
                ui.monospace(format!("Held {word:02X}"));
            }
        }
        if routing_error {
            ui.label("Lane routing would form a cycle");
        }
    });
}
