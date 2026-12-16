//! Optional, input-only ByteBus Observer ports. Never route these packets to
//! the instrument or sync queues. Each port has an independent time base.
use super::Port;
use eframe::egui;
use leviathan_core::{LaunchTarget, SongStatus};
use midir::{Ignore, MidiInput, MidiInputConnection};
use rtrb::{Consumer, RingBuffer};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};

const EOB: u8 = 1;
const CLOCK: u8 = 2;
const CARRY: u8 = 4;
const BEGIN: u8 = 8;
const OVERFLOW: u8 = 16;
const TIMEOUT: Duration = Duration::from_millis(300);
const ROLES: [&str; 2] = ["LOW", "HIGH"];

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
struct Frame {
    role: u8,
    seq: u32,
    ticks: u32,
    bits: u8,
    flags: u8,
    cv: i16,
}
fn decode(b: &[u8; 19]) -> Option<Frame> {
    if b[..5] != [240, 125, 66, 66, 2]
        || b[18] != 247
        || b[5] > 1
        || b[13] > 31
        || !matches!(b[14], 0..=8 | OVERFLOW)
        || b[1..18].iter().any(|x| *x > 127)
        || b[1..18].iter().map(|&x| u16::from(x)).sum::<u16>() % 128 != 0
    {
        return None;
    }
    let unpack = |bytes: &[u8]| {
        bytes
            .iter()
            .rev()
            .fold(0u32, |n, &x| (n << 7) | u32::from(x))
    };
    Some(Frame {
        role: b[5],
        seq: unpack(&b[6..9]),
        ticks: unpack(&b[9..13]),
        bits: b[13],
        flags: b[14],
        cv: unpack(&b[15..17]) as i16 - 8192,
    })
}

#[derive(Default)]
struct Decoder {
    data: [u8; 19],
    used: usize,
}
impl Decoder {
    fn feed(&mut self, bytes: &[u8], mut emit: impl FnMut(Frame)) {
        for &x in bytes {
            match x {
                248..=255 => continue,
                240 => {
                    self.data[0] = 240;
                    self.used = 1;
                }
                247 => {
                    if self.used == 18 {
                        self.data[18] = 247;
                        if let Some(frame) = decode(&self.data) {
                            emit(frame)
                        }
                    }
                    self.used = 0;
                }
                0..=127 if self.used > 0 && self.used < 18 => {
                    self.data[self.used] = x;
                    self.used += 1;
                }
                _ => self.used = 0,
            }
        }
    }
}

struct Link {
    meter: Arc<super::activity::Meter>,
    id: String,
    _connection: Option<MidiInputConnection<()>>,
    rx: Consumer<(Instant, Frame)>,
    lost: Arc<AtomicBool>,
}
impl Link {
    fn open(id: String) -> Result<Self, String> {
        let mut input = MidiInput::new("Leviathan Observer").map_err(|e| e.to_string())?;
        input.ignore(Ignore::None);
        let port = input.find_port_by_id(&id).ok_or("Refresh MIDI ports")?;
        let (mut tx, rx) = RingBuffer::new(256);
        let lost = Arc::new(AtomicBool::new(false));
        let flag = lost.clone();
        let mut decoder = Decoder::default();
        let mut tap = super::activity::Tap::default();
        let meter = tap.meter.clone();
        let connection = input
            .connect(
                &port,
                "ByteBus Observer",
                move |_, bytes, _| {
                    tap.feed(bytes);
                    decoder.feed(bytes, |frame| {
                        if tx.push((Instant::now(), frame)).is_err() {
                            flag.store(true, Ordering::Release);
                        }
                    });
                },
                (),
            )
            .map_err(|e| e.to_string())?;
        Ok(Self {
            meter,
            id,
            _connection: Some(connection),
            rx,
            lost,
        })
    }
}

#[derive(Default)]
struct Monitor {
    last: Option<(Instant, Frame)>,
    last_clock: Option<u32>,
    interval: Option<u32>,
    counts: [u64; 3],
    warning: Option<&'static str>,
}
enum Update {
    Monitor,
    Burst,
    Reset,
}
impl Monitor {
    fn reset(&mut self, why: &'static str) -> Update {
        *self = Self {
            warning: Some(why),
            ..Self::default()
        };
        Update::Reset
    }
    fn receive(&mut self, role: usize, at: Instant, f: Frame) -> Update {
        if usize::from(f.role) != role {
            return self.reset("Wrong role");
        }
        if f.flags == OVERFLOW {
            return self.reset("Device overrun");
        }
        let Some((prev_at, prev)) = self.last else {
            self.last = Some((at, f));
            return Update::Monitor;
        };
        if prev == f {
            return Update::Monitor;
        }
        if f.flags == BEGIN
            || at.duration_since(prev_at) > TIMEOUT
            || f.seq != (prev.seq + 1) & 0x1fffff
        {
            self.reset("Stream restarted or gap");
            self.last = Some((at, f));
            return Update::Reset;
        }
        self.last = Some((at, f));
        for (i, bit) in [EOB, CLOCK, CARRY].iter().enumerate() {
            self.counts[i] += u64::from(f.flags & *bit != 0);
        }
        if f.flags & CLOCK != 0 {
            self.interval = self.last_clock.map(|t| f.ticks.wrapping_sub(t) & 0xfffffff);
            self.last_clock = Some(f.ticks);
        }
        if f.flags & EOB != 0 {
            Update::Burst
        } else {
            Update::Monitor
        }
    }
}

#[derive(Default, Copy, Clone, PartialEq, Eq)]
enum Action {
    #[default]
    Next,
    Bits,
    Restart,
}
impl Action {
    fn target(
        self,
        bits: u8,
        song: SongStatus,
        patterns: usize,
        has_chain: bool,
    ) -> Option<LaunchTarget> {
        if song.queued.is_some() || patterns == 0 {
            return None;
        }
        match self {
            Self::Next => Some(LaunchTarget::Pattern((song.pattern + 1) % patterns)),
            Self::Bits => {
                let n = usize::from(bits & 15);
                (n < patterns).then_some(LaunchTarget::Pattern(n))
            }
            Self::Restart => has_chain.then_some(LaunchTarget::Chain),
        }
    }
}

#[derive(Default)]
pub(crate) struct Observer {
    links: [Option<Link>; 2],
    monitors: [Monitor; 2],
    source: usize,
    action: Action,
    armed: Option<Instant>,
    pub(super) error: Option<String>,
}
impl Observer {
    pub(super) fn meter(&self, i: usize) -> Option<(&str, &super::activity::Meter)> {
        self.links[i].as_ref().map(|l| (l.id.as_str(), l.meter.as_ref()))
    }

    pub(crate) fn rehearsal_target(
        &self, song: SongStatus, patterns: usize, has_chain: bool,
    ) -> Option<LaunchTarget> {
        self.action.target(0, song, patterns, has_chain)
    }

    pub(crate) fn armed(&self) -> bool {
        self.armed.is_some()
    }
    pub(crate) fn disarm(&mut self) {
        self.armed = None;
    }
    pub(super) fn refresh(&mut self, ports: &[Port]) {
        for i in 0..2 {
            if self.links[i]
                .as_ref()
                .is_some_and(|l| !ports.iter().any(|p| p.id == l.id))
            {
                self.links[i] = None;
                self.monitors[i].reset("Disconnected");
                self.disarm();
            }
        }
    }
    pub(crate) fn poll(
        &mut self,
        ctx: &egui::Context,
        playing: bool,
        song: SongStatus,
        patterns: usize,
        has_chain: bool,
    ) -> Option<LaunchTarget> {
        let mut request = None;
        for i in 0..2 {
            let Some(link) = &mut self.links[i] else {
                continue;
            };
            ctx.request_repaint_after(Duration::from_millis(10));
            let mon = &mut self.monitors[i];
            let n = link.rx.slots();
            for _ in 0..n {
                let Ok((at, f)) = link.rx.pop() else { break };
                match mon.receive(i, at, f) {
                    Update::Reset if self.source == i => {
                        self.armed = None;
                        request = None;
                    }
                    Update::Burst
                        if self.source == i
                            && playing
                            && self.armed.is_some_and(|start| at > start)
                            && at.elapsed() < TIMEOUT
                            && request.is_none() =>
                    {
                        request = self.action.target(f.bits, song, patterns, has_chain);
                    }
                    _ => {}
                }
            }
            if link.lost.swap(false, Ordering::AcqRel)
                || mon.last.is_some_and(|(at, _)| at.elapsed() > TIMEOUT)
            {
                mon.reset("Input stalled or overrun");
                if i == self.source {
                    self.armed = None;
                    request = None;
                }
            }
        }
        request
    }
    pub(super) fn draw(&mut self, ui: &mut egui::Ui, ports: &[Port]) {
        ui.collapsing("ByteBus Observer", |ui| self.panel(ui, ports));
    }
    fn panel(&mut self, ui: &mut egui::Ui, ports: &[Port]) {
        for (i, role) in ROLES.iter().enumerate() {
            let selected = self.links[i].as_ref().map(|l| l.id.clone());
            let mut next = selected.clone();
            egui::ComboBox::from_id_salt(("observer", i))
                .selected_text(
                    ports
                        .iter()
                        .find(|p| Some(&p.id) == selected.as_ref())
                        .map_or_else(
                            || format!("{role} · Off"),
                            |p| format!("{role} · {}", p.name),
                        ),
                )
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut next, None, "Off");
                    for p in ports {
                        if !self.links[1 - i].as_ref().is_some_and(|l| l.id == p.id) {
                            ui.selectable_value(
                                &mut next,
                                Some(p.id.clone()),
                                format!("{} · {}", p.name, p.id),
                            );
                        }
                    }
                });
            if next != selected {
                self.disarm();
                self.links[i] = None;
                self.monitors[i] = Monitor::default();
                self.error = None;
                match next.map(Link::open).transpose() {
                    Ok(link) => self.links[i] = link,
                    Err(e) => self.error = Some(e),
                }
            }
            let m = &self.monitors[i];
            if let Some((_, f)) = m.last {
                ui.monospace(format!(
                    "{:X}  C{}  CV4 {:+.2} V  EOB {}",
                    f.bits & 15,
                    f.bits >> 4,
                    f.cv as f32 / 768.,
                    m.counts[0]
                ));
                let period = m
                    .interval
                    .map_or_else(|| "—".into(), |t| format!("{:.2} ms", t as f64 * 0.06));
                ui.small(format!(
                    "Clock {} · {} · Carry edges {}",
                    m.counts[1], period, m.counts[2]
                ));
            }
            if let Some(w) = m.warning {
                ui.colored_label(ui.visuals().warn_fg_color, w);
            }
        }
        if let Some(e) = &self.error {
            ui.label(e);
        }
        let before = (self.source, self.action);
        ui.horizontal(|ui| {
            ui.label("EOB source");
            ui.selectable_value(&mut self.source, 0, "LOW");
            ui.selectable_value(&mut self.source, 1, "HIGH");
        });
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.action, Action::Next, "Next pattern");
            ui.selectable_value(&mut self.action, Action::Bits, "Bits → pattern");
            ui.selectable_value(&mut self.action, Action::Restart, "Restart chain");
        });
        if before != (self.source, self.action) {
            self.disarm();
        }
        let m = &mut self.monitors[self.source];
        if self.armed.is_some() {
            if ui.button("Disarm EOB").clicked() {
                self.disarm();
            }
        } else if ui
            .add_enabled(
                m.last.is_some_and(|(at, _)| at.elapsed() < TIMEOUT),
                egui::Button::new("Arm EOB"),
            )
            .clicked()
        {
            m.warning = None;
            self.armed = Some(Instant::now());
        }
        ui.small("While playing, queue one launch at pattern end. Pattern launches leave the chain. Bits start at zero.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use leviathan_core::{EngineConfig, Pattern, SongPlayer};

    // Shared wire example. Clock, carry and EOB in the same scan.
    const EXAMPLE: [u8; 19] = [
        240, 125, 66, 66, 2, 0, 1, 0, 0, 24, 1, 0, 0, 21, 7, 0, 58, 13, 247,
    ];

    #[test]
    fn split_frames_realtime_and_corruption() {
        let mut d = Decoder::default();
        let mut seen = Vec::new();
        for i in 1..18 {
            let mut bad = EXAMPLE;
            bad[i] ^= 1;
            d.feed(&bad, |f| seen.push(f));
        }
        d.feed(&EXAMPLE[..10], |f| seen.push(f));
        d.feed(&EXAMPLE[..6], |f| seen.push(f));
        d.feed(&[248, 254], |f| seen.push(f));
        d.feed(&EXAMPLE[6..], |f| seen.push(f));
        assert_eq!(
            seen,
            [Frame {
                role: 0,
                seq: 1,
                ticks: 152,
                bits: 21,
                flags: 7,
                cv: -768
            }]
        );
    }

    fn rig() -> (Observer, rtrb::Producer<(Instant, Frame)>) {
        let (tx, rx) = RingBuffer::new(16);
        let mut obs = Observer::default();
        obs.links[0] = Some(Link {
            meter: Default::default(),
            id: String::new(),
            _connection: None,
            rx,
            lost: Arc::new(AtomicBool::new(false)),
        });
        (obs, tx)
    }
    fn submit(tx: &mut rtrb::Producer<(Instant, Frame)>, seq: u32, flags: u8) {
        tx.push((
            Instant::now(),
            Frame {
                seq,
                flags,
                ..decode(&EXAMPLE).unwrap()
            },
        ))
        .unwrap();
    }
    fn arm(o: &mut Observer) {
        o.armed = Some(Instant::now() - Duration::from_millis(1));
    }
    #[test]
    fn burst_queues_once_and_changes_at_boundary() {
        let (mut o, mut tx) = rig();
        let ctx = egui::Context::default();
        let mut player = SongPlayer::new(EngineConfig {
            sample_rate: 192.,
            bpm: 60.,
            ..EngineConfig::default()
        });
        let patterns = vec![
            Pattern {
                length: 1,
                ..Default::default()
            };
            2
        ];
        player.evaluator.playing = true;
        submit(&mut tx, 0, BEGIN);
        assert_eq!(o.poll(&ctx, true, player.status(), 2, false), None);
        arm(&mut o);
        let mut decoder = Decoder::default();
        for _ in 0..2 {
            decoder.feed(&EXAMPLE, |f| tx.push((Instant::now(), f)).unwrap());
        }
        let target = o.poll(&ctx, true, player.status(), 2, false).unwrap();
        assert_eq!(o.monitors[0].counts, [1, 1, 1]);
        let cue = crate::audio::AudioCommand::ObserverLaunch {
            from: player.status(),
            target,
        };
        player.evaluator.playing = false;
        cue.apply_transport(&mut player, &patterns);
        assert_eq!(player.status(), SongStatus::default());
        player.evaluator.playing = true;
        cue.apply_transport(&mut player, &patterns);
        let stale = crate::audio::AudioCommand::ObserverLaunch {
            from: SongStatus::default(),
            target: LaunchTarget::Pattern(0),
        };
        stale.apply_transport(&mut player, &patterns);
        assert_eq!(player.status().queued, Some(LaunchTarget::Pattern(1)));
        assert_eq!(player.status().pattern, 0);
        submit(&mut tx, 2, EOB);
        assert_eq!(o.poll(&ctx, true, player.status(), 2, false), None);
        for _ in 0..60 {
            player.step_sample(&patterns);
        }
        assert_eq!(player.status().pattern, 1);
        assert_eq!(player.status().queued, None);
    }

    #[test]
    fn only_selected_live_armed_edges_can_request_a_launch() {
        let (mut o, mut tx) = rig();
        let ctx = egui::Context::default();
        let poll = |o: &mut Observer, play| o.poll(&ctx, play, SongStatus::default(), 8, true);
        submit(&mut tx, 0, EOB);
        submit(&mut tx, 1, EOB);
        assert_eq!(poll(&mut o, true), None);
        arm(&mut o);
        submit(&mut tx, 2, EOB);
        assert_eq!(poll(&mut o, false), None);
        o.source = 1;
        submit(&mut tx, 3, EOB);
        assert_eq!(poll(&mut o, true), None);
        o.source = 0;
        o.action = Action::Bits;
        submit(&mut tx, 4, EOB);
        assert_eq!(poll(&mut o, true), Some(LaunchTarget::Pattern(5)));
        submit(&mut tx, 5, EOB);
        submit(&mut tx, 7, EOB);
        assert_eq!(poll(&mut o, true), None);
        assert!(o.armed.is_none());
        arm(&mut o);
        submit(&mut tx, 0, BEGIN);
        submit(&mut tx, 1, EOB);
        assert_eq!(poll(&mut o, true), None);
        assert!(o.armed.is_none());
        arm(&mut o);
        submit(&mut tx, 2, EOB);
        o.links[0]
            .as_ref()
            .unwrap()
            .lost
            .store(true, Ordering::Release);
        assert_eq!(poll(&mut o, true), None);
        assert!(o.armed.is_none());
        assert_eq!(
            Action::Bits.target(15, SongStatus::default(), 2, true),
            None
        );
        assert_eq!(
            Action::Restart.target(0, SongStatus::default(), 2, true),
            Some(LaunchTarget::Chain)
        );
        assert_eq!(
            Action::Restart.target(0, SongStatus::default(), 2, false),
            None
        );
    }

    #[test]
    fn wrap_timeout_overrun_and_wrong_role() {
        let mut m = Monitor::default();
        let now = Instant::now();
        let mut f = decode(&EXAMPLE).unwrap();
        f.seq = 0x1ffffe;
        m.receive(0, now, f);
        f.seq += 1;
        f.ticks = 0xffffffe;
        m.receive(0, now, f);
        f.seq = 0;
        f.ticks = 1;
        assert!(matches!(m.receive(0, now, f), Update::Burst));
        assert_eq!(m.interval, Some(3));
        f.seq = 1;
        assert!(matches!(m.receive(0, now + TIMEOUT * 2, f), Update::Reset));
        assert!(matches!(m.receive(1, now, f), Update::Reset));
        f.flags = OVERFLOW;
        assert!(matches!(m.receive(0, now, f), Update::Reset));
        assert!(m.last.is_none());
    }
}
