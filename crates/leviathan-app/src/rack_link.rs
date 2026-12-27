//! Sample-accurate link to the Leviathan module in VCV Rack (`rack/`).
//!
//! The module creates a small file in the user's runtime folder and both
//! programs map it. Each side writes one frame per audio sample into its own
//! ring and reads the other's a few milliseconds behind, so notes, clocks, bus
//! words and audio stay on the sample they belong to. The audio thread only
//! uses atomics: the UI thread finds the file, maps it and lets go of it.
//! `rack/docs/LINK_FORMAT.md` describes the layout.
#![cfg_attr(target_os = "android", allow(dead_code))]

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::{Acquire, Relaxed, Release}};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui;
use leviathan_core::control::{ControlAction, ControlFrame, ControlTarget, ControlValue};
use leviathan_core::{CvFrame, NUM_LANES};
use leviathan_dsp::{control, MixTaps};

use crate::patch_host::MAX_LATENCY;

const MAGIC: u32 = u32::from_le_bytes(*b"LVRK");
const VERSION: u32 = 2;
/// Ring lengths in frames, and 32-bit words per frame.
const OUT_FRAMES: usize = 8192;
const OUT_WORDS: usize = 44;
const RETURN_FRAMES: usize = 8192;
const RETURN_WORDS: usize = 8 + CV_INPUTS;

// Header words.
const H_MAGIC: usize = 0;
const H_VERSION: usize = 1;
const H_SESSION: usize = 4;
const H_RATE: usize = 5;
const H_BLOCK: usize = 6;
const H_RACK_RATE: usize = 9;
const H_RACK_BLOCK: usize = 10;
const H_PLAY: usize = 11;
const H_RESET: usize = 12;
const H_OPTIONS: usize = 13;
const H_OWN_DELAY: usize = 14;
const OUT_WRITE: usize = 32;
const RETURN_WRITE: usize = 48;
const OUT_RING: usize = 64;
const RETURN_RING: usize = OUT_RING + OUT_FRAMES * OUT_WORDS;
/// The words of an output frame that belong to the score rather than the audio.
const SCORE: usize = 18;
const SCORE_WORDS: usize = 26;
/// Room for the longest wait of Leviathan's own output: 250 ms at 384 kHz.
const OWN_FRAMES: usize = 96_000;
/// Samples to cross over to a new wait, so moving it doesn't click.
const OWN_FADE: u32 = 512;
const TOTAL_WORDS: usize = RETURN_RING + RETURN_FRAMES * RETURN_WORDS;

pub const CV_INPUTS: usize = 4;

/// The mapped file. Every access goes through an atomic, because the other
/// program can write at any moment.
pub struct Shared {
    words: *const AtomicU32,
    /// This program's own hold on the link; another's makes the session differ.
    session: AtomicU32,
    /// Score frames waiting for audio that plugins delay. Not shared: only the
    /// audio thread uses it, and it lives here so that thread never allocates.
    delayed: Box<[AtomicU32]>,
    /// Leviathan's own output while it waits, one stereo pair per entry. Not shared.
    own: Box<[AtomicU64]>,
    #[cfg(not(target_os = "android"))]
    _map: memmap2::MmapMut,
    #[cfg(target_os = "android")]
    _map: Box<[AtomicU64]>,
}

// SAFETY: `words` points into `_map`, which lives as long as the struct and is
// only reached through atomics.
unsafe impl Send for Shared {}
unsafe impl Sync for Shared {}

impl Shared {
    #[inline]
    fn word(&self, index: usize) -> &AtomicU32 {
        assert!(index < TOTAL_WORDS);
        // SAFETY: in bounds, aligned to the page start plus a multiple of four.
        unsafe { &*self.words.add(index) }
    }

    /// A 64-bit ring position at an even word index.
    #[inline]
    fn position(&self, index: usize) -> &AtomicU64 {
        assert!(index % 2 == 0 && index + 1 < TOTAL_WORDS);
        // SAFETY: in bounds and eight-byte aligned; these words are only ever
        // used as one 64-bit value.
        unsafe { &*self.words.add(index).cast::<AtomicU64>() }
    }

    #[cfg(not(target_os = "android"))]
    fn open(path: &std::path::Path) -> Option<Self> {
        let file = std::fs::OpenOptions::new().read(true).write(true).open(path).ok()?;
        if file.metadata().ok()?.len() != (TOTAL_WORDS * 4) as u64 {
            return None;
        }
        // SAFETY: neither program shortens the file, and all access is atomic.
        let map = unsafe { memmap2::MmapMut::map_mut(&file) }.ok()?;
        let shared = Self {
            words: map.as_ptr().cast(),
            session: AtomicU32::new(0),
            delayed: (0..MAX_LATENCY * SCORE_WORDS).map(|_| AtomicU32::new(0)).collect(),
            own: (0..OWN_FRAMES).map(|_| AtomicU64::new(0)).collect(),
            _map: map,
        };
        (shared.word(H_MAGIC).load(Acquire) == MAGIC
            && shared.word(H_VERSION).load(Relaxed) == VERSION)
            .then_some(shared)
    }

    #[cfg(target_os = "android")]
    fn open(_: &std::path::Path) -> Option<Self> {
        None
    }
}

/// Reads one ring a steady distance behind its writer.
///
/// At equal sample rates it steps whole frames, so audio and CV arrive
/// unchanged. If the two audio devices drift apart it bends its speed by 0.1 %
/// for as long as it takes to recover the distance, then steps whole frames again.
struct Follower {
    position: u64,
    fraction: f64,
    live: bool,
    waiting: bool,
    stalled: u32,
    last_write: u64,
    target: u32,
    reference: Option<f64>,
    sum: f64,
    count: u32,
    correction: f64,
}

const FIRST_TARGET: u32 = 1024;
const LARGEST_TARGET: u32 = 4096;
const BEND: f64 = 0.001;

impl Default for Follower {
    fn default() -> Self {
        Self {
            position: 0, fraction: 0.0, live: false, waiting: true, stalled: u32::MAX,
            last_write: 0, target: FIRST_TARGET, reference: None, sum: 0.0, count: 0, correction: 0.0,
        }
    }
}

impl Follower {
    /// Moves one sample on. False means there is nothing new to play.
    fn step(&mut self, write: u64, ring: usize, ratio: f64, rate: u32, block: u32) -> bool {
        if write == self.last_write {
            self.stalled = self.stalled.saturating_add(1);
        } else {
            if self.stalled > rate / 4 {
                // A new or returning writer: start again behind it.
                *self = Self { target: self.target, ..Self::default() };
                self.position = write;
            }
            self.stalled = 0;
            self.last_write = write;
        }
        self.live = self.stalled <= rate / 4;
        if !self.live {
            return false;
        }
        let ahead = write.wrapping_sub(self.position);
        if ahead > (ring - ring / 8) as u64 {
            // Too far behind (or the count went backwards): skip to the target.
            self.position = write.saturating_sub(u64::from(self.target));
            self.fraction = 0.0;
            self.settle();
            self.reference = None;
            self.waiting = false;
            return write > self.position + 4;
        }
        if self.waiting {
            if ahead < u64::from(self.target) {
                return false;
            }
            self.waiting = false;
            self.reference = None;
            self.settle();
        } else if (ahead as f64) < 4.0 + ratio.ceil() {
            // Ran dry: wait for a longer cushion, without losing a frame.
            self.waiting = true;
            self.target = (self.target + self.target / 2).min(LARGEST_TARGET);
            return false;
        }

        let bend = self.correction.signum() * BEND * ratio;
        let advance = if self.correction == 0.0 { ratio } else { ratio + bend };
        self.fraction += advance;
        let whole = self.fraction.floor();
        self.position += whole as u64;
        self.fraction -= whole;
        if self.correction != 0.0 {
            self.correction -= bend;
            // Finish on a whole frame at equal rates, so audio passes unchanged again.
            let done = self.correction * bend <= 0.0;
            if done && (ratio != 1.0 || self.fraction < BEND || self.fraction > 1.0 - BEND) {
                if ratio == 1.0 {
                    if self.fraction > 0.5 { self.position += 1; }
                    self.fraction = 0.0;
                }
                self.settle();
            } else if done {
                self.correction = bend * 0.5;
            }
            return true;
        }

        self.sum += ahead as f64;
        self.count += 1;
        if self.count >= rate {
            let mean = self.sum / f64::from(self.count);
            let reference = *self.reference.get_or_insert(mean);
            if (mean - reference).abs() > f64::from(block.max(96)) {
                self.correction = mean - reference;
            }
            self.sum = 0.0;
            self.count = 0;
        }
        true
    }

    fn settle(&mut self) {
        self.correction = 0.0;
        self.sum = 0.0;
        self.count = 0;
    }
}

/// Four-point interpolation; returns `b` itself at fraction zero.
#[inline]
fn interpolate([a, b, c, d]: [f32; 4], t: f32) -> f32 {
    if t == 0.0 {
        return b;
    }
    let slope = 0.5 * (c - a);
    let bend = a - 2.5 * b + 2.0 * c - 0.5 * d;
    let curve = 0.5 * (d - a) + 1.5 * (b - c);
    ((curve * t + bend) * t + slope) * t + b
}

/// What the Rack module sends on one sample.
#[derive(Clone, Copy, Default)]
pub struct Input {
    pub audio: [f32; 2],
    pub lane: Option<usize>,
    pub muted: u8,
    pub fill: bool,
    pub voice_word: Option<u8>,
    controls: [Option<(ControlTarget, f32)>; CV_INPUTS],
}

impl Input {
    /// Adds patched CVs to controls the score isn't already moving.
    pub fn apply(&self, frame: &mut ControlFrame) {
        for (target, offset) in self.controls.iter().flatten() {
            if frame.values.iter().any(|value| value.target == *target && !value.is_identity()) {
                continue;
            }
            if let Some(slot) = frame.values.iter_mut().find(|value| value.is_identity()) {
                *slot = ControlValue {
                    target: *target, base_mix: 0.0, offset: *offset, action: ControlAction::None,
                };
            }
        }
    }
}

/// The audio thread's end. It owns no heap memory besides the shared mapping,
/// which the UI thread also holds.
#[derive(Default)]
pub struct Port {
    shared: Option<Arc<Shared>>,
    write: u64,
    rate: u32,
    ratio: f64,
    rack_block: u32,
    follower: Follower,
    quiet: bool,
    session: u32,
    /// Another Leviathan took the link over, so this one must not write again.
    lost: bool,
    timing: (usize, u64),
    filled: usize,
    held: Input,
    own_wanted: usize,
    own_waits: [usize; 2],
    own_fade: u32,
    own_written: usize,
}

impl Port {
    pub fn install(&mut self, shared: Option<Arc<Shared>>) {
        *self = Self::default();
        if let Some(shared) = &shared {
            self.write = shared.position(OUT_WRITE).load(Relaxed);
            self.session = shared.session.load(Relaxed);
        }
        self.shared = shared;
    }

    #[inline]
    pub fn linked(&self) -> bool {
        self.shared.is_some()
    }

    /// Rack asked to be the only one heard. Ends by itself if Rack stops.
    #[inline]
    pub fn quiet(&self) -> bool {
        self.quiet && !self.lost && self.follower.live
    }

    pub fn begin_block(&mut self, frames: usize, rate: f64) {
        let Some(shared) = &self.shared else { return };
        self.lost |= shared.word(H_SESSION).load(Acquire) != self.session;
        if self.lost { return; }
        self.rate = rate as u32;
        shared.word(H_RATE).store(self.rate, Relaxed);
        shared.word(H_BLOCK).store(frames as u32, Relaxed);
        let rack_rate = shared.word(H_RACK_RATE).load(Relaxed);
        self.ratio = if (8_000..=768_000).contains(&rack_rate) { f64::from(rack_rate) / rate } else { 1.0 };
        self.rack_block = shared.word(H_RACK_BLOCK).load(Relaxed).min(2048);
        self.quiet = shared.word(H_OPTIONS).load(Relaxed) & 256 != 0;
        let wait = shared.word(H_OWN_DELAY).load(Relaxed).min(250_000);
        self.own_wanted = ((f64::from(wait) * rate / 1e6).round() as usize).min(OWN_FRAMES - 1);
    }

    /// The next sample from Rack. Defaults when Rack isn't sending.
    #[inline]
    pub fn read(&mut self) -> Input {
        let Some(shared) = self.shared.as_ref().filter(|_| !self.lost) else { return Input::default() };
        let write = shared.position(RETURN_WRITE).load(Acquire);
        if !self.follower.step(write, RETURN_FRAMES, self.ratio, self.rate, self.rack_block) {
            if !self.follower.live {
                self.held = Input::default();
            }
            self.held.audio = [0.0; 2];
            return self.held;
        }
        let at = self.follower.position;
        let load = |frame: u64, word: usize| {
            shared.word(RETURN_RING + (frame as usize % RETURN_FRAMES) * RETURN_WORDS + word).load(Relaxed)
        };
        let value = |frame, word| {
            let value = f32::from_bits(load(frame, word));
            if value.is_finite() { value } else { 0.0 }
        };
        let flags = load(at, 6);
        // Each frame names its own destination, so changing it can't redirect
        // audio or CV that is still on its way.
        let route = load(at, 7);
        let lane = ((route & 15) as usize).checked_sub(1).filter(|lane| *lane < NUM_LANES);
        let mut input = Input::default();
        if let Some(lane) = lane.filter(|_| flags & 16 != 0) {
            input.lane = Some(lane);
            let t = self.follower.fraction as f32;
            for (channel, out) in input.audio.iter_mut().enumerate() {
                let points = [0, 1, 2, 3].map(|n| value((at + n).saturating_sub(1), channel));
                *out = interpolate(points, t).clamp(-8.0, 8.0);
            }
        }
        for (i, slot) in input.controls.iter_mut().enumerate() {
            if flags & (1 << i) == 0 {
                continue;
            }
            let target = target(load(at, 8 + i));
            if target == ControlTarget::None {
                continue;
            }
            if let Some(range) = control::parameter_descriptor(target.parameter()) {
                let amount = value(at, 2 + i).clamp(0.0, 1.0);
                *slot = Some((target, range.min + amount * (range.max - range.min)));
            }
        }
        if flags & 32 != 0 {
            let word = (flags >> 24) as u8;
            match route >> 4 & 15 {
                // Bits 0–5 mute lanes 1–6 and bit 6 is FILL, as on Gorgon's BUS IN.
                1 => {
                    input.muted = word & 0x3f;
                    input.fill = word & 0x40 != 0;
                }
                // Bit n mutes lane n + 1.
                2 => input.muted = word,
                // The word replaces the tracker word that voices read.
                3 => input.voice_word = Some(word),
                _ => {}
            }
        }
        self.held = input;
        input
    }

    /// What Leviathan's own output plays: `pair`, held back as long as Rack
    /// asks, or silence. Plays straight through once Rack stops.
    #[inline]
    pub fn own_output(&mut self, pair: (f32, f32)) -> (f32, f32) {
        let Some(shared) = &self.shared else { return pair };
        let bits = u64::from(pair.0.to_bits()) << 32 | u64::from(pair.1.to_bits());
        shared.own[self.own_written % OWN_FRAMES].store(bits, Relaxed);
        let written = self.own_written;
        self.own_written += 1;
        let tap = |wait: usize| {
            if wait > written { return [0.0; 2]; }
            let bits = shared.own[(written - wait) % OWN_FRAMES].load(Relaxed);
            [f32::from_bits((bits >> 32) as u32), f32::from_bits(bits as u32)]
        };
        let wanted = if self.follower.live && !self.lost { self.own_wanted } else { 0 };
        if self.own_fade == 0 && wanted != self.own_waits[1] {
            self.own_waits = [self.own_waits[1], wanted];
            self.own_fade = OWN_FADE;
        }
        let mut out = tap(self.own_waits[1]);
        if self.own_fade > 0 {
            let old = tap(self.own_waits[0]);
            let t = self.own_fade as f32 / OWN_FADE as f32;
            out = std::array::from_fn(|i| out[i] + (old[i] - out[i]) * t);
            self.own_fade -= 1;
        }
        if self.quiet() { (0.0, 0.0) } else { (out[0], out[1]) }
    }

    /// Sends this sample's audio with the score that made it, `latency` samples ago.
    #[inline]
    pub fn write(&mut self, cv: &CvFrame, restarts: u8, audible: u8, taps: &MixTaps, master: (f32, f32), timing: (usize, u64)) {
        let Some(shared) = self.shared.as_ref().filter(|_| !self.lost) else { return };
        if shared.word(H_SESSION).load(Acquire) != self.session {
            self.lost = true;
            return;
        }
        let base = OUT_RING + (self.write as usize % OUT_FRAMES) * OUT_WORDS;
        let put = |word: usize, value: f32| shared.word(base + word).store(value.to_bits(), Relaxed);
        put(0, master.0);
        put(1, master.1);
        let mut score = [0; SCORE_WORDS];
        let mut flags = 0;
        for lane in 0..NUM_LANES {
            put(2 + lane * 2, taps.lanes[lane][0]);
            put(3 + lane * 2, taps.lanes[lane][1]);
            score[lane] = cv.pitch_v[lane].to_bits();
            score[8 + lane] = cv.velocity_v[lane].to_bits();
            flags |= u32::from(cv.gate_v[lane] > 2.5) << lane;
        }
        flags &= u32::from(audible);
        flags |= u32::from(restarts) << 8;
        flags |= u32::from(cv.run_v > 2.5) << 16;
        flags |= u32::from(cv.reset_v > 2.5) << 17;
        flags |= u32::from(cv.bytebus_v[8] > 5.0) << 18;
        for (bit, value) in cv.bytebus_v[..8].iter().enumerate() {
            flags |= u32::from(*value > 5.0) << (24 + bit);
        }
        score[16] = cv.z_v.to_bits();
        score[17] = cv.roll_v.to_bits();
        score[18] = cv.feedback_v.to_bits();
        // Beats as 16.16 fixed point, so Rack can divide the clock exactly.
        score[19] = (cv.beat * 65_536.0) as u64 as u32;
        score[20] = flags;
        score[21] = (cv.bpm as f32).to_bits();
        score[22] = (cv.score_pattern as u32) << 16 | cv.row as u32;
        // Locks change only when a note starts, so one lane per frame is enough:
        // the module looks up to seven frames past a note for its lane.
        let lane = (self.write % NUM_LANES as u64) as usize;
        let lock = &cv.locks[lane];
        score[23] = 1 << 31 | (lane as u32) << 16 | u32::from(lock.mask & 0xff);
        for (slot, value) in lock.values.iter().enumerate() {
            let raw = (value.clamp(0.0, 1.0) * 127.0).round() as u32;
            score[24 + slot / 4] |= raw << (slot % 4 * 8);
        }

        let latency = timing.0.min(MAX_LATENCY);
        if timing != self.timing {
            // A stop, seek or project change can empty the audio lines without
            // changing their length. Invalidate old score slots in constant time.
            self.timing = timing;
            self.filled = 0;
        }
        if latency > 0 {
            let at = (self.write % latency as u64) as usize * SCORE_WORDS;
            let ready = self.filled == latency;
            for (new, slot) in score.iter_mut().zip(&shared.delayed[at..at + SCORE_WORDS]) {
                let old = slot.load(Relaxed);
                slot.store(*new, Relaxed);
                *new = old;
            }
            if !ready {
                // Match the silence while dry audio refills. Even a held gate
                // or bus clock here could trigger the previous transport.
                self.filled += 1;
                score = [0; SCORE_WORDS];
            }
        }
        for (word, value) in score.iter().enumerate() {
            shared.word(base + SCORE + word).store(*value, Relaxed);
        }
        // Publishing fails if another writer moved the count: it has the link now.
        self.lost = shared.position(OUT_WRITE)
            .compare_exchange(self.write, self.write + 1, Release, Relaxed).is_err();
        self.write += 1;
    }
}

fn target(code: u32) -> ControlTarget {
    let (lane, parameter) = ((code >> 16) as u8, code as u16);
    let target = match code >> 24 {
        1 => ControlTarget::Performance { parameter },
        2 => ControlTarget::Voice { lane, parameter },
        3 => ControlTarget::Mixer { lane, parameter },
        _ => ControlTarget::None,
    };
    if target.is_valid() { target } else { ControlTarget::None }
}

/// Buttons pressed on the module since the last tick.
#[derive(Default)]
pub struct Presses {
    pub play: bool,
    pub reset: bool,
}

pub enum Change {
    None,
    Install(Arc<Shared>),
    Remove,
}

/// The UI thread's end: finds the module and starts or stops the link.
pub struct Link {
    enabled: bool,
    /// Kept once mapped, so the audio thread never drops the last reference.
    shared: Option<Arc<Shared>>,
    linked: bool,
    session: u32,
    looked: Option<Instant>,
    rack_write: u64,
    rack_moved: Option<Instant>,
    presses: [u32; 2],
    busy: bool,
    /// Last sample count seen from another Leviathan, and when it changed.
    other: Option<(u64, Instant)>,
}

impl Default for Link {
    fn default() -> Self {
        Self {
            enabled: true, shared: None, linked: false, session: 0, looked: None,
            rack_write: 0, rack_moved: None, presses: [0; 2], busy: false,
            other: None,
        }
    }
}

const LOOK_EVERY: Duration = Duration::from_millis(500);
const RACK_GONE: Duration = Duration::from_secs(1);

fn path() -> Option<std::path::PathBuf> {
    if let Some(path) = std::env::var_os("LEVIATHAN_RACK_LINK") {
        return Some(path.into());
    }
    #[cfg(windows)]
    let folder = Some(std::env::temp_dir());
    #[cfg(not(windows))]
    let folder = ["XDG_RUNTIME_DIR", "TMPDIR", "HOME"].iter()
        .find_map(|name| std::env::var_os(name).filter(|value| !value.is_empty()))
        .map(std::path::PathBuf::from);
    folder.map(|folder| folder.join("leviathan-rack-2.link"))
}

/// Differs between programs and between one program's links.
fn new_session() -> u32 {
    use std::hash::{BuildHasher, RandomState};
    RandomState::new().hash_one(std::process::id()) as u32 | 1
}

impl Link {
    pub fn linked(&self) -> bool {
        self.linked
    }

    /// Call once per UI frame while an audio device is running.
    pub fn tick(&mut self, ctx: &egui::Context, audio: bool) -> (Change, Presses) {
        let now = Instant::now();
        if cfg!(target_os = "android") || !self.enabled || !audio {
            return (self.stop(), Presses::default());
        }
        if self.shared.is_none() {
            if self.looked.is_none_or(|at| now.duration_since(at) >= LOOK_EVERY) {
                self.looked = Some(now);
                self.shared = path().and_then(|path| Shared::open(&path)).map(Arc::new);
                if let Some(shared) = &self.shared {
                    self.rack_write = shared.position(RETURN_WRITE).load(Acquire);
                }
            }
            ctx.request_repaint_after(LOOK_EVERY);
            return (Change::None, Presses::default());
        }
        let shared = self.shared.clone().expect("mapped above");
        let write = shared.position(RETURN_WRITE).load(Acquire);
        if write != self.rack_write {
            self.rack_write = write;
            self.rack_moved = Some(now);
        }
        let rack = self.rack_moved.is_some_and(|at| now.duration_since(at) < RACK_GONE);
        let pressed = [H_PLAY, H_RESET].map(|word| shared.word(word).load(Acquire));
        if !rack {
            ctx.request_repaint_after(LOOK_EVERY);
            let change = self.stop();
            // Look the file up again in case it was cleaned away, but only once
            // the audio thread has let go of this mapping.
            if matches!(change, Change::None) && Arc::strong_count(&shared) == 2
                && self.looked.is_none_or(|at| now.duration_since(at) >= LOOK_EVERY) {
                self.shared = None;
            }
            return (change, Presses::default());
        }
        ctx.request_repaint_after(Duration::from_millis(33));
        if !self.linked {
            // Another Leviathan holds the link while its session is set, unless
            // it went away without clearing it and has stopped sending.
            let own = new_session();
            let held = shared.word(H_SESSION).load(Acquire);
            let free = (held == 0 || self.abandoned(&shared, now))
                && shared.word(H_SESSION).compare_exchange(held, own, Release, Relaxed).is_ok();
            self.busy = !free;
            if self.busy {
                return (Change::None, Presses::default());
            }
            self.session = own;
            shared.session.store(own, Relaxed);
            self.linked = true;
            self.other = None;
            self.presses = pressed;
            return (Change::Install(shared), Presses::default());
        }
        if shared.word(H_SESSION).load(Acquire) != self.session {
            // Another Leviathan took over while this one was stalled.
            self.linked = false;
            return (Change::Remove, Presses::default());
        }
        let previous = std::mem::replace(&mut self.presses, pressed);
        let presses = Presses {
            // Two presses between frames cancel out.
            play: pressed[0].wrapping_sub(previous[0]) % 2 == 1,
            reset: pressed[1] != previous[1],
        };
        (Change::None, presses)
    }

    fn abandoned(&mut self, shared: &Shared, now: Instant) -> bool {
        let write = shared.position(OUT_WRITE).load(Acquire);
        match self.other {
            Some((seen, since)) if seen == write => now.duration_since(since) >= LOOK_EVERY,
            _ => {
                self.other = Some((write, now));
                false
            }
        }
    }

    fn stop(&mut self) -> Change {
        self.busy = false;
        if !std::mem::take(&mut self.linked) {
            return Change::None;
        }
        self.release();
        Change::Remove
    }

    fn release(&self) {
        if let Some(shared) = &self.shared {
            let _ = shared.word(H_SESSION).compare_exchange(self.session, 0, Release, Relaxed);
        }
    }

    pub fn draw_controls(&mut self, ui: &mut egui::Ui) {
        if cfg!(target_os = "android") {
            return;
        }
        ui.separator();
        ui.checkbox(&mut self.enabled, "VCV Rack")
            .on_hover_text("Link to the Leviathan module whenever one is open in Rack on this computer");
        ui.label(if !self.enabled {
            "Off"
        } else if self.linked {
            "Linked to Rack"
        } else if self.busy {
            "Another Leviathan is linked to Rack"
        } else {
            "Waiting for a Leviathan module in Rack"
        });
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        if self.linked {
            self.release();
        }
    }
}

#[cfg(all(test, not(target_os = "android")))]
impl Shared {
    pub(crate) fn test_link() -> Arc<Self> {
        let file = tempfile::NamedTempFile::new().unwrap();
        let mut bytes = vec![0; TOTAL_WORDS * 4];
        bytes[..4].copy_from_slice(b"LVRK");
        bytes[4] = VERSION as u8;
        std::fs::write(file.path(), bytes).unwrap();
        let shared = Arc::new(Self::open(file.path()).unwrap());
        shared.word(H_RACK_RATE).store(48_000, Relaxed);
        shared.word(H_SESSION).store(42, Release);
        shared.session.store(42, Relaxed);
        shared
    }

    pub(crate) fn output_flags(&self, index: usize) -> u32 {
        self.word(OUT_RING + index * OUT_WORDS + 38).load(Acquire)
    }
}

#[cfg(all(test, not(target_os = "android")))]
mod tests {
    use super::*;

    #[test]
    fn buffered_cv_keeps_its_original_destination() {
        let shared = Shared::test_link();
        let mut port = Port::default();
        port.install(Some(shared.clone()));
        let mut seen = [false; 2];
        for block in 0..12 {
            // Change the destination with several blocks still in flight.
            let morph = block < 6;
            let route = if morph { 1 << 24 | u32::from(control::PERFORMANCE_MORPH) }
                else { 3 << 24 | u32::from(control::MIXER_LEVEL) };
            for i in block * 256..(block + 1) * 256 {
                let base = RETURN_RING + i * RETURN_WORDS;
                shared.word(base + 2).store(if morph { 1.0_f32.to_bits() } else { 0 }, Relaxed);
                shared.word(base + 6).store(1, Relaxed);
                shared.word(base + 8).store(route, Relaxed);
            }
            shared.position(RETURN_WRITE).store(((block + 1) * 256) as u64, Release);
            port.begin_block(256, 48_000.0);
            for _ in 0..256 {
                if let Some((dest, value)) = port.read().controls[0] {
                    let range = control::parameter_descriptor(dest.parameter()).unwrap();
                    if dest == (ControlTarget::Performance { parameter: control::PERFORMANCE_MORPH }) {
                        assert_eq!(value, range.max);
                        seen[0] |= !morph;
                    } else {
                        assert_eq!(dest, ControlTarget::Mixer { lane: 0, parameter: control::MIXER_LEVEL });
                        assert_eq!(value, range.min);
                        seen[1] = true;
                    }
                }
            }
        }
        assert_eq!(seen, [true, true]);
    }

    /// Plays Rack's part: what it writes must arrive whole, and stop when Rack does.
    #[test]
    fn rack_input_arrives_unchanged_and_lets_go_when_rack_stops() {
        let path = std::env::temp_dir().join(format!("leviathan-rack-test-{}", std::process::id()));
        let file = std::fs::File::create(&path).unwrap();
        file.set_len((TOTAL_WORDS * 4) as u64).unwrap();
        assert!(Shared::open(&path).is_none(), "a blank file is not a link");
        std::fs::write(&path, {
            let mut bytes = vec![0; TOTAL_WORDS * 4];
            bytes[..4].copy_from_slice(b"LVRK");
            bytes[4] = VERSION as u8;
            bytes
        }).unwrap();
        let shared = Arc::new(Shared::open(&path).unwrap());
        shared.word(H_RACK_RATE).store(48_000, Relaxed);
        // Only Rack is heard; CV 1 on lane 2's level.
        shared.word(H_OPTIONS).store(256, Relaxed);
        let mut port = Port::default();
        port.install(Some(shared.clone()));

        let mut heard = Vec::new();
        let mut sent = 0_u64;
        for _ in 0..64 {
            for _ in 0..256 {
                let base = RETURN_RING + (sent as usize % RETURN_FRAMES) * RETURN_WORDS;
                shared.word(base).store((sent as f32 / 65_536.0).to_bits(), Relaxed);
                shared.word(base + 2).store(1.0_f32.to_bits(), Relaxed);
                shared.word(base + 6).store(1 | 16 | 32 | 0x42 << 24, Relaxed);
                // Audio to lane 3; the bus word mutes lanes and sets FILL.
                shared.word(base + 7).store(3 | 1 << 4, Relaxed);
                shared.word(base + 8).store(3 << 24 | 1 << 16 | u32::from(control::MIXER_LEVEL), Relaxed);
                sent += 1;
                shared.position(RETURN_WRITE).store(sent, Release);
            }
            port.begin_block(256, 48_000.0);
            for _ in 0..256 {
                let input = port.read();
                if input.lane.is_some() && input.audio[0] != 0.0 {
                    assert_eq!((input.lane, input.muted, input.fill), (Some(2), 2, true));
                    heard.push(input.audio[0] * 65_536.0);
                    let mut frame = ControlFrame::default();
                    input.apply(&mut frame);
                    let level = ControlTarget::Mixer { lane: 1, parameter: control::MIXER_LEVEL };
                    let most = control::parameter_descriptor(control::MIXER_LEVEL).unwrap().max;
                    assert_eq!(frame.apply(level, 0.2), most);
                }
            }
        }
        assert!(heard.len() > 8_192, "only {} frames arrived", heard.len());
        assert!(heard.windows(2).all(|pair| pair[1] == pair[0] + 1.0), "a frame was lost or repeated");
        assert!(port.quiet());

        for _ in 0..12_100 { port.read(); }
        assert!(!port.quiet() && port.read().muted == 0, "a closed Rack must not keep lanes muted");
        let _ = std::fs::remove_file(path);
    }
}
