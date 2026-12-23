//! Optional controller input. Each connection owns a fresh bounded queue so
//! previous devices cannot leave commands behind on reconnect.
use super::launchpad::{self, Press};
use super::{parse_packet, MidiEvent, MidiInput, MidiInputConnection, Port};
use crate::{lane_mix::LaneMixAction, performance::Action};
use eframe::egui;
use leviathan_core::LaunchTarget;
use rtrb::{Consumer, RingBuffer};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};

fn map(event: MidiEvent) -> Option<Action> {
    use Action::*;
    match event {
        MidiEvent::NoteOn {
            key,
            velocity: 1..=127,
        } => Some(match key.note {
            n @ 36..=51 => Launch(LaunchTarget::Pattern((n - 36) as usize)),
            n @ 52..=59 => Mix(LaneMixAction::Mute((n - 52) as usize)),
            n @ 60..=67 => Mix(LaneMixAction::Solo((n - 60) as usize)),
            n @ 68..=75 => SnapshotA(n - 68),
            n @ 76..=83 => SnapshotB(n - 76),
            84 => Play(true),
            85 => Play(false),
            86 => Reset,
            87 => ToggleFill,
            88 => Launch(LaunchTarget::Chain),
            89 => Mix(LaneMixAction::Clear),
            90 => ToggleTake,
            91 => ToggleMark,
            _ => return None,
        }),
        MidiEvent::ControlChange {
            controller: 1,
            value,
            ..
        } => Some(Morph(f32::from(value) / 127.)),
        _ => None,
    }
}

fn decode(mk1: bool, event: MidiEvent) -> Option<Press> {
    if !mk1 {
        return map(event).map(Press::Action);
    }
    match event {
        MidiEvent::NoteOn {
            key,
            velocity: 1..=127,
        } if key.channel == 0 => launchpad::decode(key.note),
        _ => None,
    }
}

struct Link {
    meter: Arc<super::activity::Meter>,
    id: String,
    _connection: MidiInputConnection<()>,
    rx: Consumer<(Instant, Press)>,
    lost: Arc<AtomicBool>,
}

impl Link {
    fn open(id: String, mk1: bool) -> Result<Self, String> {
        let input = MidiInput::new("Leviathan Performance").map_err(|e| e.to_string())?;
        let port = input
            .find_port_by_id(&id)
            .ok_or("Controller disappeared. Refresh MIDI.")?;
        let (mut tx, rx) = RingBuffer::new(256);
        let lost = Arc::new(AtomicBool::new(false));
        let overflow = lost.clone();
        let mut tap = super::activity::Tap::default();
        let meter = tap.meter.clone();
        let connection = input
            .connect(
                &port,
                "Leviathan Performance",
                move |_, bytes, _| {
                    let now = Instant::now();
                    tap.feed(bytes);
                    parse_packet(bytes, |event| {
                        if let Some(action) = decode(mk1, event) {
                            if tx.push((now, action)).is_err() {
                                overflow.store(true, Ordering::Release);
                            }
                        }
                    });
                },
                (),
            )
            .map_err(|e| e.to_string())?;
        Ok(Self {
            meter,
            id,
            _connection: connection,
            rx,
            lost,
        })
    }
}

#[derive(Default)]
pub(super) struct Input {
    link: Option<Link>,
    pub(super) mk1: bool,
    bank: u8,
    output: Option<launchpad::Output>,
    pub(super) error: Option<String>,
}
impl Input {
    pub(super) fn input_meter(&self) -> Option<(&str, &super::activity::Meter)> {
        self.link.as_ref().map(|l| (l.id.as_str(), l.meter.as_ref()))
    }

    pub(super) fn output_meter(&self) -> Option<(&str, &super::activity::Meter)> {
        self.output.as_ref().map(|o| (o.id.as_str(), o.meter.as_ref()))
    }

    pub(super) fn id(&self) -> Option<&str> {
        self.link.as_ref().map(|l| l.id.as_str())
    }

    pub(super) fn led_port(&self) -> Option<&str> {
        self.output.as_ref().map(|o| o.id.as_str())
    }

    pub(super) fn update_lights(&mut self, feedback: crate::performance::Feedback, blink: bool) {
        if let Some(output) = &mut self.output {
            if let Err(e) = output.update(feedback, self.bank, blink) {
                self.output = None;
                self.error = Some(format!("Launchpad LEDs: {e}"));
            }
        }
    }

    fn disconnect(&mut self) {
        self.output = None;
        self.link = None;
        self.bank = 0;
    }

    pub(super) fn refresh(&mut self, ports: &[Port]) {
        if self
            .id()
            .is_some_and(|id| !ports.iter().any(|p| p.id == id))
        {
            self.disconnect();
            self.error = Some("Performance controller disconnected.".into());
        }
    }

    pub(super) fn draw(
        &mut self,
        ui: &mut egui::Ui,
        ports: &[Port],
        instrument: Option<&str>,
        outputs: &crate::midi_output_ui::MidiOutputControls,
    ) {
        let before = self.mk1;
        ui.horizontal_wrapped(|ui| {
            ui.label("Pad profile");
            ui.selectable_value(&mut self.mk1, false, "Generic");
            ui.selectable_value(&mut self.mk1, true, "Launchpad MK1");
        });
        if before != self.mk1 {
            self.disconnect();
            self.error = None;
        }
        let old = self.id().map(str::to_owned);
        let mut selected = old.clone();
        let name = ports
            .iter()
            .find(|p| Some(&p.id) == old.as_ref())
            .map_or("Off", |p| p.name.as_str());
        egui::ComboBox::from_label("Performance input")
            .selected_text(name)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut selected, None, "Off");
                for p in ports {
                    ui.add_enabled_ui(Some(p.id.as_str()) != instrument, |ui| {
                        ui.selectable_value(&mut selected, Some(p.id.clone()), &p.name);
                    });
                }
            });
        if selected != old {
            self.disconnect();
            self.error = None;
            if let Some(id) = selected {
                match Link::open(id, self.mk1) {
                    Ok(link) => self.link = Some(link),
                    Err(e) => self.error = Some(e),
                }
            }
        }
        if let Some(e) = &self.error {
            ui.colored_label(ui.visuals().warn_fg_color, e);
        }
        if self.mk1 {
            ui.label("Use Refresh outputs below. Choose only the Launchpad for LEDs. Other devices may play notes.");
            if self.link.is_some() {
                let old = self.led_port().map(str::to_owned);
                let mut selected = old.clone();
                let name = outputs
                    .led_candidates()
                    .find(|p| Some(&p.id) == old.as_ref())
                    .map(|p| p.name.as_str())
                    .unwrap_or(if old.is_some() { "Connected" } else { "Off" });
                egui::ComboBox::from_label("MK1 LED output")
                    .selected_text(name)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut selected, None, "Off");
                        for p in outputs.led_candidates() {
                            ui.selectable_value(&mut selected, Some(p.id.clone()), &p.name);
                        }
                    });
                if old != selected {
                    self.output = None;
                    self.error = None;
                    if let Some(id) = selected {
                        match launchpad::Output::open(id) {
                            Ok(output) => self.output = Some(output),
                            Err(error) => self.error = Some(error),
                        }
                    }
                }
                ui.label(format!(
                    "Patterns {:02X}–{:02X} · right buttons change banks",
                    self.bank * 16,
                    self.bank * 16 + 15
                ));
                ui.small("Rows 1–2 patterns, 3 mute, 4 solo, 5–6 A/B snapshots, 7 morph. Bottom row plays, pauses, resets, fills, cues song, clears mutes and solos, toggles capture and marks the current pass.");
            }
            return;
        }
        ui.collapsing("Generic controller map", |ui| {
            ui.label("Dedicated port · all channels · no note entry or clock sync");
            ui.label("Notes 36–51 patterns 00–0F · 52–59 mute · 60–67 solo");
            ui.label("68–75 snapshot A · 76–83 snapshot B · CC 1 morph");
            ui.label(
                "84 play · 85 pause · 86 reset · 87 fill · 88 song · 89 clear mix · 90 capture · 91 mark pass",
            );
        });
    }

    pub(super) fn drain(&mut self, ctx: &egui::Context, allow: bool, actions: &mut Vec<Action>) {
        let Some(link) = self.link.as_mut() else {
            return;
        };
        ctx.request_repaint_after(Duration::from_millis(10));
        if !drain_batch(&mut link.rx, &link.lost, allow, &mut self.bank, actions) {
            self.disconnect();
            self.error = Some("Performance input overflow. Reconnect the controller.".into());
        }
    }
}

fn drain_batch(
    rx: &mut Consumer<(Instant, Press)>,
    lost: &AtomicBool,
    allow: bool,
    bank: &mut u8,
    actions: &mut Vec<Action>,
) -> bool {
    let n = rx.slots();
    if lost.load(Ordering::Acquire) {
        return false;
    }
    for _ in 0..n {
        let Ok((at, action)) = rx.pop() else {
            break;
        };
        if allow && at.elapsed() < Duration::from_millis(500) {
            let Some(action) = action.resolve(bank) else {
                continue;
            };
            // Preserve the order of discrete events around a controller sweep.
            if matches!(action, Action::Morph(_))
                && matches!(actions.last(), Some(Action::Morph(_)))
            {
                actions.pop();
            }
            actions.push(action);
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn performance_input_discards_stale_modal_and_overflow_events_and_coalesces_cc() {
        let (mut tx, mut rx) = RingBuffer::new(8);
        let lost = AtomicBool::new(false);
        let mut bank = 0;
        let mut out = Vec::new();
        let now = Instant::now();
        tx.push((now, Press::Action(Action::ToggleFill))).unwrap();
        assert!(drain_batch(&mut rx, &lost, false, &mut bank, &mut out));
        assert!(out.is_empty());
        tx.push((now - Duration::from_secs(1), Press::Action(Action::Reset)))
            .unwrap();
        for event in [
            Action::Morph(0.1),
            Action::Morph(0.4),
            Action::SnapshotB(2),
            Action::Morph(0.9),
        ] {
            tx.push((now, Press::Action(event))).unwrap();
        }
        assert!(drain_batch(&mut rx, &lost, true, &mut bank, &mut out));
        assert_eq!(
            out,
            [Action::Morph(0.4), Action::SnapshotB(2), Action::Morph(0.9)]
        );
        out.clear();
        tx.push((now, Press::Action(Action::Play(true)))).unwrap();
        lost.store(true, Ordering::Release);
        assert!(!drain_batch(&mut rx, &lost, true, &mut bank, &mut out));
        assert!(out.is_empty());
    }

    #[test]
    fn performance_input_ignores_note_off_clock_and_unassigned_controls() {
        let mut actions = vec![];
        parse_packet(
            &[
                0x91, 36, 120, 36, 0, 0xf8, 52, 64, 0x81, 52, 1, 0xb0, 1, 127, 2, 64, 0xfa, 0xfc, 0x90, 91, 100, 91, 0,
            ],
            |event| {
                actions.extend(map(event));
            },
        );
        assert_eq!(
            actions,
            [
                Action::Launch(LaunchTarget::Pattern(0)),
                Action::Mix(LaneMixAction::Mute(0)),
                Action::Morph(1.),
                Action::ToggleMark,
            ]
        );
    }
}

#[cfg(test)]
#[test]
fn launchpad_filters_releases_and_resolves_pages_in_packet_order() {
    let (mut tx, mut rx) = RingBuffer::new(16);
    let mut bank = 0;
    let lost = AtomicBool::new(false);
    let mut actions = vec![];
    let now = Instant::now();
    tx.push((now, Press::Bank(7))).unwrap();
    assert!(drain_batch(&mut rx, &lost, false, &mut bank, &mut actions));
    assert_eq!(bank, 0);
    parse_packet(
        &[
            0x91, 24, 127, 0xb0, 104, 127, 1, 127, 0x90, 0, 127, 24, 127, 17, 127, 17, 0, 0x80, 17,
            64, 0x90, 32, 127,
        ],
        |e| {
            if let Some(press) = decode(true, e) {
                tx.push((now, press)).unwrap();
            }
        },
    );
    assert!(drain_batch(&mut rx, &lost, true, &mut bank, &mut actions));
    assert_eq!(bank, 1);
    assert_eq!(
        actions,
        [
            Action::Launch(LaunchTarget::Pattern(0)),
            Action::Launch(LaunchTarget::Pattern(25)),
            Action::Mix(LaneMixAction::Mute(0))
        ]
    );
}
