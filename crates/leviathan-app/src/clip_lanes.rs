use std::collections::HashMap;
use std::num::NonZeroU16;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use leviathan_core::{CvFrame, Pattern, SoundLock, NUM_LANES};
use leviathan_dsp::ClipLanesFrame;
use serde::{Deserialize, Serialize};

use crate::wav::ClipWav;

const DEFAULT_MEMORY_BUDGET: u64 = 4 * 1024 * 1024 * 1024;
const CLIP_COUNT: usize = 128;
const POLYPHONY: usize = 4;
pub const DECLICK_MS: f64 = 5.0;
const BEATS_PER_BAR: f64 = 4.0;
const MAX_FADE_MS: f32 = 60_000.0;

pub type Sounding = [[Option<u8>; POLYPHONY]; NUM_LANES];

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClipLanesFile {
    #[serde(default = "default_budget", skip_serializing_if = "is_default_budget")]
    memory_budget_bytes: u64,
    lanes: Vec<LaneFile>,
}

fn default_budget() -> u64 {
    DEFAULT_MEMORY_BUDGET
}

fn is_default_budget(bytes: &u64) -> bool {
    *bytes == DEFAULT_MEMORY_BUDGET
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LaneFile {
    lane: usize,
    clips: Vec<ClipFile>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ClipFile {
    path: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    loop_bars: Option<NonZeroU16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bpm: Option<f64>,
}

struct Asset {
    frames: Vec<[f32; 2]>,
    rate: u32,
    path: PathBuf,
}

#[derive(Clone, Copy)]
struct Clip {
    asset: usize,
    loop_bars: Option<NonZeroU16>,
}

/// Audio is immutable and shared by project snapshots, live playback and WAV export.
pub struct Library {
    file: ClipLanesFile,
    dir: PathBuf,
    assets: Vec<Asset>,
    lanes: [Vec<Clip>; NUM_LANES],
    mask: u8,
}

fn parent_dir(path: &Path) -> &Path {
    path.parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

impl Library {
    pub fn load(file: ClipLanesFile, project_path: &Path) -> Result<Self, String> {
        if !(1..=NUM_LANES).contains(&file.lanes.len()) {
            return Err(format!(
                "Clip lanes must define between 1 and {NUM_LANES} lanes"
            ));
        }
        let mut mask = 0;
        for lane in &file.lanes {
            if lane.lane >= NUM_LANES || mask & (1 << lane.lane) != 0 {
                return Err(format!("Invalid or duplicate clip lane {}", lane.lane));
            }
            mask |= 1 << lane.lane;
            if !(1..=CLIP_COUNT).contains(&lane.clips.len()) {
                return Err(format!(
                    "Clip lane {} must define 1–{CLIP_COUNT} clips",
                    lane.lane
                ));
            }
            for clip in &lane.clips {
                if clip.path.as_os_str().is_empty()
                    || clip.path.has_root()
                    || !clip.path.is_relative()
                    || matches!(
                        clip.path.components().next(),
                        Some(std::path::Component::Prefix(_))
                    )
                    || clip.bpm.is_some_and(|bpm| !bpm.is_finite() || bpm <= 0.0)
                {
                    return Err(format!(
                        "Clip lane {} requires a relative WAV path and positive BPM",
                        lane.lane
                    ));
                }
            }
        }

        let dir = parent_dir(project_path)
            .canonicalize()
            .map_err(|error| error.to_string())?;
        let mut assets = Vec::new();
        let mut asset_ids = HashMap::new();
        let mut lanes = std::array::from_fn(|_| Vec::new());
        let mut bytes = 0;
        for lane in &file.lanes {
            for (index, clip) in lane.clips.iter().enumerate() {
                let location = || {
                    format!(
                        "Clip lane {} index {index} ({})",
                        lane.lane,
                        clip.path.display()
                    )
                };
                let path = dir
                    .join(&clip.path)
                    .canonicalize()
                    .map_err(|error| format!("{}: {error}", location()))?;
                let asset = if let Some(&asset) = asset_ids.get(&path) {
                    asset
                } else {
                    let wav =
                        ClipWav::open(&path).map_err(|error| format!("{}: {error}", location()))?;
                    bytes += wav.frames as u64 * std::mem::size_of::<[f32; 2]>() as u64;
                    if bytes > file.memory_budget_bytes {
                        return Err(format!(
                            "Clip memory budget exceeded at {}: {bytes} decoded bytes required (limit {} bytes)",
                            location(), file.memory_budget_bytes
                        ));
                    }
                    let rate = wav.rate;
                    let frames = wav
                        .decode()
                        .map_err(|error| format!("{}: {error}", location()))?;
                    let asset = assets.len();
                    asset_ids.insert(path.clone(), asset);
                    assets.push(Asset { frames, rate, path });
                    asset
                };
                lanes[lane.lane].push(Clip {
                    asset,
                    loop_bars: clip.loop_bars,
                });
            }
        }
        Ok(Self {
            file,
            dir,
            assets,
            lanes,
            mask,
        })
    }

    pub fn file_for(&self, project_path: Option<&Path>) -> Result<ClipLanesFile, String> {
        let mut file = self.file.clone();
        let Some(path) = project_path else {
            return Ok(file);
        };
        let dir = parent_dir(path)
            .canonicalize()
            .map_err(|error| error.to_string())?;
        if dir == self.dir {
            return Ok(file);
        }
        for lane in &mut file.lanes {
            for (index, clip) in lane.clips.iter_mut().enumerate() {
                let asset = self.lanes[lane.lane][index].asset;
                clip.path = relative_path(&dir, &self.assets[asset].path)?;
            }
        }
        Ok(file)
    }

    #[inline]
    pub fn mask(&self) -> u8 {
        self.mask
    }

    pub fn has_lane(&self, lane: usize) -> bool {
        self.mask & (1 << lane) != 0
    }

    pub fn name(&self, lane: usize, clip: u8) -> Option<&str> {
        self.file
            .lanes
            .iter()
            .find(|entry| entry.lane == lane)?
            .clips
            .get(usize::from(clip))?
            .path
            .file_name()?
            .to_str()
    }

    pub fn tempo_warnings(&self, project_bpm: f64) -> impl Iterator<Item = (String, String)> + '_ {
        self.file.lanes.iter().enumerate().flat_map(move |(entry, lane)| {
            lane.clips.iter().enumerate().filter_map(move |(index, clip)| {
                let bpm = clip.bpm.filter(|bpm| (*bpm - project_bpm).abs() > 0.01)?;
                Some((
                    format!("instruments.clip_lanes.lanes[{entry}].clips[{index}].bpm"),
                    format!("Clip {} is marked {bpm} BPM. The project is {project_bpm} BPM. Audio plays at its original speed.", clip.path.display()),
                ))
            })
        })
    }

    pub fn validate_pattern(&self, pattern: &Pattern) -> Result<(), String> {
        for (lane, clips) in self
            .lanes
            .iter()
            .enumerate()
            .filter(|(_, clips)| !clips.is_empty())
        {
            for (row, cell) in pattern.lanes[lane].iter().enumerate() {
                if !cell.active || cell.air {
                    continue;
                }
                if usize::from(cell.midi) >= clips.len() {
                    return Err(format!(
                        "Clip lane {lane} row {row} references missing clip {}",
                        cell.midi
                    ));
                }
                let lock = &cell.lock;
                if lock_param(lock, 0, 0.0) < 0.0
                    || !(0.0..=4.0).contains(&lock_param(lock, 1, 1.0))
                    || !(0.0..=MAX_FADE_MS).contains(&lock_param(lock, 2, 0.0))
                    || !(0.0..=MAX_FADE_MS).contains(&lock_param(lock, 3, 0.0))
                {
                    return Err(format!(
                        "Invalid beat offset, gain or fade on clip lane {lane} row {row}"
                    ));
                }
            }
        }
        Ok(())
    }
}

fn relative_path(from: &Path, to: &Path) -> Result<PathBuf, String> {
    let common = from
        .components()
        .zip(to.components())
        .take_while(|(a, b)| a == b)
        .count();
    if common == 0
        || from
            .components()
            .nth(common)
            .is_some_and(|part| part == std::path::Component::RootDir)
        || to
            .components()
            .nth(common)
            .is_some_and(|part| part == std::path::Component::RootDir)
    {
        return Err(format!(
            "Cannot reference clip {} relative to {}",
            to.display(),
            from.display()
        ));
    }
    let mut path = PathBuf::new();
    for _ in from.components().skip(common) {
        path.push("..");
    }
    path.extend(to.components().skip(common));
    Ok(path)
}

fn lock_param(lock: &SoundLock, slot: usize, default: f32) -> f32 {
    leviathan_dsp::lock_param(lock, slot, default)
}

const BASE_TAPS: usize = 96;
const MAX_TAPS: usize = 2048;
const PHASES: usize = 128;

struct Kernel {
    ratio: f64,
    taps: usize,
    phases: Vec<f32>,
}

impl Kernel {
    fn new(source: u32, output: u32) -> Self {
        let ratio = f64::from(source) / f64::from(output);
        if source == output {
            return Self {
                ratio,
                taps: 0,
                phases: Vec::new(),
            };
        }
        // Scale to the lower rate so downsampling keeps a narrow transition
        // band. The limit covers even 768 kHz at all native WAV export rates.
        let taps = (BASE_TAPS as f64 * ratio.max(1.0)).ceil() as usize;
        let taps = taps.next_multiple_of(2).min(MAX_TAPS);
        let cutoff = 0.96 / ratio.max(1.0);
        let mut phases = Vec::with_capacity((PHASES + 1) * taps);
        for phase in 0..=PHASES {
            let frac = phase as f64 / PHASES as f64;
            let start = phases.len();
            for tap in 0..taps {
                let x = tap as f64 - (taps / 2 - 1) as f64 - frac;
                let w = std::f64::consts::PI * x / (taps / 2) as f64;
                let window = 0.42 + 0.5 * w.cos() + 0.08 * (2.0 * w).cos();
                let radians = std::f64::consts::PI * x * cutoff;
                let sinc = if radians == 0.0 {
                    1.0
                } else {
                    radians.sin() / radians
                };
                phases.push((window * sinc) as f32);
            }
            let weights = &mut phases[start..];
            let sum: f32 = weights.iter().sum();
            for weight in weights {
                *weight /= sum;
            }
        }
        Self {
            ratio,
            taps,
            phases,
        }
    }

    fn sample(&self, frames: &[[f32; 2]], output_frame: u64, wrap: bool) -> [f32; 2] {
        if self.taps == 0 {
            return frames[(output_frame as usize).min(frames.len() - 1)];
        }
        let position = output_frame as f64 * self.ratio;
        let index = position as usize;
        let phase = (position - index as f64) * PHASES as f64;
        let phase_index = (phase as usize).min(PHASES - 1);
        let blend = (phase - phase_index as f64) as f32;
        let pair = &self.phases[phase_index * self.taps..][..2 * self.taps];
        let (a, b) = pair.split_at(self.taps);
        let first = index as isize - (self.taps / 2 - 1) as isize;
        let mut sum = [0.0; 2];
        let mut accumulate = |frame: [f32; 2], a: f32, b: f32| {
            let weight = a + (b - a) * blend;
            sum[0] += frame[0] * weight;
            sum[1] += frame[1] * weight;
        };
        if first >= 0 && first as usize + self.taps <= frames.len() {
            for ((&frame, &a), &b) in frames[first as usize..].iter().zip(a).zip(b) {
                accumulate(frame, a, b);
            }
        } else {
            let length = frames.len() as isize;
            for (tap, (&a, &b)) in a.iter().zip(b).enumerate() {
                let position = first + tap as isize;
                let index = if wrap {
                    position.rem_euclid(length)
                } else {
                    position.clamp(0, length - 1)
                };
                accumulate(frames[index as usize], a, b);
            }
        }
        sum
    }
}

pub struct Prepared {
    library: Arc<Library>,
    rate: f64,
    kernels: Vec<Arc<Kernel>>,
}

impl Prepared {
    pub fn new(library: &Arc<Library>, rate: u32) -> Self {
        let mut by_rate = HashMap::new();
        let kernels = library
            .assets
            .iter()
            .map(|asset| {
                Arc::clone(
                    by_rate
                        .entry(asset.rate)
                        .or_insert_with(|| Arc::new(Kernel::new(asset.rate, rate))),
                )
            })
            .collect();
        Self {
            library: Arc::clone(library),
            rate: f64::from(rate),
            kernels,
        }
    }

    pub fn mask(&self) -> u8 {
        self.library.mask()
    }
}

fn smooth(x: f32) -> f32 {
    x * x * (3.0 - 2.0 * x)
}

fn ms_frames(ms: f64, rate: f64) -> u32 {
    (ms * 0.001 * rate).round() as u32
}

fn fade_gain(frames: u64, length: u32) -> f32 {
    if length <= 1 || frames >= u64::from(length) {
        1.0
    } else {
        smooth(frames as f32 / (length - 1) as f32)
    }
}

#[derive(Clone, Copy)]
struct Decay {
    sample: [f32; 2],
    remaining: u32,
}

impl Decay {
    const SILENT: Self = Self {
        sample: [0.0; 2],
        remaining: 0,
    };

    fn value(self, length: u32) -> [f32; 2] {
        if self.remaining == 0 {
            [0.0; 2]
        } else {
            let gain = fade_gain(u64::from(self.remaining - 1), length);
            self.sample.map(|sample| sample * gain)
        }
    }

    fn step(&mut self, length: u32) -> [f32; 2] {
        let value = self.value(length);
        self.remaining = self.remaining.saturating_sub(1);
        value
    }
}

#[derive(Clone, Copy)]
struct NoteOrigin {
    pattern: usize,
    row: u8,
    start: f64,
}

impl NoteOrigin {
    fn from_score(cv: &CvFrame, lane: usize) -> Self {
        Self {
            pattern: cv.score_pattern,
            row: cv.note_on_rows[lane],
            start: cv.score_pattern_start,
        }
    }

    fn is_later_play_of(self, previous: Self) -> bool {
        self.pattern == previous.pattern && self.row == previous.row && self.start != previous.start
    }
}

struct LoopShape {
    bpm: f64,
    frames: u64,
    source_end: usize,
    audio_frames: u64,
    gap: bool,
    head: [f32; 2],
    tail: [f32; 2],
}

impl LoopShape {
    fn new(bpm: f64, beats: f64, rate: f64, source: &[[f32; 2]], kernel: &Kernel) -> Self {
        let duration = beats * 60.0 * rate / bpm;
        let frames = (duration as u64).max(1);
        let source_duration = duration * kernel.ratio;
        let source_end = (source_duration.round() as usize).clamp(1, source.len());
        let gap = source_duration - source.len() as f64 > 0.5 + 1e-7;
        let audio_frames = if gap {
            ((source_end as f64 / kernel.ratio).round() as u64).min(frames)
        } else {
            frames
        };
        let source = &source[..source_end];
        let head = if audio_frames > 0 {
            kernel.sample(source, 0, !gap)
        } else {
            [0.0; 2]
        };
        let tail = if gap {
            [0.0; 2]
        } else {
            kernel.sample(source, frames - 1, true)
        };
        Self {
            bpm,
            frames,
            source_end,
            audio_frames,
            gap,
            head,
            tail,
        }
    }

    fn sample(&self, frame: u64, source: &[[f32; 2]], kernel: &Kernel, declick: u32) -> [f32; 2] {
        if frame >= self.frames {
            // The musical boundary can land on either of two adjacent samples.
            // Hold the last frame for the extra sample in a longer pass. A
            // tempo change can extend this further, in which case fade it out.
            let gain = 1.0 - fade_gain(frame - self.frames, declick);
            return self.tail.map(|sample| sample * gain);
        }
        if frame >= self.audio_frames {
            return [0.0; 2];
        }
        let sample = kernel.sample(&source[..self.source_end], frame, !self.gap);
        if self.gap {
            let gain = fade_gain(self.audio_frames - frame - 1, declick);
            sample.map(|sample| sample * gain)
        } else {
            sample
        }
    }
}

struct LoopPlayback {
    beats: f64,
    origin: f64,
    pass: u64,
    frame: u64,
    shape: LoopShape,
    anchor: [f32; 2],
    last: [f32; 2],
}

impl LoopPlayback {
    fn step(
        &mut self,
        clock: Option<(f64, f64)>,
        rate: f64,
        source: &[[f32; 2]],
        kernel: &Kernel,
        declick: u32,
    ) -> [f32; 2] {
        if let Some((beat, bpm)) = clock {
            let pass = ((beat - self.origin) / self.beats) as u64;
            if pass > self.pass {
                // Recompute from the song position on each wrap. Fractional
                // sample periods alternate pass lengths without drifting or
                // shifting the samples fed to the interpolation kernel.
                let interrupted =
                    self.frame < self.shape.frames || self.frame > self.shape.frames + 1;
                let tempo_changed = bpm != self.shape.bpm;
                if tempo_changed {
                    self.shape = LoopShape::new(bpm, self.beats, rate, source, kernel);
                }
                self.anchor = if interrupted || tempo_changed {
                    self.last
                } else {
                    self.shape.tail
                };
                self.pass = pass;
                self.frame = 0;
            }
        }
        let sample = if self.frame == 0 {
            self.anchor
        } else {
            let raw = self.shape.sample(self.frame, source, kernel, declick);
            let seam = 1.0 - fade_gain(self.frame, declick);
            std::array::from_fn(|ch| raw[ch] + (self.anchor[ch] - self.shape.head[ch]) * seam)
        };
        self.frame += 1;
        self.last = sample;
        sample
    }
}

enum Playback {
    OneShot { offset: u64, length: u64 },
    Loop(LoopPlayback),
}

struct Voice {
    index: u8,
    asset: usize,
    origin: NoteOrigin,
    epoch: u64,
    playback: Playback,
    elapsed: u64,
    last_output: [f32; 2],
    gain: f32,
    fade_in: u32,
    fade_out: u32,
    release: Option<Release>,
}

struct Release {
    start: f32,
    remaining: u32,
    length: u32,
}

impl Release {
    fn gain(&self) -> f32 {
        self.start * fade_gain(u64::from(self.remaining.saturating_sub(1)), self.length)
    }
}

impl Voice {
    fn new(
        bank: &Prepared,
        clip: Clip,
        index: u8,
        cv: &CvFrame,
        lane: usize,
        ramp: u32,
    ) -> Option<Self> {
        let lock = &cv.locks[lane];
        let frames_per_beat = 60.0 * bank.rate / cv.bpm;
        let offset_beats = f64::from(lock_param(lock, 0, 0.0).max(0.0));
        let source = &bank.library.assets[clip.asset].frames;
        let kernel = &bank.kernels[clip.asset];
        let playback = if let Some(bars) = clip.loop_bars {
            let beats = f64::from(bars.get()) * BEATS_PER_BAR;
            let offset = offset_beats.rem_euclid(beats);
            let shape = LoopShape::new(cv.bpm, beats, bank.rate, source, kernel);
            let frame = ((offset * frames_per_beat).round() as u64).min(shape.frames - 1);
            Playback::Loop(LoopPlayback {
                beats,
                origin: cv.beat - offset,
                pass: 0,
                frame,
                anchor: shape.tail,
                shape,
                last: [0.0; 2],
            })
        } else {
            let offset = (offset_beats * frames_per_beat).round() as u64;
            let length = (source.len() as f64 / kernel.ratio).round() as u64;
            if offset >= length {
                return None;
            }
            Playback::OneShot { offset, length }
        };
        Some(Self {
            index,
            asset: clip.asset,
            origin: NoteOrigin::from_score(cv, lane),
            epoch: cv.transport_epoch,
            playback,
            elapsed: 0,
            last_output: [0.0; 2],
            gain: lock_param(lock, 1, 1.0).clamp(0.0, 4.0),
            fade_in: ms_frames(
                f64::from(lock_param(lock, 2, DECLICK_MS as f32).clamp(0.0, MAX_FADE_MS)),
                bank.rate,
            )
            .max(ramp),
            fade_out: ms_frames(
                f64::from(lock_param(lock, 3, DECLICK_MS as f32).clamp(0.0, MAX_FADE_MS)),
                bank.rate,
            ),
            release: None,
        })
    }

    fn continues_on_repeat(&self, cv: &CvFrame, lane: usize) -> bool {
        self.epoch == cv.transport_epoch
            && self.release.is_none()
            && NoteOrigin::from_score(cv, lane).is_later_play_of(self.origin)
            && match self.playback {
                Playback::OneShot { offset, length } => offset + self.elapsed < length,
                Playback::Loop(_) => true,
            }
    }

    fn release(&mut self, frames: u32) {
        let frames = frames.max(2);
        if self
            .release
            .as_ref()
            .is_none_or(|fade| fade.remaining > frames)
        {
            self.release = Some(Release {
                start: self.release.as_ref().map_or(1.0, Release::gain),
                remaining: frames,
                length: frames,
            });
        }
    }

    fn step(&mut self, bank: &Prepared, cv: &CvFrame, declick: u32) -> Option<[f32; 2]> {
        let kernel = &bank.kernels[self.asset];
        let source = &bank.library.assets[self.asset].frames;
        let mut gain = self.gain * fade_gain(self.elapsed, self.fade_in);
        let mut raw = match &mut self.playback {
            Playback::Loop(playback) => {
                let clock = (cv.run_v > 2.5 && self.epoch == cv.transport_epoch)
                    .then_some((cv.beat, cv.bpm));
                playback.step(clock, bank.rate, source, kernel, declick)
            }
            Playback::OneShot { offset, length } => {
                let position = *offset + self.elapsed;
                let remaining = length.checked_sub(position + 1)?;
                gain *= fade_gain(remaining, self.fade_out);
                kernel.sample(source, position, false)
            }
        };
        if let Some(release) = &mut self.release {
            if release.remaining == 0 {
                return None;
            }
            gain *= release.gain();
            release.remaining -= 1;
        }
        self.elapsed += 1;
        for sample in &mut raw {
            *sample *= gain;
        }
        self.last_output = raw;
        Some(raw)
    }
}

struct Slot {
    voice: Option<Voice>,
    tail: Option<Voice>,
    residual: Decay,
}

impl Default for Slot {
    fn default() -> Self {
        Self {
            voice: None,
            tail: None,
            residual: Decay::SILENT,
        }
    }
}

impl Slot {
    fn retire(&mut self, declick: u32) {
        let Some(mut voice) = self.voice.take() else {
            return;
        };
        voice.release(declick);
        if let Some(tail) = self.tail.replace(voice) {
            let residual = self.residual.value(declick);
            self.residual = Decay {
                sample: std::array::from_fn(|ch| residual[ch] + tail.last_output[ch]),
                remaining: declick,
            };
        }
    }

    fn step(&mut self, bank: &Prepared, cv: &CvFrame, declick: u32, mix: &mut [f32; 2]) {
        let residual = self.residual.step(declick);
        mix[0] += residual[0];
        mix[1] += residual[1];
        for voice in [&mut self.voice, &mut self.tail] {
            if let Some(active) = voice {
                if let Some([left, right]) = active.step(bank, cv, declick) {
                    mix[0] += left;
                    mix[1] += right;
                } else {
                    *voice = None;
                }
            }
        }
    }
}

#[derive(Default)]
pub struct Player {
    lanes: [[Slot; POLYPHONY]; NUM_LANES],
    epoch: Option<u64>,
}

impl Player {
    pub fn step(&mut self, bank: &Prepared, cv: &CvFrame, export_tail: bool) -> ClipLanesFrame {
        let discontinuity = self.epoch.is_some_and(|epoch| epoch != cv.transport_epoch);
        self.epoch = Some(cv.transport_epoch);
        let declick = ms_frames(DECLICK_MS, bank.rate).max(2);
        let stopped = cv.run_v <= 2.5;
        let mut frame = ClipLanesFrame {
            mask: bank.mask(),
            ..Default::default()
        };
        for lane in 0..NUM_LANES {
            if !bank.library.has_lane(lane) {
                continue;
            }
            let slots = &mut self.lanes[lane];
            let stop_lane = (cv.chain_mute_mask | cv.note_off_mask) & (1 << lane) != 0;
            for slot in slots.iter_mut() {
                if discontinuity || stop_lane {
                    for voice in [&mut slot.voice, &mut slot.tail].into_iter().flatten() {
                        voice.release(declick);
                    }
                } else if let Some(voice) = &mut slot.voice {
                    if stopped && (!export_tail || matches!(voice.playback, Playback::Loop(_))) {
                        voice.release(voice.fade_out.max(declick));
                    }
                }
            }
            if cv.note_on_mask & (1 << lane) != 0 {
                let index = cv.note_on_midi[lane];
                if let Some(&clip) = bank.library.lanes[lane].get(usize::from(index)) {
                    let same = slots.iter().position(|slot| {
                        slot.voice
                            .as_ref()
                            .is_some_and(|voice| voice.index == index)
                    });
                    let gain = lock_param(&cv.locks[lane], 1, 1.0);
                    if gain <= 0.0 {
                        if let Some(voice) = same.and_then(|slot| slots[slot].voice.as_mut()) {
                            let ms = lock_param(&cv.locks[lane], 3, DECLICK_MS as f32)
                                .clamp(0.0, MAX_FADE_MS);
                            voice.release(ms_frames(f64::from(ms), bank.rate).max(declick));
                        }
                    } else if !same.is_some_and(|slot| {
                        slots[slot]
                            .voice
                            .as_ref()
                            .is_some_and(|voice| voice.continues_on_repeat(cv, lane))
                    }) {
                        let slot = same
                            .or_else(|| slots.iter().position(|slot| slot.voice.is_none()))
                            .unwrap_or_else(|| {
                                slots
                                    .iter()
                                    .enumerate()
                                    .max_by_key(|(_, slot)| {
                                        slot.voice.as_ref().map_or(0, |voice| voice.elapsed)
                                    })
                                    .unwrap()
                                    .0
                            });
                        let overlapping = slots
                            .iter()
                            .any(|slot| slot.voice.is_some() || slot.tail.is_some());
                        let ramp = if overlapping { declick } else { 0 };
                        let voice = Voice::new(bank, clip, index, cv, lane, ramp);
                        if voice.is_some() || same.is_some() {
                            slots[slot].retire(declick);
                            if voice.is_some() {
                                frame.attacks |= 1 << lane;
                            }
                            slots[slot].voice = voice;
                        }
                    }
                }
            }
            for slot in slots {
                slot.step(bank, cv, declick, &mut frame.stereo[lane]);
            }
        }
        frame
    }

    pub fn sounding(&self) -> Sounding {
        self.lanes.each_ref().map(|slots| {
            slots
                .each_ref()
                .map(|slot| slot.voice.as_ref().map(|voice| voice.index))
        })
    }
}

#[cfg(all(test, not(target_os = "android")))]
mod tests;
