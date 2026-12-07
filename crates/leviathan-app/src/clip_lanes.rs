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
const DECLICK_MS: f64 = 5.0;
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

const TAPS: usize = 48;
const PHASES: usize = 512;

struct Kernel {
    ratio: f64,
    phases: Vec<[f32; TAPS]>,
}

impl Kernel {
    fn new(source: u32, output: u32) -> Self {
        let ratio = f64::from(source) / f64::from(output);
        let cutoff = if ratio > 1.0 { 0.94 / ratio } else { 1.0 };
        let phases = (0..=PHASES)
            .map(|phase| {
                let frac = phase as f64 / PHASES as f64;
                let mut weights = std::array::from_fn(|tap| {
                    let x = tap as f64 - (TAPS / 2 - 1) as f64 - frac;
                    let w = std::f64::consts::PI * x / (TAPS / 2) as f64;
                    let window = 0.42 + 0.5 * w.cos() + 0.08 * (2.0 * w).cos();
                    let radians = std::f64::consts::PI * x * cutoff;
                    let sinc = if radians == 0.0 {
                        1.0
                    } else {
                        radians.sin() / radians
                    };
                    (window * sinc) as f32
                });
                let sum: f32 = weights.iter().sum();
                for weight in &mut weights {
                    *weight /= sum;
                }
                weights
            })
            .collect();
        Self { ratio, phases }
    }

    fn sample(&self, frames: &[[f32; 2]], position: f64) -> [f32; 2] {
        let index = position as usize;
        let frac = position - index as f64;
        if self.ratio == 1.0 && frac == 0.0 {
            return frames[index.min(frames.len() - 1)];
        }
        let phase = (frac * PHASES as f64).round() as usize;
        let first = index as isize - (TAPS / 2 - 1) as isize;
        let weights = &self.phases[phase];
        let mut sum = [0.0; 2];
        if first >= 0 && first as usize + TAPS <= frames.len() {
            for (frame, weight) in frames[first as usize..][..TAPS].iter().zip(weights) {
                sum[0] += frame[0] * weight;
                sum[1] += frame[1] * weight;
            }
        } else {
            let last = frames.len() as isize - 1;
            for (tap, weight) in weights.iter().enumerate() {
                let frame = frames[(first + tap as isize).clamp(0, last) as usize];
                sum[0] += frame[0] * weight;
                sum[1] += frame[1] * weight;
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

struct Voice {
    index: u8,
    asset: usize,
    offset: f64,
    period: Option<f64>,
    source_end: usize,
    playable: f64,
    elapsed: u64,
    last_phase: f64,
    last_raw: [f32; 2],
    last_output: [f32; 2],
    seam: Decay,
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
        let offset = (f64::from(lock_param(lock, 0, 0.0).max(0.0)) * frames_per_beat).round();
        let period = clip
            .loop_bars
            .map(|bars| f64::from(bars.get()) * BEATS_PER_BAR * frames_per_beat);
        let frame_count = bank.library.assets[clip.asset].frames.len();
        let ratio = bank.kernels[clip.asset].ratio;
        let source_end = period.map_or(frame_count, |length| {
            ((length * ratio).round() as usize).clamp(1, frame_count)
        });
        let playable = source_end as f64 / ratio;
        let offset = if let Some(period) = period {
            offset.rem_euclid(period)
        } else {
            if offset >= playable.round() {
                return None;
            }
            offset
        };
        Some(Self {
            index,
            asset: clip.asset,
            offset,
            period,
            source_end,
            playable,
            elapsed: 0,
            last_phase: offset,
            last_raw: [0.0; 2],
            last_output: [0.0; 2],
            seam: Decay::SILENT,
            gain: lock_param(lock, 1, 1.0).clamp(0.0, 4.0),
            fade_in: ms_frames(
                f64::from(lock_param(lock, 2, 0.0).clamp(0.0, MAX_FADE_MS)),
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

    fn step(&mut self, bank: &Prepared, declick: u32) -> Option<[f32; 2]> {
        let position = self.offset + self.elapsed as f64;
        let kernel = &bank.kernels[self.asset];
        let frames = &bank.library.assets[self.asset].frames[..self.source_end];
        let mut gain = self.gain * fade_gain(self.elapsed, self.fade_in);
        let mut raw = if let Some(period) = self.period {
            let phase = position.rem_euclid(period);
            // A short file keeps its pitch and leaves a gap in the musical loop.
            let has_gap = period - self.playable > 0.5 / kernel.ratio + 1e-7;
            let sample = if has_gap && phase >= self.playable {
                [0.0; 2]
            } else {
                let sample = kernel.sample(frames, phase * kernel.ratio);
                if has_gap {
                    let gain = fade_gain((self.playable - phase) as u64, declick);
                    sample.map(|value| value * gain)
                } else {
                    sample
                }
            };
            if phase < self.last_phase && self.elapsed > 0 {
                self.seam = Decay {
                    sample: std::array::from_fn(|ch| self.last_raw[ch] - sample[ch]),
                    remaining: declick,
                };
            }
            self.last_phase = phase;
            let correction = self.seam.step(declick);
            std::array::from_fn(|ch| sample[ch] + correction[ch])
        } else {
            let remaining = self.playable.round() as i64 - position as i64;
            if remaining <= 0 {
                return None;
            }
            gain *= fade_gain(remaining as u64 - 1, self.fade_out);
            kernel.sample(frames, position * kernel.ratio)
        };
        if let Some(release) = &mut self.release {
            if release.remaining == 0 {
                return None;
            }
            gain *= release.gain();
            release.remaining -= 1;
        }
        self.elapsed += 1;
        self.last_raw = raw;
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

    fn step(&mut self, bank: &Prepared, declick: u32, mix: &mut [f32; 2]) {
        let residual = self.residual.step(declick);
        mix[0] += residual[0];
        mix[1] += residual[1];
        for voice in [&mut self.voice, &mut self.tail] {
            if let Some(active) = voice {
                if let Some([left, right]) = active.step(bank, declick) {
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
            for slot in slots.iter_mut() {
                if let Some(voice) = &mut slot.voice {
                    if discontinuity {
                        voice.release(declick);
                    } else if stopped && (!export_tail || voice.period.is_some()) {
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
                    } else {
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
                slot.step(bank, declick, &mut frame.stereo[lane]);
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
