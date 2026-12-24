use leviathan_core::{CvFrame, EngineConfig, NUM_LANES};
use std::{
    net::UdpSocket,
    sync::{
        atomic::{AtomicU16, Ordering},
        Arc,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
type Event = (Instant, u8, usize, f32, f32, u64);
pub struct Lane {
    tx: rtrb::Producer<Event>,
    mask: Arc<AtomicU16>,
    active: u16,
    gates: Gates,
    epoch: u64,
    pub first_play: bool,
    start: Instant,
    frame: u64,
    rate: f64,
    count: u64,
    probe: bool,
    panic: bool,
    pub inputs: [[f32; 2]; NUM_LANES],
    delay: Vec<(CvFrame, bool)>,
    pos: usize,
}
impl Lane {
    pub fn new(rate: f64, block: u32) -> Option<Self> {
        let port = std::env::var("LEV_SC_PORT").ok()?.parse::<u16>().ok()?;
        let sock = UdpSocket::bind(("127.0.0.1", 0)).ok()?;
        sock.connect(("127.0.0.1", port)).ok()?;
        sock.set_nonblocking(true).ok()?;
        let (tx, mut rx) = rtrb::RingBuffer::<Event>::new(2048);
        let mask = Arc::new(AtomicU16::new(0));
        let m = mask.clone();
        std::thread::Builder::new()
            .name("sc-lanes".into())
            .spawn(move || {
                let mut last = Instant::now();
                let mut hello = last - Duration::from_secs(1);
                let mut buf = [0; 16];
                while !rx.is_abandoned() {
                    if hello.elapsed().as_millis() >= 50 {
                        let _ = sock.send(b"hello");
                        hello = Instant::now();
                    }
                    if let Ok(2) = sock.recv(&mut buf) {
                        last = Instant::now();
                        m.store(u16::from_be_bytes([buf[0], buf[1]]), Ordering::Release);
                    }
                    if last.elapsed().as_millis() > 500 {
                        m.store(0, Ordering::Release);
                    }
                    while let Ok((at, k, i, f, v, offset)) = rx.pop() {
                        let now = Instant::now();
                        let t = SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_secs_f64()
                            + at.saturating_duration_since(now).as_secs_f64()
                            - now.saturating_duration_since(at).as_secs_f64();
                        let _ = sock.send(format!("{k} {i} {f} {v} {t:.7} {offset}").as_bytes());
                    }
                    std::thread::sleep(Duration::from_micros(300));
                }
                let _ = sock.send(b"2 0 0 0 0 0");
            })
            .ok()?;
        let probe = std::env::var("PULSE_SINK").as_deref() == Ok("lev_sc_cal")
            && std::env::var_os("LEV_SC_PROBE").is_some();
        let frames = std::env::var("LEV_SC_ALIGN_FRAMES")
            .ok()
            .and_then(|x| x.parse::<usize>().ok())
            .unwrap_or(block as usize)
            .min(8192);
        Some(Self {
            tx,
            mask,
            active: 0,
            gates: Gates::default(),
            epoch: 0,
            first_play: true,
            start: Instant::now(),
            frame: 0,
            rate,
            count: 0,
            probe,
            panic: false,
            inputs: [[0.; 2]; NUM_LANES],
            delay: vec![(CvFrame::default(), false); frames],
            pos: 0,
        })
    }
    pub fn begin(&mut self, now: Instant) {
        self.start = now;
        self.frame = 0;
        self.active = self.mask.load(Ordering::Acquire);
    }
    pub fn event(&mut self, k: u8, i: usize, f: f32, v: f32) {
        let at = self.start + Duration::from_secs_f64(self.frame as f64 / self.rate);
        if self.tx.push((at, k, i, f, v, self.frame)).is_err() {
            self.panic = true;
        }
    }
    pub fn observe(&mut self, cv: &CvFrame, retrigger: bool, audible: u8, c: &EngineConfig) -> u8 {
        if self.panic || self.epoch != cv.transport_epoch {
            self.epoch = cv.transport_epoch;
            self.panic = false;
            self.event(2, 0, 0., 0.);
            self.gates = Gates::default();
        }
        // One transport stamp per block, sent before the block's notes.
        // A missing clock update can wait. Never evict a gate to send it.
        if self.frame == 0 && !self.probe && self.tx.slots() > 32 {
            let running = u8::from(cv.run_v > 2.5);
            self.event(
                5,
                running as usize,
                cv.beat as f32,
                (cv.sample_position as f64 / self.rate) as f32,
            );
        }
        let on = self.active as u8 & audible;
        let mut gates = self.gates;
        gates.step(cv, retrigger, on, c, |k, i, f, v| self.event(k, i, f, v));
        self.gates = gates;
        on & (self.active >> 8) as u8
    }
    pub fn project_changed(&mut self) {
        self.first_play = true;
        self.delay.fill((CvFrame::default(), false));
        self.gates = Gates::default();
        self.event(3, 0, 0., 0.);
    }
    pub fn enabled(&self) -> u8 {
        self.active as u8
    }
    pub fn align(&mut self, cv: CvFrame, retrigger: bool) -> (CvFrame, bool) {
        if self.delay.is_empty() {
            return (cv, retrigger);
        }
        let delayed = std::mem::replace(&mut self.delay[self.pos], (cv, retrigger));
        self.pos = (self.pos + 1) % self.delay.len();
        delayed
    }
    pub fn output(&mut self, mut pair: [f32; 2]) -> [f32; 2] {
        if self.probe {
            let pulse = |n: u64| n > self.rate as u64 && n % ((self.rate * 0.317) as u64) == 0;
            let emit = pulse(self.count);
            let reference = pulse(self.count.saturating_sub(self.delay.len() as u64));
            if emit {
                self.event(4, 0, 0., 0.);
            }
            pair = [if reference { 0.15 } else { 0. }, self.inputs[0][1]];
        }
        self.count += 1;
        self.frame += 1;
        pair
    }
}

#[cfg(debug_assertions)]
pub fn test_capture() -> Option<&'static (std::path::PathBuf, std::sync::atomic::AtomicBool)> {
    static TARGET: std::sync::OnceLock<
        Option<(std::path::PathBuf, std::sync::atomic::AtomicBool)>,
    > = std::sync::OnceLock::new();
    TARGET
        .get_or_init(|| {
            if std::env::var("LEV_SC_CAPTURE").as_deref() != Ok("1")
                || std::env::var("PULSE_SINK").as_deref() != Ok("lev_sc_cal")
            {
                return None;
            }
            let dir = std::env::var("PIPEWIRE_RUNTIME_DIR").ok()?;
            if !dir.starts_with("/tmp/tmp.") {
                return None;
            }
            Some((
                std::path::PathBuf::from(dir).join("lane6.pcm"),
                false.into(),
            ))
        })
        .as_ref()
}

#[derive(Default, Clone, Copy)]
pub(crate) struct Gates {
    held: u8,
    /// Pitch last sent for each held lane, so a tie can move it.
    pitch: [f32; NUM_LANES],
}
impl Gates {
    /// Emits 1 for a new note, 0 for its release and 6 for a new pitch on a tie.
    pub(crate) fn step(
        &mut self,
        cv: &CvFrame,
        retrigger: bool,
        on: u8,
        c: &EngineConfig,
        mut emit: impl FnMut(u8, usize, f32, f32),
    ) {
        if on | self.held != 0 {
            for i in 0..NUM_LANES {
                let bit = 1u8 << i;
                let gate = on & bit != 0 && cv.run_v > 2.5 && cv.gate_v[i] > 2.5;
                let held = self.held & bit != 0;
                let attack = gate && (!held || retrigger || cv.retrigger_mask & bit != 0);
                if held && (!gate || attack) {
                    emit(0, i, 0., 0.);
                    self.held &= !bit;
                }
                let tied = held && gate && !attack && cv.pitch_v[i] != self.pitch[i];
                if attack || tied {
                    self.pitch[i] = cv.pitch_v[i];
                    let hz = 440. * 2f32.powf(cv.pitch_v[i] + (c.pitch_zero as f32 - 69.) / 12.);
                    emit(if attack { 1 } else { 6 }, i, hz, (cv.velocity_v[i] / c.v_high).clamp(0., 1.));
                }
                if attack {
                    self.held |= bit;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ties_move_the_held_note_without_a_new_attack() {
        let c = EngineConfig::default();
        let mut gates = Gates::default();
        let mut sent = Vec::new();
        let mut cv = CvFrame { run_v: 10., ..Default::default() };
        // Attack, hold, tie up an octave, hold, release with a stray pitch.
        for (gate, pitch) in [(10., 0.), (10., 0.), (10., 1.), (10., 1.), (0., 2.), (0., 3.)] {
            cv.gate_v[2] = gate;
            cv.pitch_v[2] = pitch;
            gates.step(&cv, false, 4, &c, |k, i, f, _| sent.push((k, i, f)));
        }
        assert_eq!(sent.iter().map(|s| (s.0, s.1)).collect::<Vec<_>>(), [(1, 2), (6, 2), (0, 2)]);
        assert!((sent[1].2 / sent[0].2 - 2.).abs() < 1e-5);
    }
}
