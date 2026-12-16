//! Live MIDI device I/O. The audio callback only publishes fixed-size packets.
//! The UI retains this channel's owner until after the audio stream is stopped.

use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use leviathan_core::NUM_LANES;
use midir::{MidiOutput, MidiOutputConnection};
use rtrb::{Consumer, RingBuffer};

pub const QUEUE_CAPACITY: usize = 2048;
const COMMAND_CAPACITY: usize = 16;
const AUDIO_TIMEOUT: Duration = Duration::from_millis(500);
const MAX_LATENESS: Duration = Duration::from_millis(50);
const POLL_INTERVAL: Duration = Duration::from_millis(1);
const START_LEAD: Duration = Duration::from_millis(1);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Config {
    pub clock: bool,
    /// None is disabled; MIDI channels are zero-based internally.
    pub channels: [Option<u8>; NUM_LANES],
    pub offset_ms: i16,
}

impl Config {
    fn valid(self) -> bool {
        (-100..=100).contains(&self.offset_ms)
            && self.channels.iter().flatten().all(|&channel| channel < 16)
            && (self.clock || self.channels.iter().any(Option::is_some))
    }

    // Five bits per lane route, then the clock flag, then the eight-bit offset.
    const CLOCK_BIT: u32 = 5 * NUM_LANES as u32;
    const OFFSET_SHIFT: u32 = Self::CLOCK_BIT + 1;

    fn packed(self) -> u64 {
        let mut bits = u64::from(self.clock) << Self::CLOCK_BIT;
        for (lane, channel) in self.channels.iter().enumerate() {
            bits |= channel.map_or(0, |channel| u64::from(channel) + 1) << (5 * lane);
        }
        bits | (((self.offset_ms + 100) as u64) << Self::OFFSET_SHIFT)
    }

    fn unpack(bits: u64) -> Self {
        Self {
            clock: bits & (1 << Self::CLOCK_BIT) != 0,
            channels: std::array::from_fn(|lane| {
                let value = ((bits >> (5 * lane)) & 31) as u8;
                (1..=16).contains(&value).then(|| value - 1)
            }),
            offset_ms: ((bits >> Self::OFFSET_SHIFT) & 255) as i16 - 100,
        }
    }
}

const _: () = assert!(Config::OFFSET_SHIFT + 8 <= u64::BITS);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Fault {
    QueueOverflow = 1,
    AudioStalled,
    SenderStalled,
    ClockDiscontinuity,
    InvalidPosition,
    SendFailed,
    DeviceMissing,
    InvalidMessage,
    TransportRunning,
}

impl Fault {
    fn from_u8(value: u8) -> Option<Self> {
        match value {
            1 => Some(Self::QueueOverflow),
            2 => Some(Self::AudioStalled),
            3 => Some(Self::SenderStalled),
            4 => Some(Self::ClockDiscontinuity),
            5 => Some(Self::InvalidPosition),
            6 => Some(Self::SendFailed),
            7 => Some(Self::DeviceMissing),
            8 => Some(Self::InvalidMessage),
            9 => Some(Self::TransportRunning),
            _ => None,
        }
    }
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::QueueOverflow => "MIDI queue filled; output stopped. Enable output to retry.",
            Self::AudioStalled => "Audio callbacks stopped; MIDI output stopped.",
            Self::SenderStalled => "MIDI delivery fell behind; output stopped instead of replaying late events.",
            Self::ClockDiscontinuity => "MIDI clock position changed unexpectedly; output stopped.",
            Self::InvalidPosition => "Position exceeds MIDI Song Position range. Reset transport before enabling clock output.",
            Self::SendFailed => "MIDI device could not accept a message; reconnect the output.",
            Self::DeviceMissing => "MIDI output device disappeared; reconnect the output.",
            Self::InvalidMessage => "Invalid MIDI output message; output stopped.",
            Self::TransportRunning => "Pause transport before enabling MIDI output.",
        })
    }
}

#[derive(Clone, Debug)]
pub struct Port {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub(crate) meter: Option<Arc<crate::midi::activity::Meter>>,
    pub ports: Vec<Port>,
    pub connected: Option<String>,
    pub armed: bool,
    pub busy: bool,
    pub error: Option<String>,
    pub fault: Option<Fault>,
    pub sent: u64,
    pub late: u64,
    pub max_lateness_us: u64,
}

struct Shared {
    origin: Instant,
    generation: AtomicU64,
    config: AtomicU64,
    armed: AtomicBool,
    connected: AtomicBool,
    pending_commands: AtomicU64,
    fault: AtomicU8,
    panic: AtomicBool,
    shutdown: AtomicBool,
    heartbeat_ns: AtomicU64,
    armed_ns: AtomicU64,
    sent: AtomicU64,
    late: AtomicU64,
    max_lateness_us: AtomicU64,
    status: Mutex<Status>,
}

impl Shared {
    fn new() -> Self {
        Self {
            origin: Instant::now(),
            generation: AtomicU64::new(0),
            config: AtomicU64::new(Config::default().packed()),
            armed: AtomicBool::new(false),
            connected: AtomicBool::new(false),
            pending_commands: AtomicU64::new(0),
            fault: AtomicU8::new(0),
            panic: AtomicBool::new(false),
            shutdown: AtomicBool::new(false),
            heartbeat_ns: AtomicU64::new(0),
            armed_ns: AtomicU64::new(0),
            sent: AtomicU64::new(0),
            late: AtomicU64::new(0),
            max_lateness_us: AtomicU64::new(0),
            status: Mutex::new(Status::default()),
        }
    }

    fn nanos(&self, now: Instant) -> u64 {
        now.saturating_duration_since(self.origin).as_nanos().min(u64::MAX as u128) as u64
    }

    fn disarm(&self) {
        self.armed.store(false, Ordering::Release);
        self.generation.fetch_add(1, Ordering::AcqRel);
    }

    fn fail(&self, fault: Fault) {
        let _ = self.fault.compare_exchange(0, fault as u8, Ordering::AcqRel, Ordering::Acquire);
        self.panic.store(true, Ordering::Release);
        self.disarm();
    }

    fn audio_expired(&self, now: Instant) -> bool {
        let heartbeat = self.heartbeat_ns.load(Ordering::Acquire);
        let armed = self.armed_ns.load(Ordering::Acquire);
        self.nanos(now).saturating_sub(heartbeat.max(armed)) > AUDIO_TIMEOUT.as_nanos() as u64
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Snapshot {
    pub generation: u64,
    pub config: Option<Config>,
}

#[derive(Clone, Copy, Debug)]
struct Packet {
    generation: u64,
    at: Instant,
    bytes: [u8; 3],
    len: u8,
}

impl Packet {
    fn message(&self) -> &[u8] { &self.bytes[..usize::from(self.len)] }
}

pub struct Producer {
    queue: rtrb::Producer<Packet>,
    shared: Arc<Shared>,
    advance: Duration,
}

impl Producer {
    pub fn snapshot(&self) -> Snapshot {
        let generation = self.shared.generation.load(Ordering::Acquire);
        let armed = self.shared.armed.load(Ordering::Acquire);
        let config = Config::unpack(self.shared.config.load(Ordering::Acquire));
        let stable = generation == self.shared.generation.load(Ordering::Acquire);
        Snapshot { generation, config: (armed && stable).then_some(config) }
    }

    /// Called every audio block, including paused blocks with no MIDI events.
    fn heartbeat(&self, now: Instant) {
        self.shared.heartbeat_ns.store(self.shared.nanos(now), Ordering::Release);
    }

    /// A requested advance cannot precede the buffer becoming available. Cap
    /// it once per block so event spacing within that block is preserved.
    pub fn begin_block(&mut self, now: Instant, playback_at: Option<Instant>) {
        self.heartbeat(now);
        self.advance = playback_at.map_or(Duration::ZERO, |at| at.saturating_duration_since(now));
    }

    pub fn invalidate(&mut self) -> u64 {
        self.shared.generation.fetch_add(1, Ordering::AcqRel).wrapping_add(1)
    }

    pub fn disarm(&mut self) { self.shared.disarm(); }

    pub fn fault(&mut self, fault: Fault) { self.shared.fail(fault); }

    /// No allocation, locks, device calls, sleeping, or ownership transfers.
    pub fn send(&mut self, generation: u64, at: Instant, bytes: &[u8]) -> bool {
        let snapshot = self.snapshot();
        let Some(config) = snapshot.config.filter(|_| snapshot.generation == generation) else {
            return false;
        };
        if !valid_message(bytes) {
            self.shared.fail(Fault::InvalidMessage);
            return false;
        }
        let offset = Duration::from_millis(u64::from(config.offset_ms.unsigned_abs()));
        let at = if config.offset_ms >= 0 { at.checked_add(offset) } else { at.checked_sub(offset.min(self.advance)) }
            .unwrap_or(at);
        let mut packet = Packet { generation, at, bytes: [0; 3], len: bytes.len() as u8 };
        packet.bytes[..bytes.len()].copy_from_slice(bytes);
        if self.queue.is_abandoned() || self.queue.push(packet).is_err() {
            self.shared.fail(Fault::QueueOverflow);
            false
        } else {
            true
        }
    }
}

fn valid_message(bytes: &[u8]) -> bool {
    matches!(bytes,
        [0xf8 | 0xfa | 0xfb | 0xfc]
        | [0x80..=0xbf, 0..=127, 0..=127]
        | [0xf2, 0..=127, 0..=127])
}

enum Command { Refresh, Connect(String), Disconnect }

pub struct Controller {
    shared: Arc<Shared>,
    idle: Option<Consumer<Packet>>,
    commands: Option<mpsc::SyncSender<Command>>,
    worker: Option<JoinHandle<()>>,
    cached: Status,
}

impl Controller {
    /// Construction is headless-safe. Device access starts only on explicit Refresh/Connect.
    pub fn new() -> (Self, Producer) {
        let shared = Arc::new(Shared::new());
        let (queue, consumer) = RingBuffer::new(QUEUE_CAPACITY);
        let producer = Producer { queue, shared: Arc::clone(&shared), advance: Duration::ZERO };
        (Self { shared, idle: Some(consumer), commands: None, worker: None, cached: Status::default() }, producer)
    }

    fn error(&mut self, error: String) {
        if let Ok(mut status) = self.shared.status.lock() { status.error = Some(error); }
    }

    fn request(&mut self, command: Command) {
        if self.commands.is_none() {
            let Some(queue) = self.idle.take() else {
                self.error("MIDI output worker is unavailable. Restart the application to retry.".into());
                return;
            };
            let shared = Arc::clone(&self.shared);
            let (tx, rx) = mpsc::sync_channel(COMMAND_CAPACITY);
            match thread::Builder::new().name("leviathan-midi-output".into()).spawn(move || run(queue, rx, shared)) {
                Ok(worker) => { self.commands = Some(tx); self.worker = Some(worker); }
                Err(error) => { self.error(format!("Could not start MIDI output: {error}")); return; }
            }
        }
        self.shared.pending_commands.fetch_add(1, Ordering::AcqRel);
        if self.commands.as_ref().is_some_and(|tx| tx.try_send(command).is_err()) {
            self.shared.pending_commands.fetch_sub(1, Ordering::AcqRel);
            self.error("MIDI output is busy. Try the device action again.".into());
        }
    }

    pub fn refresh(&mut self) {
        if self.shared.armed.load(Ordering::Acquire) {
            self.error("Disable MIDI output before refreshing devices.".into());
        } else { self.request(Command::Refresh); }
    }

    pub fn connect(&mut self, id: String) {
        self.disarm();
        self.shared.connected.store(false, Ordering::Release);
        self.request(Command::Connect(id));
    }

    pub fn disconnect(&mut self) {
        self.disarm();
        self.shared.connected.store(false, Ordering::Release);
        self.request(Command::Disconnect);
    }

    pub fn arm(&mut self, config: Config) -> Result<(), String> {
        if self.shared.pending_commands.load(Ordering::Acquire) != 0 {
            return Err("Wait for the MIDI device action to finish before enabling output.".into());
        }
        if !self.shared.connected.load(Ordering::Acquire) {
            return Err("Select and connect a MIDI output first.".into());
        }
        if !config.valid() {
            return Err("Enable clock output or a lane with a channel from 1 to 16; offset must be within ±100 ms.".into());
        }
        self.shared.disarm();
        self.shared.config.store(config.packed(), Ordering::Release);
        self.shared.fault.store(0, Ordering::Release);
        self.shared.armed_ns.store(self.shared.nanos(Instant::now()), Ordering::Release);
        self.shared.generation.fetch_add(1, Ordering::AcqRel);
        self.shared.armed.store(true, Ordering::Release);
        if let Ok(mut status) = self.shared.status.lock() { status.error = None; }
        Ok(())
    }

    pub fn disarm(&mut self) { self.shared.disarm(); }

    pub fn panic(&mut self) {
        self.shared.panic.store(true, Ordering::Release);
        self.shared.disarm();
    }

    pub fn status(&mut self) -> Status {
        if let Ok(status) = self.shared.status.try_lock() { self.cached = status.clone(); }
        self.cached.armed = self.shared.armed.load(Ordering::Acquire);
        self.cached.busy = self.shared.pending_commands.load(Ordering::Acquire) != 0;
        if !self.shared.connected.load(Ordering::Acquire) { self.cached.connected = None; }
        self.cached.fault = Fault::from_u8(self.shared.fault.load(Ordering::Acquire));
        self.cached.sent = self.shared.sent.load(Ordering::Relaxed);
        self.cached.late = self.shared.late.load(Ordering::Relaxed);
        self.cached.max_lateness_us = self.shared.max_lateness_us.load(Ordering::Relaxed);
        self.cached.clone()
    }

    /// Called after dropping the audio stream. Cleanup and backend close stay on the worker.
    pub fn shutdown(&mut self) {
        self.shared.disarm();
        self.shared.panic.store(true, Ordering::Release);
        self.shared.shutdown.store(true, Ordering::Release);
        self.commands = None;
        if let Some(worker) = self.worker.take() { let _ = worker.join(); }
    }

    #[cfg(test)]
    pub fn test_connect(&mut self) {
        self.shared.connected.store(true, Ordering::Release);
        let mut status = self.shared.status.lock().unwrap();
        status.ports = vec![Port { id: "test".into(), name: "Test output".into() }];
        status.connected = Some("test".into());
    }

    #[cfg(test)]
    pub fn drain_for_test(&mut self) -> Vec<TestPacket> {
        let Some(queue) = &mut self.idle else { return Vec::new(); };
        std::iter::from_fn(|| queue.pop().ok()).map(|packet| TestPacket {
            at: packet.at, generation: packet.generation, bytes: packet.message().to_vec(),
        }).collect()
    }
}

impl Drop for Controller { fn drop(&mut self) { self.shutdown(); } }

#[cfg(test)]
#[derive(Debug)]
pub struct TestPacket { pub at: Instant, pub generation: u64, pub bytes: Vec<u8> }

trait Sink { fn send(&mut self, bytes: &[u8]) -> Result<(), String>; }

impl Sink for MidiOutputConnection {
    fn send(&mut self, bytes: &[u8]) -> Result<(), String> {
        MidiOutputConnection::send(self, bytes).map_err(|error| error.to_string())
    }
}

// Count at the backend boundary, including cleanup and panic writes.
struct Monitored<S> {
    sink: S,
    meter: Arc<crate::midi::activity::Meter>,
}

impl<S: Sink> Sink for Monitored<S> {
    fn send(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.meter.sent(bytes, self.sink.send(bytes))
    }
}

struct Dispatch<S: Sink> {
    sink: S,
    notes: [[u8; 128]; 16],
    used_channels: u16,
    clock_started: bool,
    first_clock_at: Option<Instant>,
    last_clock_due: Option<Instant>,
    last_clock_sent: Option<Instant>,
}

impl<S: Sink> Dispatch<S> {
    fn new(sink: S) -> Self {
        Self { sink, notes: [[0; 128]; 16], used_channels: 0, clock_started: false,
            first_clock_at: None, last_clock_due: None, last_clock_sent: None }
    }

    fn deadline(&self, packet: &Packet) -> Instant {
        if packet.bytes[0] == 0xf8 {
            self.first_clock_at.map_or(packet.at, |at| at.max(packet.at))
        } else { packet.at }
    }

    fn stale(&self, packet: &Packet, now: Instant) -> bool {
        let late = now.saturating_duration_since(self.deadline(packet));
        let allowance = if packet.bytes[0] == 0xf8 {
            self.last_clock_due.and_then(|at| packet.at.checked_duration_since(at))
                .unwrap_or(MAX_LATENESS).min(MAX_LATENESS)
        } else { MAX_LATENESS };
        late >= allowance
            || (packet.bytes[0] == 0xf8 && self.last_clock_sent.is_some_and(|at| {
                now.saturating_duration_since(at) < Duration::from_millis(1)
            }))
    }

    fn send(&mut self, packet: &Packet, clock: impl FnOnce() -> Instant) -> Result<(), String> {
        self.sink.send(packet.message())?;
        // A backend may block before accepting the bytes. Measure lead and
        // spacing from completion, so a slow send cannot create a clock burst.
        let now = clock();
        match packet.message() {
            [status @ 0x90..=0x9f, note, velocity] if *velocity > 0 => {
                let channel = usize::from(status & 15);
                self.used_channels |= 1 << channel;
                self.notes[channel][usize::from(*note)] = self.notes[channel][usize::from(*note)].saturating_add(1);
            }
            [status @ 0x80..=0x9f, note, _] => {
                let channel = usize::from(status & 15);
                self.notes[channel][usize::from(*note)] = self.notes[channel][usize::from(*note)].saturating_sub(1);
            }
            [0xfa | 0xfb] => {
                self.clock_started = true;
                self.first_clock_at = now.checked_add(START_LEAD);
                self.last_clock_due = None;
                self.last_clock_sent = None;
            }
            [0xfc] => { self.clock_started = false; self.first_clock_at = None; }
            [0xf8] => {
                self.first_clock_at = None;
                self.last_clock_due = Some(packet.at);
                self.last_clock_sent = Some(now);
            }
            _ => {}
        }
        Ok(())
    }

    fn cleanup(&mut self, panic: bool) -> Result<(), String> {
        // A failed message must not prevent attempts to release other notes.
        // There is no hardware acknowledgement; failures remain best effort.
        let sink = &mut self.sink;
        let mut first_error = None;
        let mut send = |bytes: &[u8]| match sink.send(bytes) {
            Ok(()) => true,
            Err(error) => {
                if first_error.is_none() { first_error = Some(error); }
                false
            }
        };
        if self.clock_started {
            if send(&[0xfc]) { self.clock_started = false; }
        }
        for channel in 0..16 {
            let status = channel as u8;
            if panic && self.used_channels & (1 << channel) != 0 {
                send(&[0xb0 | status, 64, 0]);
            }
            for note in 0..128 {
                for _ in 0..self.notes[channel][note] {
                    if send(&[0x80 | status, note as u8, 0]) {
                        self.notes[channel][note] -= 1;
                    }
                }
            }
            if panic && self.used_channels & (1 << channel) != 0 {
                send(&[0xb0 | status, 123, 0]);
                send(&[0xb0 | status, 120, 0]);
            }
        }
        self.first_clock_at = None;
        self.last_clock_due = None;
        self.last_clock_sent = None;
        first_error.map_or(Ok(()), Err)
    }
}

fn ports(output: &MidiOutput) -> Vec<Port> {
    output.ports().into_iter().filter_map(|port| {
        output.port_name(&port).ok().map(|name| Port { id: port.id(), name })
    }).collect()
}

fn set_error(shared: &Shared, error: String) {
    if let Ok(mut status) = shared.status.lock() { status.error = Some(error); }
}

fn check_audio_liveness(shared: &Shared, now: Instant) {
    if shared.armed.load(Ordering::Acquire) && shared.audio_expired(now) {
        shared.fail(Fault::AudioStalled);
    }
}

fn next_current(queue: &mut Consumer<Packet>, pending: &mut Option<Packet>, generation: u64, shared: &Shared) {
    for _ in 0..QUEUE_CAPACITY {
        if pending.is_none() { *pending = queue.pop().ok(); }
        // A newer epoch can arrive while a backend cleanup is in flight, or
        // while this queue is being drained. Leave its first packet pending
        // until the sender has acknowledged that epoch; it is not stale work.
        if shared.generation.load(Ordering::Acquire) != generation { return; }
        // Arm publication stores the final epoch before setting armed=true.
        // A packet acquired after that publication must use its current state.
        let armed = shared.armed.load(Ordering::Acquire);
        match *pending {
            Some(packet) if !armed || packet.generation != generation => { *pending = None; }
            _ => break,
        }
    }
}

/// One sender iteration, also exercised with a deterministic clock and sink.
/// A zero wait means there may be another message at the same deadline.
fn deliver<S: Sink>(
    queue: &mut Consumer<Packet>,
    dispatch: &mut Option<Dispatch<S>>,
    pending: &mut Option<Packet>,
    generation: &mut u64,
    shared: &Shared,
    clock: impl Fn() -> Instant,
) -> Duration {
    check_audio_liveness(shared, clock());
    let current = shared.generation.load(Ordering::Acquire);
    let panic = shared.panic.swap(false, Ordering::AcqRel);
    if current != *generation || panic {
        if let Some(output) = dispatch {
            if let Err(error) = output.cleanup(panic) {
                set_error(shared, error);
                shared.fail(Fault::SendFailed);
                shared.connected.store(false, Ordering::Release);
                *dispatch = None;
            }
        }
        *generation = current;
    }
    next_current(queue, pending, *generation, shared);
    if shared.generation.load(Ordering::Acquire) != *generation {
        return Duration::ZERO;
    }
    let mut wait = POLL_INTERVAL;
    if let (Some(output), Some(packet)) = (dispatch.as_mut(), *pending) {
        // Cleanup may itself call a slow backend. Recheck time afterwards.
        let now = clock();
        let due = output.deadline(&packet);
        if now < due { wait = wait.min(due.duration_since(now)); }
        else if packet.generation != shared.generation.load(Ordering::Acquire)
            || !shared.armed.load(Ordering::Acquire) {
            *pending = None;
        } else if output.stale(&packet, now) {
            shared.fail(Fault::SenderStalled);
            *pending = None;
        } else {
            let late = now.saturating_duration_since(packet.at).as_micros().min(u64::MAX as u128) as u64;
            shared.max_lateness_us.fetch_max(late, Ordering::Relaxed);
            if late > 1_000 { shared.late.fetch_add(1, Ordering::Relaxed); }
            match output.send(&packet, &clock) {
                Ok(()) => { shared.sent.fetch_add(1, Ordering::Relaxed); }
                Err(error) => {
                    set_error(shared, error);
                    shared.fail(Fault::SendFailed);
                    // A disconnected device cannot acknowledge cleanup.
                    let _ = output.cleanup(true);
                    shared.connected.store(false, Ordering::Release);
                    if let Ok(mut status) = shared.status.lock() { status.connected = None; }
                    *dispatch = None;
                }
            }
            *pending = None;
            return Duration::ZERO;
        }
    }
    wait
}

fn run(mut queue: Consumer<Packet>, commands: mpsc::Receiver<Command>, shared: Arc<Shared>) {
    let mut dispatch: Option<Dispatch<Monitored<MidiOutputConnection>>> = None;
    let mut pending: Option<Packet> = None;
    let mut generation = shared.generation.load(Ordering::Acquire);
    loop {
        if shared.shutdown.load(Ordering::Acquire) { break; }
        for _ in 0..COMMAND_CAPACITY {
            let Ok(command) = commands.try_recv() else { break; };
            match command {
                Command::Disconnect => {
                    if let Some(mut old) = dispatch.take() {
                        if let Err(error) = old.cleanup(false) { set_error(&shared, error); }
                    }
                    pending = None;
                    shared.connected.store(false, Ordering::Release);
                    if let Ok(mut status) = shared.status.lock() { status.connected = None; }
                }
                Command::Connect(id) => {
                    if let Some(mut old) = dispatch.take() {
                        if let Err(error) = old.cleanup(false) { set_error(&shared, error); }
                    }
                    pending = None;
                    let result = MidiOutput::new("Leviathan output").map_err(|error| error.to_string())
                        .and_then(|output| {
                            let available = ports(&output);
                            if let Ok(mut status) = shared.status.lock() { status.ports = available; }
                            let port = output.find_port_by_id(&id).ok_or_else(|| "MIDI output disappeared. Refresh the device list.".to_string())?;
                            output.connect(&port, "Leviathan output").map_err(|error| error.to_string())
                        });
                    match result {
                        Ok(connection) => {
                            let meter = Arc::new(crate::midi::activity::Meter::default());
                            dispatch = Some(Dispatch::new(Monitored { sink: connection, meter: meter.clone() }));
                            if let Ok(mut status) = shared.status.lock() {
                                status.meter = Some(meter);
                                status.connected = Some(id); status.error = None;
                            }
                            shared.fault.store(0, Ordering::Release);
                            shared.connected.store(true, Ordering::Release);
                        }
                        Err(error) => {
                            shared.connected.store(false, Ordering::Release);
                            if let Ok(mut status) = shared.status.lock() { status.connected = None; status.error = Some(error); }
                        }
                    }
                }
                Command::Refresh => {
                    let result = MidiOutput::new("Leviathan output scan")
                        .map(|output| ports(&output)).map_err(|error| error.to_string());
                    match result {
                        Ok(available) => {
                            let missing = if let Ok(mut status) = shared.status.lock() {
                                let missing = status.connected.as_ref().is_some_and(|id| !available.iter().any(|port| &port.id == id));
                                status.ports = available; status.error = None;
                                if missing { status.connected = None; }
                                missing
                            } else { false };
                            if missing {
                                shared.fail(Fault::DeviceMissing);
                                shared.connected.store(false, Ordering::Release);
                                if let Some(mut old) = dispatch.take() { let _ = old.cleanup(true); }
                                pending = None;
                            }
                        }
                        Err(error) => set_error(&shared, error),
                    }
                }
            }
            shared.pending_commands.fetch_sub(1, Ordering::AcqRel);
        }
        if shared.shutdown.load(Ordering::Acquire) { break; }
        let wait = deliver(&mut queue, &mut dispatch, &mut pending, &mut generation, &shared, Instant::now);
        if !wait.is_zero() { thread::sleep(wait); }
    }
    if let Some(mut output) = dispatch { let _ = output.cleanup(true); }
    shared.connected.store(false, Ordering::Release);
    shared.armed.store(false, Ordering::Release);
}

#[cfg(test)]
#[path = "midi_output_tests.rs"]
mod tests;
