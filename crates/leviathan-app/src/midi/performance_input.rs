//! Optional generic input. Each connection owns a fresh bounded queue so
//! previous devices cannot leave commands behind on reconnect.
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
            _ => return None,
        }),
        MidiEvent::ControlChange {
            controller: 1,
            value,
        } => Some(Morph(f32::from(value) / 127.)),
        _ => None,
    }
}

struct Link {
    id: String,
    _connection: MidiInputConnection<()>,
    rx: Consumer<(Instant, Action)>,
    lost: Arc<AtomicBool>,
}

impl Link {
    fn open(id: String) -> Result<Self, String> {
        let input = MidiInput::new("Leviathan Performance").map_err(|e| e.to_string())?;
        let port = input
            .find_port_by_id(&id)
            .ok_or("Controller disappeared. Refresh MIDI.")?;
        let (mut tx, rx) = RingBuffer::new(256);
        let lost = Arc::new(AtomicBool::new(false));
        let overflow = lost.clone();
        let connection = input
            .connect(
                &port,
                "Leviathan Performance",
                move |_, bytes, _| {
                    let now = Instant::now();
                    parse_packet(bytes, |event| {
                        if let Some(action) = map(event) {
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
    pub(super) error: Option<String>,
}
impl Input {
    pub(super) fn id(&self) -> Option<&str> {
        self.link.as_ref().map(|l| l.id.as_str())
    }

    pub(super) fn refresh(&mut self, ports: &[Port]) {
        if self
            .id()
            .is_some_and(|id| !ports.iter().any(|p| p.id == id))
        {
            self.link = None;
            self.error = Some("Performance controller disconnected.".into());
        }
    }

    pub(super) fn draw(&mut self, ui: &mut egui::Ui, ports: &[Port], instrument: Option<&str>) {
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
            self.link = None;
            self.error = None;
            if let Some(id) = selected {
                match Link::open(id) {
                    Ok(link) => self.link = Some(link),
                    Err(e) => self.error = Some(e),
                }
            }
        }
        if let Some(e) = &self.error {
            ui.colored_label(ui.visuals().warn_fg_color, e);
        }
        ui.collapsing("Generic controller map", |ui| {
            ui.label("Dedicated port · all channels · no note entry or clock sync");
            ui.label("Notes 36–51 patterns 00–0F · 52–59 mute · 60–67 solo");
            ui.label("68–75 snapshot A · 76–83 snapshot B · CC 1 morph");
            ui.label(
                "84 play · 85 pause · 86 reset · 87 fill · 88 song · 89 clear mutes and solos",
            );
        });
    }

    pub(super) fn drain(&mut self, ctx: &egui::Context, allow: bool, actions: &mut Vec<Action>) {
        let Some(link) = self.link.as_mut() else {
            return;
        };
        ctx.request_repaint_after(Duration::from_millis(10));
        if !drain_batch(&mut link.rx, &link.lost, allow, actions) {
            self.link = None;
            self.error = Some("Performance input overflow. Reconnect the controller.".into());
        }
    }
}

fn drain_batch(
    rx: &mut Consumer<(Instant, Action)>,
    lost: &AtomicBool,
    allow: bool,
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
        let mut out = Vec::new();
        let now = Instant::now();
        tx.push((now, Action::ToggleFill)).unwrap();
        assert!(drain_batch(&mut rx, &lost, false, &mut out));
        assert!(out.is_empty());
        tx.push((now - Duration::from_secs(1), Action::Reset))
            .unwrap();
        for event in [
            Action::Morph(0.1),
            Action::Morph(0.4),
            Action::SnapshotB(2),
            Action::Morph(0.9),
        ] {
            tx.push((now, event)).unwrap();
        }
        assert!(drain_batch(&mut rx, &lost, true, &mut out));
        assert_eq!(
            out,
            [Action::Morph(0.4), Action::SnapshotB(2), Action::Morph(0.9)]
        );
        out.clear();
        tx.push((now, Action::Play(true))).unwrap();
        lost.store(true, Ordering::Release);
        assert!(!drain_batch(&mut rx, &lost, true, &mut out));
        assert!(out.is_empty());
    }

    #[test]
    fn performance_input_ignores_note_off_clock_and_unassigned_controls() {
        let mut actions = vec![];
        parse_packet(
            &[
                0x91, 36, 120, 36, 0, 0xf8, 52, 64, 0x81, 52, 1, 0xb0, 1, 127, 2, 64, 0xfa, 0xfc,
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
                Action::Morph(1.)
            ]
        );
    }
}
