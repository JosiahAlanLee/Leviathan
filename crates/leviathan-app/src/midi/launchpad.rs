//! Original Launchpad, X-Y mode. Novation Launchpad Programmer's Reference,
//! pp. 3–7. MIDI keys are 16 * row + column. The right-hand column is 8.
use crate::lane_mix::LaneMixAction;
use crate::performance::{Action, Feedback};
use leviathan_core::LaunchTarget;
use midir::MidiOutput;
use std::sync::mpsc::{self, SyncSender};
use std::thread::{self, JoinHandle};

const OFF: u8 = 12;
const RED: u8 = 15;
const AMBER: u8 = 63;
const DIM_AMBER: u8 = 29;
const GREEN: u8 = 60;
const DIM_GREEN: u8 = 28;
const RESET: [u8; 3] = [0xb0, 0, 0];
type Frame = [u8; 72];

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Press {
    Action(Action),
    Bank(u8),
    Pattern(u8),
}

pub(super) fn decode(note: u8) -> Option<Press> {
    let (row, col) = (note / 16, note % 16);
    if row >= 8 || col > 8 {
        return None;
    }
    if col == 8 {
        return Some(Press::Bank(row));
    }
    use Action::*;
    Some(Press::Action(match row {
        0 | 1 => return Some(Press::Pattern(row * 8 + col)),
        2 => Mix(LaneMixAction::Mute(col.into())),
        3 => Mix(LaneMixAction::Solo(col.into())),
        4 => SnapshotA(col),
        5 => SnapshotB(col),
        6 => Morph(f32::from(col) / 7.),
        7 => match col {
            0 => Play(true),
            1 => Play(false),
            2 => Reset,
            3 => ToggleFill,
            4 => Launch(LaunchTarget::Chain),
            5 => Mix(LaneMixAction::Clear),
            6 => ToggleTake,
            7 => ToggleMark,
            _ => return None,
        },
        _ => return None,
    }))
}

impl Press {
    pub(super) fn resolve(self, bank: &mut u8) -> Option<Action> {
        match self {
            Self::Action(action) => Some(action),
            Self::Bank(page) => {
                *bank = page;
                None
            }
            Self::Pattern(slot) => Some(Action::Launch(LaunchTarget::Pattern(
                usize::from(*bank) * 16 + usize::from(slot),
            ))),
        }
    }
}

fn lights(state: Feedback, bank: u8, blink: bool) -> Frame {
    let mut leds = [OFF; 72];
    let song = state.song;
    let queued = if blink { AMBER } else { DIM_AMBER };
    for row in 0..8 {
        leds[row * 9 + 8] = if row == usize::from(bank) {
            AMBER
        } else if row * 16 < state.patterns {
            DIM_GREEN
        } else {
            OFF
        };
        for col in 0..8 {
            let bit = 1 << col;
            leds[row * 9 + col] = match row {
                0 | 1 => {
                    let index = usize::from(bank) * 16 + row * 8 + col;
                    if index >= state.patterns {
                        OFF
                    } else if song.queued == Some(LaunchTarget::Pattern(index)) {
                        queued
                    } else if index == song.pattern {
                        GREEN
                    } else {
                        DIM_GREEN
                    }
                }
                2 => {
                    if state.muted & bit != 0 {
                        RED
                    } else {
                        OFF
                    }
                }
                3 => {
                    if state.solo & bit != 0 {
                        AMBER
                    } else {
                        OFF
                    }
                }
                4 => {
                    if usize::from(state.a) == col {
                        GREEN
                    } else {
                        DIM_GREEN
                    }
                }
                5 => {
                    if usize::from(state.b) == col {
                        AMBER
                    } else {
                        DIM_AMBER
                    }
                }
                6 => {
                    if col == (state.morph.clamp(0., 1.) * 7.).round() as usize {
                        GREEN
                    } else {
                        OFF
                    }
                }
                _ => match col {
                    0 => {
                        if state.playing {
                            GREEN
                        } else {
                            DIM_GREEN
                        }
                    }
                    1 => {
                        if state.playing {
                            DIM_AMBER
                        } else {
                            AMBER
                        }
                    }
                    2 => DIM_AMBER,
                    3 => {
                        if state.fill || song.auto_fill {
                            AMBER
                        } else {
                            DIM_AMBER
                        }
                    }
                    4 => {
                        if song.queued == Some(LaunchTarget::Chain) {
                            queued
                        } else if song.chain_entry.is_some() {
                            GREEN
                        } else if state.has_chain {
                            DIM_GREEN
                        } else {
                            OFF
                        }
                    }
                    5 => {
                        if state.muted | state.solo != 0 {
                            RED
                        } else {
                            OFF
                        }
                    }
                    6 => {
                        if state.capturing {
                            RED
                        } else {
                            DIM_GREEN
                        }
                    }
                    7 => match state.mark {
                        Some(true) => AMBER,
                        Some(false) => DIM_AMBER,
                        None => OFF,
                    },
                    _ => OFF,
                },
            };
        }
    }
    leds
}

fn changes<'a>(prev: &'a Frame, next: &'a Frame) -> impl Iterator<Item = [u8; 3]> + 'a {
    next.iter().enumerate().filter_map(move |(i, &color)| {
        (prev[i] != color).then_some([0x90, (i / 9 * 16 + i % 9) as u8, color])
    })
}

// The UI never waits for a MIDI write. One outstanding frame bounds latency;
// retry a skipped update from the current state on the next GUI tick.
pub(super) struct Output {
    pub(super) meter: std::sync::Arc<super::activity::Meter>,
    pub id: String,
    tx: Option<SyncSender<Frame>>,
    worker: Option<JoinHandle<Result<(), String>>>,
    last: Option<Frame>,
}

impl Output {
    pub fn open(id: String) -> Result<Self, String> {
        let (tx, rx) = mpsc::sync_channel::<Frame>(1);
        let target = id.clone();
        let meter = std::sync::Arc::new(super::activity::Meter::default());
        let writes = meter.clone();
        let worker = thread::Builder::new()
            .name("launchpad-leds".into())
            .spawn(move || {
                let midi = MidiOutput::new("Leviathan Launchpad").map_err(|e| e.to_string())?;
                let port = midi
                    .find_port_by_id(&target)
                    .ok_or("Launchpad output disappeared")?;
                let mut out = midi
                    .connect(&port, "Launchpad MK1 LEDs")
                    .map_err(|e| e.to_string())?;
                writes.sent(&RESET, out.send(&RESET)).map_err(|e| e.to_string())?;
                let mut prev = [OFF; 72];
                while let Ok(next) = rx.recv() {
                    for msg in changes(&prev, &next) {
                        writes.sent(&msg, out.send(&msg)).map_err(|e| e.to_string())?;
                    }
                    prev = next;
                }
                writes.sent(&RESET, out.send(&RESET)).map_err(|e| e.to_string())
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            meter,
            id,
            tx: Some(tx),
            worker: Some(worker),
            last: None,
        })
    }

    pub fn update(&mut self, state: Feedback, bank: u8, blink: bool) -> Result<(), String> {
        if self.worker.as_ref().is_some_and(|w| w.is_finished()) {
            return self
                .worker
                .take()
                .unwrap()
                .join()
                .map_err(|_| "LED worker stopped")?;
        }
        let next = lights(state, bank, blink);
        if self.last != Some(next) && self.tx.as_ref().unwrap().try_send(next).is_ok() {
            self.last = Some(next);
        }
        Ok(())
    }
}
impl Drop for Output {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> Feedback {
        Feedback {
            song: Default::default(),
            patterns: 128,
            has_chain: true,
            morph: 0.,
            capturing: false,
            mark: None,
            playing: false,
            fill: false,
            muted: 0,
            solo: 0,
            a: 0,
            b: 1,
        }
    }

    #[test]
    fn launchpad_banks_cover_128_patterns_with_matching_led_addresses() {
        let mut bank = 0;
        for page in 0..8 {
            assert_eq!(decode(page * 16 + 8).unwrap().resolve(&mut bank), None);
            for slot in 0..16 {
                let key = slot / 8 * 16 + slot % 8;
                let index = usize::from(page * 16 + slot);
                assert_eq!(
                    decode(key).unwrap().resolve(&mut bank),
                    Some(Action::Launch(LaunchTarget::Pattern(index)))
                );
                let mut s = state();
                s.song.pattern = index;
                let frame = lights(s, bank, false);
                assert!(changes(&[OFF; 72], &frame).any(|msg| msg == [0x90, key, GREEN]));
                assert_eq!(frame[usize::from(page) * 9 + 8], AMBER);
            }
        }
        for n in [9, 15, 31, 127, 128] {
            assert_eq!(decode(n), None);
        }
    }

    #[test]
    fn launchpad_pending_is_distinct_from_current_until_boundary() {
        let mut s = state();
        s.patterns = 2;
        s.song.queued = Some(LaunchTarget::Pattern(1));
        let first = lights(s, 0, true);
        assert_eq!(first[..3], [GREEN, AMBER, OFF]);
        let second = lights(s, 0, false);
        assert_eq!(
            changes(&first, &second).collect::<Vec<_>>(),
            [[0x90, 1, DIM_AMBER]]
        );
        s.song.queued = None;
        s.song.pattern = 1;
        let landed = lights(s, 0, true);
        assert_eq!(landed[..3], [DIM_GREEN, GREEN, OFF]);
        assert_eq!(changes(&landed, &lights(s, 0, false)).count(), 0);
    }

    #[test]
    fn launchpad_mixer_snapshots_morph_and_transport_follow_state() {
        let mut s = state();
        s.capturing = true;
        s.mark = Some(true);
        s.muted = 128;
        s.solo = 1;
        s.morph = 1.;
        s.playing = true;
        s.song.auto_fill = true;
        s.song.queued = Some(LaunchTarget::Chain);
        let frame = lights(s, 0, true);
        for (key, color, action) in [
            (39, RED, Action::Mix(LaneMixAction::Mute(7))),
            (48, AMBER, Action::Mix(LaneMixAction::Solo(0))),
            (64, GREEN, Action::SnapshotA(0)),
            (81, AMBER, Action::SnapshotB(1)),
            (103, GREEN, Action::Morph(1.)),
            (112, GREEN, Action::Play(true)),
            (113, DIM_AMBER, Action::Play(false)),
            (114, DIM_AMBER, Action::Reset),
            (115, AMBER, Action::ToggleFill),
            (116, AMBER, Action::Launch(LaunchTarget::Chain)),
            (117, RED, Action::Mix(LaneMixAction::Clear)),
            (118, RED, Action::ToggleTake),
            (119, AMBER, Action::ToggleMark),
        ] {
            assert_eq!(decode(key), Some(Press::Action(action)));
            assert!(changes(&[OFF; 72], &frame).any(|msg| msg == [0x90, key, color]));
        }
    }
}
