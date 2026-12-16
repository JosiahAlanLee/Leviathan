// SPDX-License-Identifier: BSD-3-Clause
//! Passive MIDI diagnostics. Each link has one writer. Callbacks publish fixed
//! words only. The UI decodes a bounded history without touching music queues.
use super::*;
use crate::ui_style;
use std::sync::atomic::Ordering::{Acquire, Relaxed, Release};

const HISTORY: usize = 16;

#[derive(Debug, Default)]
pub(crate) struct Meter {
    data: AtomicU64,
    clocks: AtomicU64,
    sensing: AtomicU64,
    failures: AtomicU64,
    // High 32 bits identify the sequence, low 32 bits hold a short message.
    history: [AtomicU64; HISTORY],
}

impl Meter {
    fn record(&self, bytes: &[u8]) {
        match bytes {
            [] => return,
            [0xf8] => {
                self.clocks.fetch_add(1, Relaxed);
                return;
            }
            [0xfe] => {
                self.sensing.fetch_add(1, Relaxed);
                return;
            }
            _ => {}
        }
        let seq = self.data.load(Relaxed).wrapping_add(1);
        let mut packed = [0; 4];
        let size = bytes.len().min(3);
        packed[..size].copy_from_slice(&bytes[..size]);
        packed[3] = size as u8;
        self.history[seq as usize % HISTORY]
            .store((seq << 32) | u64::from(u32::from_le_bytes(packed)), Release);
        self.data.store(seq, Release);
    }

    pub(crate) fn sent<E>(&self, bytes: &[u8], result: Result<(), E>) -> Result<(), E> {
        if result.is_ok() {
            self.record(bytes);
        } else {
            self.failures.fetch_add(1, Relaxed);
        }
        result
    }

    #[cfg(test)]
    pub(crate) fn failed_writes(&self) -> u64 {
        self.failures.load(Relaxed)
    }

    pub(crate) fn recent(&self) -> impl Iterator<Item = [u8; 4]> + '_ {
        let end = self.data.load(Acquire);
        (0..end.min(HISTORY as u64)).filter_map(move |offset| {
            let seq = end - offset;
            let item = self.history[seq as usize % HISTORY].load(Acquire);
            (item >> 32 == u64::from(seq as u32)).then(|| (item as u32).to_le_bytes())
        })
    }
}

// Separate from playback parsing so unmapped controllers and bend messages
// remain visible. No SysEx payload is retained, even across callback fragments.
#[derive(Default)]
pub(super) struct Tap {
    pub meter: Arc<Meter>,
    bytes: [u8; 3],
    used: usize,
}
impl Tap {
    pub fn feed(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            match byte {
                0xf8..=0xff => self.meter.record(&[byte]),
                0xf0 | 0xf4..=0xf7 => {
                    if byte != 0xf7 {
                        self.meter.record(&[byte]);
                    }
                    self.used = 0;
                }
                0x80..=0xf3 => {
                    self.bytes[0] = byte;
                    self.used = 1;
                }
                _ if self.used != 0 => {
                    self.bytes[self.used] = byte;
                    self.used += 1;
                    let len = match self.bytes[0] {
                        0xc0..=0xdf | 0xf1 | 0xf3 => 2,
                        _ => 3,
                    };
                    if self.used == len {
                        self.meter.record(&self.bytes[..len]);
                        self.used = usize::from(self.bytes[0] < 0xf0);
                    }
                }
                _ => {}
            }
        }
    }
}

const LED_OUTPUT: usize = 5;

fn describe_link(role: usize, msg: [u8; 4]) -> String {
    match (role, msg) {
        (LED_OUTPUT, [0x90, key, color, 3]) => {
            format!(
                "90 {key:02X} {color:02X}  LED row {} · column {} · code {color}",
                key / 16 + 1,
                key % 16 + 1
            )
        }
        (LED_OUTPUT, [0xb0, 0, 0, 3]) => "B0 00 00  Reset lights".into(),
        _ => describe(msg),
    }
}

fn describe([s, a, b, len]: [u8; 4]) -> String {
    let note = || crate::midi_label(a);
    let body = match s {
        0x80..=0x9f if s < 0x90 || b == 0 => format!("Note off {} ({a})", note()),
        0x90..=0x9f => format!("Note on {} ({a}) · velocity {b}", note()),
        0xa0..=0xaf => format!("Key pressure {a} · {b}"),
        0xb0..=0xbf => format!("CC {a} · value {b}"),
        0xc0..=0xcf => format!("Program {a}"),
        0xd0..=0xdf => format!("Pressure {a}"),
        0xe0..=0xef => format!("Pitch bend {:+}", i32::from(a) + (i32::from(b) << 7) - 8192),
        0xf0 => "SysEx start".into(),
        0xfa => "Start".into(),
        0xfb => "Continue".into(),
        0xfc => "Stop".into(),
        0xff => "Reset".into(),
        _ => "System".into(),
    };
    let hex = match len {
        1 => format!("{s:02X}"),
        2 => format!("{s:02X} {a:02X}"),
        _ => format!("{s:02X} {a:02X} {b:02X}"),
    };
    if s < 0xf0 {
        format!("{hex:<8}  Ch {} · {body}", (s & 15) + 1)
    } else {
        format!("{hex:<8}  {body}")
    }
}

#[derive(Default)]
struct Pulse {
    counts: [u64; 4],
    until: [f64; 4],
}
impl Pulse {
    fn poll(&mut self, meter: Option<&Meter>, now: f64) {
        let Some(m) = meter else {
            *self = Self::default();
            return;
        };
        for (i, c) in [&m.data, &m.clocks, &m.sensing, &m.failures]
            .iter()
            .enumerate()
        {
            let value = c.load(Acquire);
            if self.counts[i] != value {
                self.until[i] = if value == 0 { 0. } else { now + 0.16 };
                self.counts[i] = value;
            }
        }
    }
    fn color(&self, now: f64) -> egui::Color32 {
        if self.until[3] > now {
            ui_style::ACCENT_RED
        } else if self.until[0] > now {
            ui_style::ACCENT_EMERALD
        } else if self.until[1] > now {
            ui_style::ACCENT_CYAN
        } else if self.until[2] > now {
            ui_style::ACCENT_AMBER
        } else {
            ui_style::TEXT_MUTED
        }
    }
}

#[derive(Default)]
pub(super) struct Panel {
    pub open: bool,
    pulses: [Pulse; 6],
    selected: usize,
    held: Option<(usize, String, Vec<[u8; 4]>)>,
}

impl MidiControls {
    pub(crate) fn activity_button(&mut self, ui: &mut egui::Ui) {
        if ui.button("Activity monitor…").clicked() {
            self.activity.open = true;
            ui.close_menu();
        }
    }

    pub(crate) fn activity_ui(
        &mut self,
        ui: &mut egui::Ui,
        button: egui::Rect,
        outputs: &crate::midi_output_ui::MidiOutputControls,
    ) {
        let status = outputs.monitor_status();
        let now = ui.input(|i| i.time);
        let input_name = |id: &str| {
            self.ports
                .iter()
                .find(|p| p.id == id)
                .map(|p| p.name.as_str())
                .unwrap_or("Connected")
        };
        let output_name = |id: &str| {
            status
                .ports
                .iter()
                .find(|p| p.id == id)
                .map(|p| p.name.as_str())
                .unwrap_or("Connected")
        };
        let links = [
            (
                "Notes / clock",
                self.active
                    .as_ref()
                    .map(|a| (input_name(&a.id), a.meter.as_ref())),
            ),
            (
                "Performance",
                self.performance
                    .input_meter()
                    .map(|(id, m)| (input_name(id), m)),
            ),
            (
                "Observer LOW",
                self.observer.meter(0).map(|(id, m)| (input_name(id), m)),
            ),
            (
                "Observer HIGH",
                self.observer.meter(1).map(|(id, m)| (input_name(id), m)),
            ),
            (
                "MIDI out",
                status.meter.as_deref().map(|m| {
                    (
                        status
                            .connected
                            .as_deref()
                            .map(output_name)
                            .unwrap_or("Off · last connection"),
                        m,
                    )
                }),
            ),
            (
                "MK1 LEDs",
                self.performance
                    .output_meter()
                    .map(|(id, m)| (output_name(id), m)),
            ),
        ];
        let panel = &mut self.activity;
        for (i, (_, link)) in links.iter().enumerate() {
            panel.pulses[i].poll(link.map(|(_, m)| m), now);
        }
        // Preserve toolbar width and the REC/EOB labels on narrow displays.
        for (i, range) in [0..4, 4..6].into_iter().enumerate() {
            if panel.pulses[range]
                .iter()
                .any(|p| p.until[0] > now || p.until[1] > now)
            {
                let x = button.left() + button.width() * i as f32 * 0.5;
                let y = button.bottom() - 1.;
                let color = if i == 0 {
                    ui_style::ACCENT_EMERALD
                } else {
                    ui_style::ACCENT_CYAN
                };
                ui.painter().line_segment(
                    [
                        egui::pos2(x + 2., y),
                        egui::pos2(x + button.width() * 0.5 - 2., y),
                    ],
                    egui::Stroke::new(2.0_f32, color),
                );
            }
        }
        if !panel.open {
            panel.held = None;
            return;
        }
        egui::Window::new("MIDI activity")
            .open(&mut panel.open)
            .default_pos(egui::pos2(
                (button.center().x - 220.).max(8.),
                button.bottom() + 8.,
            ))
            .default_width(444.)
            .resizable(true)
            .vscroll(true)
            .show(ui.ctx(), |ui| {
                ui.small("Green · data   Blue · clock   Amber · sensing   Red · write failure");
                for (i, (name, link)) in links.iter().enumerate() {
                    let pulse = &panel.pulses[i];
                    ui.horizontal_wrapped(|ui| {
                        let (rect, _) =
                            ui.allocate_exact_size(egui::vec2(10., 12.), egui::Sense::hover());
                        ui.painter()
                            .circle_filled(rect.center(), 4., pulse.color(now));
                        ui.selectable_value(&mut panel.selected, i, *name);
                        if let Some((_, meter)) = link {
                            if let Some(last) = meter.recent().next() {
                                ui.small(describe_link(i, last));
                            } else {
                                ui.small(if pulse.counts[1] != 0 {
                                    "Clock received"
                                } else if pulse.counts[2] != 0 {
                                    "Active sensing received"
                                } else {
                                    "Waiting for data"
                                });
                            }
                        } else {
                            ui.weak("Off");
                        }
                    });
                }
                ui.separator();
                for error in [
                    self.error.as_ref(),
                    self.performance.error.as_ref(),
                    self.observer.error.as_ref(),
                    status.error.as_ref(),
                ]
                .into_iter()
                .flatten()
                {
                    ui.colored_label(ui_style::ACCENT_RED, error);
                }
                if let Some(fault) = status.fault {
                    ui.colored_label(ui_style::ACCENT_RED, fault.to_string());
                }
                let i = panel.selected;
                let (name, link) = links[i];
                let Some((port, meter)) = link else {
                    panel.held = None;
                    ui.label(format!("Choose a port for {name} in MIDI."));
                    return;
                };
                ui.strong(format!("{name} · {port}"));
                let [data, clock, sensing, errors] = panel.pulses[i].counts;
                ui.label(format!("Data {data} · Clock {clock} · Sensing {sensing}"));
                if i >= 4 {
                    ui.small(format!(
                        "Successful writes only · {errors} failed. Device receipt is unconfirmed."
                    ));
                } else {
                    ui.small("Received before mapping, recording or arming.");
                }
                ui.separator();
                if panel
                    .held
                    .as_ref()
                    .is_some_and(|(role, device, _)| *role != i || device != port)
                {
                    panel.held = None;
                }
                ui.horizontal_wrapped(|ui| {
                    ui.strong("Recent data · newest first");
                    let mut hold = panel.held.is_some();
                    if ui
                        .checkbox(&mut hold, "Hold history")
                        .on_hover_text(
                            "Freeze the last 16 messages here. Counters and MIDI routing continue.",
                        )
                        .changed()
                    {
                        panel.held = hold.then(|| (i, port.to_owned(), meter.recent().collect()));
                    }
                });
                let mut row = |msg| {
                    ui.monospace(describe_link(i, msg));
                };
                if let Some((_, _, held)) = &panel.held {
                    held.iter().copied().for_each(&mut row);
                } else {
                    meter.recent().for_each(row);
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clocks_and_sensing_do_not_hide_running_status_or_sysex_boundaries() {
        let mut tap = Tap::default();
        tap.feed(&[
            0x91, 60, 0xf8, 100, 61, 0, 0xfe, 0xb5, 22, 1, 22, 127, 0xf0, 45, 0xf8,
        ]);
        tap.feed(&[25, 30, 0xf7, 0xfa, 0xe0, 0, 64, 0xc0, 5]);
        let data = tap.meter.recent().map(describe).collect::<Vec<_>>();
        assert_eq!(data.len(), 8);
        assert!(data[0].contains("Program 5"));
        assert!(data[1].contains("Pitch bend +0"));
        assert_eq!(data[2], "FA        Start");
        assert_eq!(data[3], "F0        SysEx start");
        assert_eq!(data[4], "B5 16 7F  Ch 6 · CC 22 · value 127");
        assert!(data[6].contains("Note off"));
        assert!(data[7].contains("Ch 2 · Note on C-4 (60)"));
        let mut p = Pulse::default();
        p.poll(Some(&tap.meter), 1.);
        assert_eq!(p.counts, [8, 2, 1, 0]);
        assert_eq!(p.color(1.15), ui_style::ACCENT_EMERALD);
        p.poll(Some(&tap.meter), 1.2);
        assert_eq!(p.color(1.2), ui_style::TEXT_MUTED);
        p.poll(None, 1.3);
        assert_eq!(p.counts, [0; 4]);
    }

    #[test]
    fn led_feedback_is_distinct_from_playable_notes() {
        let msg = [0x90, 17, 60, 3];
        assert!(describe_link(LED_OUTPUT, msg).contains("LED row 2 · column 2"));
        assert!(describe_link(4, msg).contains("Note on"));
    }

    #[test]
    fn history_is_bounded_and_clock_traffic_cannot_displace_data() {
        let mut tap = Tap::default();
        for i in 0..100 {
            tap.feed(&[0xb0, 7, i]);
        }
        tap.feed(&[0xf8; 200]);
        assert_eq!(
            tap.meter.recent().map(|m| m[2]).collect::<Vec<_>>(),
            (84..100).rev().collect::<Vec<_>>()
        );
        assert_eq!(tap.meter.data.load(Relaxed), 100);
    }

    #[test]
    fn opening_monitor_does_not_arm_recording_or_open_ports() {
        let ctx = egui::Context::default();
        let (mut midi, _) = MidiControls::new();
        let (out, _) = crate::midi_output_ui::MidiOutputControls::new();
        midi.activity.open = true;
        let render = |midi: &mut MidiControls| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(420., 760.),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default()
                        .show(ctx, |ui| midi.activity_ui(ui, ui.max_rect(), &out));
                },
            )
        };
        let _ = render(&mut midi);
        let output = render(&mut midi);
        for name in [
            "Notes / clock",
            "Performance",
            "Observer LOW",
            "Observer HIGH",
            "MIDI out",
            "MK1 LEDs",
        ] {
            assert!(output.shapes.iter().any(|s|matches!(&s.shape,egui::Shape::Text(t) if t.galley.text()==name && t.visual_bounding_rect().right() <=420.)),"{name}");
        }
        assert!(!midi.record_armed && midi.active.is_none() && !out.monitor_status().armed);
    }
}
