//! Media: a still image or a movie as a source bus, after TouchDesigner's Movie File In
//! TOP and Jitter's `jit.movie` (see docs/MEDIA_INPUT.md). FFmpeg decodes each clip once,
//! into memory, at the size it is shown, on a worker thread. A movie follows the visual
//! clock: at tick t a bus shows frame Start + ⌊t × Speed × rate / 60⌋ of its In–Out part,
//! folded by its Ends, in exact integers, so a render and a performance show the same
//! frame at the same moment. Clip paths come from shared project files, so only regular
//! local files reach FFmpeg, as `file:` URLs under a file-only protocol whitelist, with no
//! shell and with time limits.
use super::time::Resolution;
use leviathan_gpu::visual_control::VISUAL_PARAMETERS;
use super::*;
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

/// The longest side FFmpeg is asked to decode.
pub(crate) const MAX_SIDE: u32 = 8192;
/// Files in one project's media list.
pub(super) const MAX_CLIPS: usize = 64;
/// The longest clip the media list describes.
const MAX_FRAMES: u32 = 10_000_000;
/// Memory all decoded clips share, by default, and the range of that setting.
pub(super) const DEFAULT_MEMORY_MIB: u32 = 1024;
pub(super) const MEMORY_MIB: std::ops::RangeInclusive<u32> = 64..=65536;
/// Speed, in percent of a clip's own rate, either way.
const MAX_SPEED: i16 = 400;
/// How fast a lane-placed frame may move, in percent of the clip's rate.
const MAX_GLIDE: u16 = 1600;
const DEFAULT_GLIDE: u16 = 400;
const PROBE_TIME: Duration = Duration::from_secs(5);
/// The longest one decode may take. A render waits as long for its media.
pub(crate) const DECODE_TIME: Duration = Duration::from_secs(600);

/// One entry of the project's media list: a file as last probed, so a missing file still
/// describes itself and lays out the same.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Clip {
    pub(crate) path: PathBuf,
    /// The shown size, after the file's pixel aspect and rotation.
    width: u32,
    height: u32,
    /// Frames in the file: one for a still.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    frames: u32,
    /// A movie's frames per second as a fraction, so 24000/1001 stays exact.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rate: Option<[u32; 2]>,
    /// The path is the first of a run of numbered images, played as a movie.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    sequence: bool,
}

fn one() -> u32 {
    1
}

fn is_one(n: &u32) -> bool {
    *n == 1
}

/// A frame rate FFmpeg can resample to and the clock can follow: 0.1 to 1,000 fps.
fn usable_rate([num, den]: [u32; 2]) -> bool {
    num > 0 && den > 0 && u64::from(num) * 10 >= u64::from(den) && u64::from(num) <= 1000 * u64::from(den)
}

impl Clip {
    #[cfg(test)]
    pub(super) fn still(path: impl Into<PathBuf>, width: u32, height: u32) -> Self {
        Self { path: path.into(), width, height, frames: 1, rate: None, sequence: false }
    }

    pub(super) fn validate(&self) -> Result<(), String> {
        if self.path.as_os_str().is_empty()
            || !(1..=MAX_SIDE).contains(&self.width)
            || !(1..=MAX_SIDE).contains(&self.height)
            || !(1..=MAX_FRAMES).contains(&self.frames)
            || ((self.frames > 1 || self.sequence) && !self.rate.is_some_and(usable_rate))
            || (self.sequence && numbered(&self.path).is_none())
        {
            return Err(format!("Invalid media entry {}", self.path.display()));
        }
        Ok(())
    }

    /// The file's name; for a sequence, its first and last numbers.
    fn name(&self) -> String {
        if let Some(n) = self.sequence.then(|| numbered(&self.path)).flatten() {
            let last = n.number + u64::from(self.frames.max(1)) - 1;
            return format!("{}{}–{last:0width$}{}", n.prefix, n.digits(n.number), n.suffix, width = n.width);
        }
        self.path.file_name().map_or_else(|| self.path.display().to_string(), |n| n.to_string_lossy().into_owned())
    }

    fn rate(&self) -> [u32; 2] {
        self.rate.unwrap_or([1, 1])
    }

    /// Name and size, and for a movie its rate and length.
    fn describe(&self) -> String {
        let mut text = format!("{} · {}×{}", self.name(), self.width, self.height);
        if self.frames > 1 {
            let [num, den] = self.rate();
            let fps = f64::from(num) / f64::from(den);
            let fps_text = format!("{fps:.3}");
            let fps_text = fps_text.trim_end_matches('0').trim_end_matches('.');
            let unit = if self.sequence { "images" } else { "frames" };
            text += &format!(" · {fps_text} fps · {} {unit} ({:.1} s)", self.frames, f64::from(self.frames) / fps);
        }
        text
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Fit {
    /// The whole picture, letterboxed with transparent bars.
    #[default]
    Fit,
    /// Covers the frame, cropping what overhangs.
    Fill,
    /// Fills the frame, ignoring the picture's aspect.
    Stretch,
    /// One picture pixel to one graph pixel, centred.
    Original,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Alpha {
    #[default]
    Keep,
    Opaque,
}

/// What a movie does past its In–Out part.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Ends {
    /// From Out back to In.
    #[default]
    Loop,
    /// Play once, then keep the last frame (or the first, playing backwards).
    Hold,
    /// Back and forth between In and Out.
    PingPong,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Params {
    /// An index into the media list; none shows transparent black.
    clip: Option<u8>,
    fit: Fit,
    alpha: Alpha,
    /// The decoded size against the shown size.
    resolution: Resolution,
    /// The first frame used.
    #[serde(rename = "in")]
    first: u32,
    /// The last frame used; none is the clip's end.
    #[serde(rename = "out")]
    last: Option<u32>,
    /// Percent of the clip's own rate; negative plays backwards.
    speed: i16,
    /// Frames into the In–Out part at tick zero.
    start: u32,
    ends: Ends,
    /// A visual parameter that places the frame instead of the clock: 0 shows In and
    /// full shows Out.
    position_lane: Option<u16>,
    /// The fastest the shown frame chases the lane, in percent of the clip's rate, so a
    /// jumping lane scrubs instead of cutting. Zero jumps.
    glide: u16,
    /// A movie's frames kept as YUV 4:2:0, about 2.7 times as many in the same memory:
    /// colour at half the decoded size, and no transparency.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    compact: bool,
    /// A movie read from disk two seconds at a time as it plays, rather than decoded
    /// into memory first, so any length fits.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    stream: bool,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            clip: None,
            fit: Fit::Fit,
            alpha: Alpha::Keep,
            resolution: Resolution::Full,
            first: 0,
            last: None,
            speed: 100,
            start: 0,
            ends: Ends::Loop,
            position_lane: None,
            glide: DEFAULT_GLIDE,
            compact: false,
            stream: false,
        }
    }
}

/// Where a picture lands in the graph, and the size it is decoded at: the shown size,
/// but never larger than the source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Placement {
    offset: [i64; 2],
    size: [u32; 2],
    decode: [u32; 2],
}

pub(super) fn placement(fit: Fit, source: [u32; 2], frame: [u32; 2]) -> Placement {
    let [sw, sh] = source.map(f64::from);
    let [fw, fh] = frame.map(f64::from);
    let size = match fit {
        Fit::Stretch => frame,
        Fit::Original => source,
        Fit::Fit | Fit::Fill => {
            let scale = if fit == Fit::Fit { (fw / sw).min(fh / sh) } else { (fw / sw).max(fh / sh) };
            [(sw * scale).round().max(1.0) as u32, (sh * scale).round().max(1.0) as u32]
        }
    };
    let offset = [0, 1].map(|axis| (i64::from(frame[axis]) - i64::from(size[axis])).div_euclid(2));
    Placement { offset, size, decode: [0, 1].map(|axis| size[axis].min(source[axis])) }
}

/// The frame of an In–Out part of `count` frames shown at visual tick `tick`, counted
/// from In: `start` plus the frames `speed` percent of `rate` covers in `tick` sixtieths
/// of a second, rounded down, then folded by `ends`.
pub(super) fn frame_at(tick: u32, speed: i16, [num, den]: [u32; 2], start: u32, count: u32, ends: Ends) -> u32 {
    let per_tick = 100 * i128::from(crate::visual_timeline::TICKS_PER_SECOND) * i128::from(den.max(1));
    let moved = (i128::from(tick) * i128::from(speed) * i128::from(num)).div_euclid(per_tick);
    let at = i128::from(start) + moved;
    let n = i128::from(count.max(1));
    let folded = match ends {
        Ends::Loop => at.rem_euclid(n),
        Ends::Hold => at.clamp(0, n - 1),
        Ends::PingPong if n == 1 => 0,
        Ends::PingPong => {
            let q = at.rem_euclid(2 * n - 2);
            if q < n {
                q
            } else {
                2 * n - 2 - q
            }
        }
    };
    folded as u32
}

/// The frame of an In–Out part of `count` frames that a lane at `unit` (0 to 1) places:
/// In at 0, Out at 1, rounded to the nearest frame.
pub(super) fn frame_from_lane(unit: f32, count: u32) -> u32 {
    let last = count.max(1) - 1;
    ((unit.clamp(0.0, 1.0) as f64 * f64::from(last)).round() as u32).min(last)
}

/// Moves a lane-placed position toward the lane's frame by at most `glide` percent of
/// the clip's rate for one tick; none, or a glide of zero, goes straight there. Positions
/// count in whole fractions of a frame, so a render repeats exactly. The new position
/// and the frame nearest it.
pub(super) fn glide_toward(at: Option<i128>, target: u32, glide: u16, [num, den]: [u32; 2]) -> (i128, u32) {
    let unit = 100 * i128::from(crate::visual_timeline::TICKS_PER_SECOND) * i128::from(den.max(1));
    let goal = i128::from(target) * unit;
    let step = i128::from(glide) * i128::from(num);
    let at = match at {
        Some(at) if glide > 0 => at + (goal - at).clamp(-step, step),
        _ => goal,
    };
    (at, ((at + unit / 2) / unit) as u32)
}

/// What one bus decodes. Buses that agree share one decode.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Decode {
    path: PathBuf,
    size: [u32; 2],
    first: u32,
    count: u32,
    /// A movie's rate; none for a still.
    rate: Option<[u32; 2]>,
    sequence: bool,
    /// Frames kept as YUV 4:2:0 planes rather than RGBA.
    compact: bool,
}

/// A streamed movie is decoded in blocks of this many seconds of its frames.
const BLOCK_SECONDS: u64 = 2;

/// Frames in one block of a streamed movie at `rate`.
fn block_frames(rate: Option<[u32; 2]>) -> u32 {
    let [num, den] = rate.unwrap_or([1, 1]);
    u32::try_from((BLOCK_SECONDS * u64::from(num)).div_ceil(u64::from(den.max(1)))).unwrap_or(u32::MAX).max(1)
}

/// Block `k` of a streamed movie's In–Out part: the same decode, for fewer frames.
fn block(whole: &Decode, k: u32) -> Decode {
    let size = block_frames(whole.rate);
    let first = k * size;
    Decode { first: whole.first + first, count: size.min(whole.count - first), ..whole.clone() }
}

/// Bytes of one decoded frame: RGBA, or YUV 4:2:0 with chroma planes half the size,
/// rounded up.
fn frame_bytes([width, height]: [u32; 2], compact: bool) -> u64 {
    let (width, height) = (u64::from(width), u64::from(height));
    if compact {
        width * height + 2 * width.div_ceil(2) * height.div_ceil(2)
    } else {
        width * height * 4
    }
}

impl Decode {
    fn bytes(&self) -> u64 {
        u64::from(self.count) * frame_bytes(self.size, self.compact)
    }
}

/// The distinct decodes the shown Media buses need, each with the first bus that needs it.
fn decodes(shown: impl IntoIterator<Item = (usize, Params)>, clips: &[Clip], width: u32, height: u32) -> Vec<(usize, Decode)> {
    let mut found: Vec<(usize, Decode)> = Vec::new();
    let mut streams = Vec::new();
    for (bus, params) in shown {
        let Some(held) = params.held(clips, width, height) else { continue };
        if params.streams(clips) {
            // A stream's blocks follow its own frame, so they aren't shared.
            streams.push((bus, held));
        } else if !found.iter().any(|(_, seen)| *seen == held) {
            found.push((bus, held));
        }
    }
    found.extend(streams);
    found
}

/// Memory every shown clip's decoded frames take together.
pub(super) fn memory_used(shown: impl IntoIterator<Item = (usize, Params)>, clips: &[Clip], width: u32, height: u32) -> u64 {
    decodes(shown, clips, width, height).iter().map(|(_, d)| d.bytes()).sum()
}

/// Refuses media that doesn't fit the memory limit, before any of it is decoded.
pub(super) fn check_memory(
    shown: impl IntoIterator<Item = (usize, Params)>,
    clips: &[Clip],
    width: u32,
    height: u32,
    limit_mib: u32,
) -> Result<(), String> {
    if !MEMORY_MIB.contains(&limit_mib) {
        return Err(format!("The media memory limit is {} to {} MiB", MEMORY_MIB.start(), MEMORY_MIB.end()));
    }
    let found = decodes(shown, clips, width, height);
    let total: u64 = found.iter().map(|(_, d)| d.bytes()).sum();
    let limit = u64::from(limit_mib) << 20;
    match found.iter().max_by_key(|(_, d)| d.bytes()) {
        Some((bus, largest)) if total > limit => Err(format!(
            "Media needs {} of memory, more than the {} limit. Lower the Resolution, turn on Compact or Stream, or shorten In–Out: bus {} takes {} for {}.",
            size_text(total),
            size_text(limit),
            LABELS[*bus],
            size_text(largest.bytes()),
            largest.path.file_name().map_or_else(|| largest.path.display().to_string(), |n| n.to_string_lossy().into_owned()),
        )),
        _ => Ok(()),
    }
}

fn size_text(bytes: u64) -> String {
    const MIB: f64 = (1 << 20) as f64;
    match bytes as f64 / MIB {
        mib if mib >= 1024.0 => format!("{:.1} GiB", mib / 1024.0),
        mib if mib >= 1.0 => format!("{mib:.0} MiB"),
        _ => "under 1 MiB".into(),
    }
}

/// The graph-wide settings a Media bus's panel shows and edits alongside its own.
pub(super) struct Editing<'a> {
    pub(super) clips: &'a mut Vec<Clip>,
    pub(super) library: &'a Library,
    /// This is the graph's one Media bus, which takes a file dropped anywhere.
    pub(super) only: bool,
    pub(super) limit_mib: &'a mut u32,
    /// Memory all shown media takes.
    pub(super) used: u64,
    pub(super) size: [u32; 2],
}

impl Params {
    pub(super) fn validate(self, bus: usize, clips: &[Clip]) -> Result<(), String> {
        if !(-MAX_SPEED..=MAX_SPEED).contains(&self.speed) {
            return Err(format!("Bus {}'s speed is beyond ±{MAX_SPEED}%", LABELS[bus]));
        }
        if self.position_lane.is_some_and(|id| !(1..=10).contains(&id)) || self.glide > MAX_GLIDE {
            return Err(format!("Bus {}'s position lane or glide is out of range", LABELS[bus]));
        }
        let Some(index) = self.clip else { return Ok(()) };
        let clip = clips
            .get(usize::from(index))
            .ok_or_else(|| format!("Bus {} shows a media entry that isn't in the project", LABELS[bus]))?;
        let last = self.last.unwrap_or(clip.frames.saturating_sub(1));
        if self.first > last || last >= clip.frames || self.start > last - self.first {
            return Err(format!("Bus {}'s In, Out or Start is outside the {} frames of {}", LABELS[bus], clip.frames, clip.name()));
        }
        Ok(())
    }

    fn clip(self, clips: &[Clip]) -> Option<&Clip> {
        clips.get(usize::from(self.clip?))
    }

    fn placement(self, clip: &Clip, width: u32, height: u32) -> Placement {
        placement(self.fit, [clip.width, clip.height], [width, height])
    }

    /// The first frame used and how many, inside the clip.
    fn span(self, clip: &Clip) -> (u32, u32) {
        let end = clip.frames.saturating_sub(1);
        let first = self.first.min(end);
        let last = self.last.unwrap_or(end).clamp(first, end);
        (first, last - first + 1)
    }

    /// Whether this bus streams a movie rather than holding all of In–Out.
    fn streams(self, clips: &[Clip]) -> bool {
        self.stream && self.clip(clips).is_some_and(|clip| clip.frames > 1 || clip.sequence)
    }

    /// What this bus keeps in memory: its In–Out part, or a stream's two blocks.
    fn held(self, clips: &[Clip], width: u32, height: u32) -> Option<Decode> {
        let whole = self.decode(clips, width, height)?;
        if !self.streams(clips) {
            return Some(whole);
        }
        Some(Decode { count: whole.count.min(2 * block_frames(whole.rate)), ..whole })
    }

    pub(super) fn decode(self, clips: &[Clip], width: u32, height: u32) -> Option<Decode> {
        let clip = self.clip(clips)?;
        let shown = self.placement(clip, width, height).decode;
        let (first, count) = self.span(clip);
        Some(Decode {
            path: clip.path.clone(),
            size: shown.map(|side| (side / self.resolution.divisor()).max(1)),
            first,
            count,
            rate: (clip.frames > 1 || clip.sequence).then(|| clip.rate()),
            sequence: clip.sequence,
            compact: self.compact && (clip.frames > 1 || clip.sequence),
        })
    }

    /// Bytes of one decoded frame on the GPU, counted against the graph's budget.
    pub(super) fn storage(self, clips: &[Clip], width: u32, height: u32) -> u64 {
        // The RGBA picture, and for compact frames the planes it's unpacked from.
        self.decode(clips, width, height).map_or(0, |d| frame_bytes(d.size, false) + if d.compact { frame_bytes(d.size, true) } else { 0 })
    }

    /// Keeps In, Out and Start inside the clip shown, as the panel edits them.
    fn keep_inside(&mut self, clips: &[Clip]) {
        self.speed = self.speed.clamp(-MAX_SPEED, MAX_SPEED);
        self.glide = self.glide.min(MAX_GLIDE);
        let Some(clip) = self.clip(clips) else { return };
        let end = clip.frames.saturating_sub(1);
        let (first, count) = self.span(clip);
        self.first = first;
        self.last = self.last.map(|last| last.clamp(first, end)).filter(|&last| last != end);
        self.start = self.start.min(count - 1);
    }

    pub(super) fn shader(self, clips: &[Clip], width: u32, height: u32) -> String {
        let (offset, size) = self.clip(clips).map_or(([0, 0], [0, 0]), |clip| {
            let p = self.placement(clip, width, height);
            (p.offset, p.size)
        });
        format!(
            "{helpers}
@group(0) @binding(8) var picture: texture_2d_array<f32>;
const offset = vec2f({ox:?}, {oy:?});
const size = vec2f({sx:?}, {sy:?});
const opaque = {opaque};
@fragment fn fs_main(@builtin(position) pos: vec4f) -> @location(0) vec4f {{
    let uv = (pos.xy - offset) / max(size, vec2f(1.0));
    if size.x == 0.0 || any(uv < vec2f(0.0)) || any(uv >= vec2f(1.0)) {{
        return vec4f(0.0);
    }}
    var colour = textureSampleLevel(picture, linear_filter, uv, 0, 0.0);
    if opaque {{ colour.a = 1.0; }}
    return colour;
}}",
            helpers = leviathan_gpu::PROCESS_WGSL,
            ox = offset[0] as f32,
            oy = offset[1] as f32,
            sx = size[0] as f32,
            sy = size[1] as f32,
            opaque = self.alpha == Alpha::Opaque,
        )
    }

    pub(super) fn edit(&mut self, ui: &mut egui::Ui, bus: usize, editing: &mut Editing) {
        let Editing { clips, library, only, .. } = editing;
        let id = ui.id().with(("media path", bus));
        let mut typed = ui.data_mut(|d| d.get_temp::<String>(id)).unwrap_or_default();
        let opened = ui
            .horizontal_wrapped(|ui| {
                ui.label("File");
                let field = ui.add(egui::TextEdit::singleline(&mut typed).hint_text("Path to an image or movie").desired_width(220.0));
                let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let open = ui.button("Open").on_hover_text("Or drop an image or movie file here.").clicked() || enter;
                open.then(|| PathBuf::from(typed.trim()))
            })
            .inner;
        if cfg!(target_os = "android") {
            ui.small("Media plays on desktop only for now: this bus stays transparent here.");
        }
        if let Some(error) = ui.data(|d| d.get_temp::<String>(id.with("error"))) {
            ui.colored_label(egui::Color32::LIGHT_RED, error);
        }
        if let Some(clip) = self.clip(clips).cloned() {
            ui.horizontal_wrapped(|ui| {
                ui.label(clip.describe()).on_hover_text(clip.path.display().to_string());
                let task = self.decode(clips, editing.size[0], editing.size[1]);
                let task = if self.streams(clips) { task.map(|whole| block(&whole, 0)) } else { task };
                let status = task.and_then(|d| library.status(&d));
                match status {
                    Some(Status::Loading(done)) => {
                        ui.add(egui::ProgressBar::new(done).desired_width(120.0).show_percentage());
                    }
                    Some(Status::Failed(e)) => {
                        ui.colored_label(egui::Color32::LIGHT_RED, e);
                    }
                    _ => {}
                }
                if ui.small_button("Clear").clicked() {
                    self.clip = None;
                }
            });
            if clip.frames == 1 && !clip.sequence {
                // The folder is listed once per opening of the file, not once per repaint.
                let key = id.with(("sequence", &clip.path));
                let run = ui.data(|d| d.get_temp::<Option<(PathBuf, u32)>>(key)).unwrap_or_else(|| {
                    let run = sequence_around(&clip.path);
                    ui.data_mut(|d| d.insert_temp(key, run.clone()));
                    run
                });
                if let Some((first, count)) = run {
                    let play = ui.button(format!("Play the {count} numbered images as a movie"));
                    if play.on_hover_text("From the first image in the run, at 24 fps; change the rate below.").clicked() {
                        match as_sequence(&first, count).and_then(|clip| add(clips, clip)) {
                            Ok(index) => self.clip = Some(index),
                            Err(e) => ui.data_mut(|d| d.insert_temp(id.with("error"), e)),
                        }
                    }
                }
            } else if clip.sequence {
                let rescan = ui.small_button("Rescan folder");
                if rescan.on_hover_text("Count the numbered images again, for a folder still being rendered into.").clicked() {
                    match sequence_around(&clip.path) {
                        Some((first, count)) if first == clip.path => {
                            if let Some(entry) = self.clip.and_then(|i| clips.get_mut(usize::from(i))) {
                                entry.frames = count;
                            }
                        }
                        _ => ui.data_mut(|d| d.insert_temp(id.with("error"), format!("{} no longer starts a run of numbered images", clip.name()))),
                    }
                }
            }
        }
        if clips.len() > 1 {
            let current = self.clip(clips).map_or("No file".into(), Clip::name);
            egui::ComboBox::from_id_salt(("media clip", bus)).width(200.0).selected_text(current).show_ui(ui, |ui| {
                for (i, clip) in clips.iter().enumerate() {
                    ui.selectable_value(&mut self.clip, Some(i as u8), clip.name());
                }
            });
        }
        ui.horizontal_wrapped(|ui| {
            ui.label("Fit");
            for (fit, hint) in [
                (Fit::Fit, "The whole picture, with transparent bars"),
                (Fit::Fill, "Covers the frame and crops the overhang"),
                (Fit::Stretch, "Fills the frame, ignoring the picture's shape"),
                (Fit::Original, "One picture pixel per graph pixel, centred"),
            ] {
                ui.selectable_value(&mut self.fit, fit, format!("{fit:?}")).on_hover_text(hint);
            }
            ui.separator();
            ui.selectable_value(&mut self.alpha, Alpha::Keep, "Keep alpha");
            ui.selectable_value(&mut self.alpha, Alpha::Opaque, "Opaque");
        });
        if let Some(clip) = self.clip(clips).filter(|clip| clip.frames > 1).cloned() {
            if let Some(rate) = self.edit_movie(ui, &clip) {
                if let Some(entry) = self.clip.and_then(|i| clips.get_mut(usize::from(i))) {
                    entry.rate = Some(rate);
                }
            }
        }
        if self.clip.is_some() {
            ui.horizontal_wrapped(|ui| {
                let mine = self.held(clips, editing.size[0], editing.size[1]).map_or(0, |d| d.bytes());
                let over = editing.used > u64::from(*editing.limit_mib) << 20;
                let text = format!("Memory: {} here, {} for all media, of", size_text(mine), size_text(editing.used));
                if over {
                    ui.colored_label(egui::Color32::LIGHT_RED, text);
                } else {
                    ui.label(text);
                }
                ui.add(egui::DragValue::new(&mut *editing.limit_mib).range(MEMORY_MIB).speed(16).suffix(" MiB"))
                    .on_hover_text("Memory every clip's decoded frames share. Lower the Resolution, turn on Compact or Stream, or shorten In–Out to fit more.");
            });
        }
        // A file dropped over this bus's settings opens here; shaders go to the shader loader.
        let dropped = (*only || ui.rect_contains_pointer(ui.min_rect()))
            .then(|| {
                ui.input(|i| {
                    i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).find(|p| {
                        !p.extension().is_some_and(|e| e.eq_ignore_ascii_case("wgsl"))
                    })
                })
            })
            .flatten();
        if let Some(path) = opened.or(dropped) {
            match probe(&path).and_then(|clip| add(clips, clip)) {
                Ok(index) => {
                    // Opening a file again looks for its numbered run again.
                    let key = id.with(("sequence", &clips[usize::from(index)].path));
                    ui.data_mut(|d| d.remove::<Option<(PathBuf, u32)>>(key));
                    self.clip = Some(index);
                    typed.clear();
                    ui.data_mut(|d| d.remove::<String>(id.with("error")));
                }
                Err(e) => ui.data_mut(|d| d.insert_temp(id.with("error"), e)),
            }
        }
        self.keep_inside(clips);
        ui.data_mut(|d| d.insert_temp(id, typed));
    }

    /// The movie settings; a new rate for an image sequence's entry.
    fn edit_movie(&mut self, ui: &mut egui::Ui, clip: &Clip) -> Option<[u32; 2]> {
        let end = clip.frames - 1;
        let mut rate = None;
        if clip.sequence {
            ui.horizontal_wrapped(|ui| {
                ui.label("Rate");
                let text = |[num, den]: [u32; 2]| {
                    let fps = format!("{:.3}", f64::from(num) / f64::from(den));
                    format!("{} fps", fps.trim_end_matches('0').trim_end_matches('.'))
                };
                egui::ComboBox::from_id_salt("sequence rate").selected_text(text(clip.rate())).show_ui(ui, |ui| {
                    for choice in SEQUENCE_RATES {
                        if ui.selectable_label(clip.rate() == choice, text(choice)).clicked() {
                            rate = Some(choice);
                        }
                    }
                });
            });
        }
        ui.horizontal_wrapped(|ui| {
            ui.label("Resolution");
            for (resolution, hint) in [
                (Resolution::Full, "Decoded at the size it's shown"),
                (Resolution::Half, "Half the width and height: four times the frames in the same memory"),
                (Resolution::Quarter, "A quarter of the width and height: sixteen times the frames"),
            ] {
                ui.selectable_value(&mut self.resolution, resolution, format!("{resolution:?}")).on_hover_text(hint);
            }
            ui.separator();
            ui.checkbox(&mut self.compact, "Compact").on_hover_text(
                "Keeps frames as YUV 4:2:0, as most video files do: about 2.7 times the frames in the same memory. \
                 Colour detail is kept at half the decoded size, and transparency is dropped.",
            );
            ui.checkbox(&mut self.stream, "Stream").on_hover_text(
                "Reads the movie from disk two seconds at a time as it plays, instead of decoding In–Out into memory \
                 first, so any length fits. Live, a jump or a fast scrub may hold the last frame while the next part \
                 loads. Exports wait for it, so they stay exact.",
            );
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Position");
            let label = |lane: Option<u16>| match lane {
                None => "Song clock".to_owned(),
                Some(id) => VISUAL_PARAMETERS.iter().find(|d| d.id == id).map_or("?".into(), |d| d.label.to_owned()),
            };
            egui::ComboBox::from_id_salt("media position")
                .width(160.0)
                .selected_text(label(self.position_lane))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.position_lane, None, label(None))
                        .on_hover_text("Play at Speed from Start, following the song");
                    for d in VISUAL_PARAMETERS {
                        ui.selectable_value(&mut self.position_lane, Some(d.id), d.label);
                    }
                })
                .response
                .on_hover_text("Follow the song's clock, or let a visual parameter place the frame: 0 shows In and full shows Out.");
            if self.position_lane.is_some() {
                ui.label("Glide");
                ui.add(egui::DragValue::new(&mut self.glide).range(0..=MAX_GLIDE).speed(10).suffix("%")).on_hover_text(
                    "The fastest the frame chases the lane, as a playing speed, so a jumping lane scrubs through the \
                     footage. 0 jumps straight to the frame: a cut, which can flash with footage that changes a lot.",
                );
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("In");
            ui.add(egui::DragValue::new(&mut self.first).range(0..=end)).on_hover_text("The first frame used. Only In to Out is decoded.");
            ui.label("Out");
            let mut last = self.last.unwrap_or(end);
            if ui.add(egui::DragValue::new(&mut last).range(self.first.min(end)..=end)).on_hover_text("The last frame used").changed() {
                self.last = Some(last);
            }
            let count = self.span(clip).1;
            let clock = self.position_lane.is_none();
            ui.add_enabled(clock, egui::Label::new("Start"));
            ui.add_enabled(clock, egui::DragValue::new(&mut self.start).range(0..=count - 1))
                .on_hover_text("Frames after In shown at the song's start");
        });
        ui.add_enabled_ui(self.position_lane.is_none(), |ui| ui.horizontal_wrapped(|ui| {
            ui.label("Speed");
            ui.add(egui::DragValue::new(&mut self.speed).range(-MAX_SPEED..=MAX_SPEED).suffix("%")).on_hover_text(
                "100% plays at the clip's own rate, 0% holds the Start frame, and negative plays backwards. It follows the song's clock.",
            );
            ui.separator();
            for (ends, label, hint) in [
                (Ends::Loop, "Loop", "From Out back to In"),
                (Ends::Hold, "Hold", "Play once, then keep the last frame"),
                (Ends::PingPong, "Ping-pong", "Back and forth between In and Out"),
            ] {
                ui.selectable_value(&mut self.ends, ends, label).on_hover_text(hint);
            }
        }));
        rate
    }
}

/// Adds a clip to the media list, or finds the same file already there.
fn add(clips: &mut Vec<Clip>, clip: Clip) -> Result<u8, String> {
    if let Some(i) = clips.iter().position(|c| c.path == clip.path && c.sequence == clip.sequence) {
        clips[i] = clip;
        return Ok(i as u8);
    }
    if clips.len() >= MAX_CLIPS {
        return Err(format!("The project already lists {MAX_CLIPS} media files. Apply to forget the ones no bus shows."));
    }
    clips.push(clip);
    Ok((clips.len() - 1) as u8)
}

/// Drops media entries no bus shows and renumbers the rest.
pub(super) fn tidy(clips: &mut Vec<Clip>, params: &mut [Params], effects: impl Iterator<Item = bool>) {
    let used: Vec<bool> = {
        let mut used = vec![false; clips.len()];
        for (p, media) in params.iter().zip(effects) {
            if let Some(clip) = p.clip.filter(|_| media) {
                if let Some(u) = used.get_mut(usize::from(clip)) {
                    *u = true;
                }
            }
        }
        used
    };
    let mut index = Vec::with_capacity(clips.len());
    let mut next = 0u8;
    for &u in &used {
        index.push(u.then_some(next));
        next += u8::from(u);
    }
    let mut kept = used.iter();
    clips.retain(|_| *kept.next().unwrap());
    for p in params.iter_mut() {
        p.clip = p.clip.and_then(|clip| index.get(usize::from(clip)).copied().flatten());
    }
}

/// A clip path inside `dir` is saved relative to it; others stay absolute. Relative
/// paths use forward slashes, so a project saved on Windows finds its media elsewhere.
pub(crate) fn relative_to(clips: &mut [Clip], dir: &Path) {
    for clip in clips {
        if let Ok(inside) = clip.path.strip_prefix(dir) {
            let parts: Vec<String> = inside.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
            clip.path = PathBuf::from(parts.join("/"));
        }
    }
}

/// `canonicalize` without Windows' `\\?\` prefix on a plain drive path, so saved
/// projects and FFmpeg see ordinary paths.
pub(crate) fn canonical(path: &Path) -> std::io::Result<PathBuf> {
    let path = path.canonicalize()?;
    #[cfg(windows)]
    if let Some(plain) = path.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        if plain.as_bytes().get(1) == Some(&b':') {
            return Ok(PathBuf::from(plain));
        }
    }
    Ok(path)
}

/// Relative clip paths in a loaded project are relative to its folder. A file that
/// exists is made canonical, so it saves relative again.
pub(crate) fn resolve_in(clips: &mut [Clip], dir: &Path) {
    for clip in clips {
        if clip.path.is_relative() {
            let joined = dir.join(&clip.path);
            clip.path = canonical(&joined).unwrap_or(joined);
        }
    }
}

/// The rates an image sequence can play at.
const SEQUENCE_RATES: [[u32; 2]; 10] =
    [[12, 1], [15, 1], [24_000, 1001], [24, 1], [25, 1], [30_000, 1001], [30, 1], [50, 1], [60_000, 1001], [60, 1]];

/// A file name's last run of digits, as an image sequence numbers it.
#[derive(Debug, PartialEq, Eq)]
struct Numbered {
    prefix: String,
    number: u64,
    /// Zero-padded to this many digits; 0 when not padded.
    width: usize,
    suffix: String,
}

impl Numbered {
    fn digits(&self, number: u64) -> String {
        format!("{number:0width$}", width = self.width)
    }

    fn name(&self, number: u64) -> String {
        format!("{}{}{}", self.prefix, self.digits(number), self.suffix)
    }
}

/// The number in a file's name: its last run of digits before the extension.
fn numbered(path: &Path) -> Option<Numbered> {
    let name = path.file_name()?.to_str()?;
    let stem = name.rfind('.').map_or(name, |dot| &name[..dot]);
    let before = stem.trim_end_matches(|c: char| !c.is_ascii_digit());
    let start = before.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    let digits = &before[start..];
    if digits.is_empty() || digits.len() > 9 {
        return None;
    }
    Some(Numbered {
        prefix: name[..start].to_owned(),
        number: digits.parse().ok()?,
        width: if digits.len() > 1 && digits.starts_with('0') { digits.len() } else { 0 },
        suffix: name[before.len()..].to_owned(),
    })
}

/// The run of numbered images that `path` is part of: its first file and how many follow
/// without a gap. None unless there are at least two.
fn sequence_around(path: &Path) -> Option<(PathBuf, u32)> {
    let opened = numbered(path)?;
    let dir = path.parent()?;
    let names: std::collections::HashSet<String> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| name.starts_with(&opened.prefix) && name.ends_with(&opened.suffix))
        .collect();
    // "frame10.png" may be one of frame1…frame99 or of frame10…frame99 padded to two.
    let digits = opened.digits(opened.number).len();
    let widths = if opened.width == 0 && digits > 1 { vec![0, digits] } else { vec![opened.width] };
    let mut best: Option<(Numbered, u64, u64)> = None;
    for width in widths {
        let n = Numbered { prefix: opened.prefix.clone(), number: opened.number, width, suffix: opened.suffix.clone() };
        if !names.contains(&n.name(n.number)) {
            continue;
        }
        let mut first = n.number;
        while first > 0 && names.contains(&n.name(first - 1)) {
            first -= 1;
        }
        let mut last = n.number;
        while last - first + 1 < u64::from(MAX_FRAMES) && names.contains(&n.name(last + 1)) {
            last += 1;
        }
        if best.as_ref().is_none_or(|(_, a, b)| last - first > b - a) {
            best = Some((n, first, last));
        }
    }
    let (n, first, last) = best?;
    (last > first).then(|| (dir.join(n.name(first)), (last - first + 1) as u32))
}

/// A media entry playing the numbered images from `first`, at 24 fps.
fn as_sequence(first: &Path, count: u32) -> Result<Clip, String> {
    let still = probe(first)?;
    Ok(Clip { frames: count, rate: Some([24, 1]), sequence: true, ..still })
}

/// FFmpeg's pattern for a sequence from its first file, with any % in the path doubled,
/// and the first number.
fn sequence_pattern(first: &Path) -> Result<(String, u64), String> {
    let n = numbered(first).ok_or_else(|| format!("{} isn't numbered", first.display()))?;
    let dir = first.parent().and_then(Path::to_str).ok_or_else(|| format!("{} isn't a path FFmpeg can read", first.display()))?;
    let escape = |text: &str| text.replace('%', "%%");
    let number = if n.width > 0 { format!("%0{}d", n.width) } else { "%d".to_owned() };
    let name = format!("{}{number}{}", escape(&n.prefix), escape(&n.suffix));
    Ok((Path::new(&escape(dir)).join(name).to_string_lossy().into_owned(), n.number))
}

/// FFmpeg's image reader treats % and glob characters in a path as a pattern, so a still
/// whose path has them is read literally.
fn literal_image(path: &Path) -> bool {
    const IMAGES: [&str; 18] =
        ["png", "jpg", "jpeg", "bmp", "tif", "tiff", "webp", "tga", "exr", "dpx", "ppm", "pgm", "pbm", "pam", "jp2", "avif", "jxl", "sgi"];
    let image = path.extension().and_then(|e| e.to_str()).is_some_and(|e| IMAGES.contains(&e.to_ascii_lowercase().as_str()));
    image && path.to_string_lossy().contains(['%', '*', '?', '[', ']', '{', '}'])
}

/// The input arguments that make FFmpeg read `path` as one picture or one movie.
fn input(path: &Path) -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> = Vec::new();
    if literal_image(path) {
        args.extend(["-f", "image2", "-pattern_type", "none"].map(Into::into));
    }
    args.push("-i".into());
    args.push(file_url(path));
    args
}

/// A clip path FFmpeg may open: an existing regular local file, made absolute.
fn local_file(path: &Path) -> Result<PathBuf, String> {
    let absolute = canonical(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if !absolute.metadata().map_err(|e| format!("{}: {e}", path.display()))?.is_file() {
        return Err(format!("{} is not a file", path.display()));
    }
    Ok(absolute)
}

fn file_url(path: &Path) -> std::ffi::OsString {
    let mut url = std::ffi::OsString::from("file:");
    url.push(path);
    url
}

/// Runs an FFmpeg tool with a time limit, keeping at most `limit` bytes of its output.
/// `going` hears how many bytes have arrived, and stops the tool by returning false.
fn run(mut command: Command, time: Duration, limit: u64, going: &dyn Fn(u64) -> bool) -> Result<Vec<u8>, String> {
    let tool = command.get_program().to_string_lossy().into_owned();
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Can't start {tool}: {e}. Media needs FFmpeg on the PATH."))?;
    let stdout = child.stdout.take().expect("piped");
    let mut stderr = child.stderr.take().expect("piped");
    let arrived = Arc::new(AtomicU64::new(0));
    let counter = arrived.clone();
    let out = std::thread::spawn(move || -> std::io::Result<Vec<u8>> {
        let mut source = stdout.take(limit);
        let (mut bytes, mut chunk) = (Vec::new(), vec![0; 1 << 16]);
        loop {
            match source.read(&mut chunk) {
                Ok(0) => return Ok(bytes),
                Ok(n) => {
                    bytes.try_reserve(n).map_err(|_| std::io::Error::new(std::io::ErrorKind::OutOfMemory, "not enough memory"))?;
                    bytes.extend_from_slice(&chunk[..n]);
                    counter.store(bytes.len() as u64, Ordering::Relaxed);
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    });
    let err = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stderr.read_to_string(&mut text);
        text
    });
    let deadline = Instant::now() + time;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                let stop = if Instant::now() >= deadline {
                    Some(format!("{tool} took longer than {} s", time.as_secs()))
                } else if !going(arrived.load(Ordering::Relaxed)) {
                    Some("stopped".to_owned())
                } else {
                    None
                };
                if let Some(reason) = stop {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(reason);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => return Err(e.to_string()),
        }
    };
    let bytes = out.join().map_err(|_| "Reading media failed")?.map_err(|e| e.to_string())?;
    let message = err.join().unwrap_or_default();
    if !status.success() {
        let line = message.lines().find(|l| !l.trim().is_empty()).unwrap_or("unknown error").trim();
        return Err(format!("{tool} couldn't read it: {line}"));
    }
    Ok(bytes)
}

fn ffprobe(path: &Path) -> Result<Vec<u8>, String> {
    let mut command = Command::new("ffprobe");
    command
        .args(["-v", "error", "-protocol_whitelist", "file", "-select_streams", "v:0"])
        .args(["-show_streams", "-show_format", "-of", "json"]);
    let mut input = input(path);
    input.retain(|arg| arg != "-i");
    command.args(input);
    run(command, PROBE_TIME, 1 << 20, &|_| true)
}

/// What decoding needs beyond the media list: how FFmpeg turns the file's YCbCr into
/// RGB (its own matrix and range, or BT.709 for untagged HD and BT.601 below it), and
/// when its picture stream starts, in seconds.
#[derive(Debug, PartialEq)]
struct Source {
    matrix: &'static str,
    range: Option<&'static str>,
    start: f64,
}

/// How far before In a movie's decode seeks. The frames around In then come from the
/// same input frames as in a decode from the start, so seeking changes nothing but time.
const SEEK_MARGIN: f64 = 1.0;

/// "num/den" or "num:den", reduced; none for zero or nonsense.
fn ratio(text: &str) -> Option<[u32; 2]> {
    let (num, den) = text.split_once(['/', ':'])?;
    let (num, den): (u64, u64) = (num.trim().parse().ok()?, den.trim().parse().ok()?);
    if num == 0 || den == 0 {
        return None;
    }
    let (mut a, mut b) = (num, den);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    Some([u32::try_from(num / a).ok()?, u32::try_from(den / a).ok()?])
}

/// Reads a clip's shown size, rate, length, colour and start from ffprobe's JSON.
fn parse_probe(json: &[u8], path: PathBuf) -> Result<(Clip, Source), String> {
    #[derive(Deserialize)]
    struct Probe {
        #[serde(default)]
        streams: Vec<Stream>,
        #[serde(default)]
        format: Option<Format>,
    }
    #[derive(Deserialize)]
    struct Stream {
        width: Option<u32>,
        height: Option<u32>,
        sample_aspect_ratio: Option<String>,
        avg_frame_rate: Option<String>,
        r_frame_rate: Option<String>,
        nb_frames: Option<String>,
        duration: Option<String>,
        color_space: Option<String>,
        color_range: Option<String>,
        start_time: Option<String>,
        #[serde(default)]
        tags: HashMap<String, serde_json::Value>,
        #[serde(default)]
        side_data_list: Vec<HashMap<String, serde_json::Value>>,
    }
    #[derive(Deserialize)]
    struct Format {
        duration: Option<String>,
        start_time: Option<String>,
    }
    let probe: Probe = serde_json::from_slice(json).map_err(|e| format!("Unexpected ffprobe output: {e}"))?;
    let name = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
    let stream = probe.streams.first().ok_or_else(|| format!("{name} has no picture"))?;
    let (Some(stored_width), Some(stored_height)) = (stream.width, stream.height) else {
        return Err(format!("{name} has no picture"));
    };
    let (mut width, mut height) = (u64::from(stored_width), u64::from(stored_height));
    // Non-square pixels widen or narrow the picture as players show it.
    if let Some([a, b]) = stream.sample_aspect_ratio.as_deref().and_then(ratio).filter(|[a, b]| a != b) {
        width = ((width * u64::from(a) + u64::from(b) / 2) / u64::from(b)).max(1);
    }
    // FFmpeg turns phone footage upright as it decodes, so the shown size turns with it.
    let rotation = stream
        .side_data_list
        .iter()
        .find_map(|side| side.get("rotation").and_then(serde_json::Value::as_f64))
        .or_else(|| stream.tags.get("rotate").and_then(|r| r.as_str()?.trim().parse().ok()));
    if rotation.is_some_and(|degrees: f64| (degrees.round() as i64).rem_euclid(180) == 90) {
        (width, height) = (height, width);
    }
    if !(1..=u64::from(MAX_SIDE)).contains(&width) || !(1..=u64::from(MAX_SIDE)).contains(&height) {
        return Err(format!("{name} is {width}×{height}; the limit is {MAX_SIDE} pixels a side"));
    }
    let rate = [&stream.avg_frame_rate, &stream.r_frame_rate].into_iter().flatten().find_map(|r| ratio(r));
    let duration = [stream.duration.as_deref(), probe.format.as_ref().and_then(|f| f.duration.as_deref())]
        .into_iter()
        .flatten()
        .find_map(|d| d.trim().parse::<f64>().ok().filter(|d| d.is_finite() && *d > 0.0));
    let counted = stream.nb_frames.as_deref().and_then(|n| n.trim().parse::<u64>().ok()).filter(|&n| n > 0);
    let frames = match (counted, rate, duration) {
        (Some(n), Some(_), _) => n,
        (None, Some([num, den]), Some(seconds)) => (seconds * f64::from(num) / f64::from(den)).round().max(1.0) as u64,
        _ => 1,
    };
    if frames > u64::from(MAX_FRAMES) {
        return Err(format!("{name} has {frames} frames; the limit is {MAX_FRAMES}"));
    }
    let rate = if frames > 1 {
        Some(rate.filter(|&r| usable_rate(r)).ok_or_else(|| format!("{name} has a frame rate Media can't follow"))?)
    } else {
        None
    };
    let matrix = match stream.color_space.as_deref() {
        Some("bt709") => "bt709",
        Some("bt470bg" | "smpte170m") => "bt601",
        Some("bt2020nc" | "bt2020c") => "bt2020",
        Some("smpte240m") => "smpte240m",
        Some("fcc") => "fcc",
        _ if stored_height >= 720 => "bt709",
        _ => "bt601",
    };
    let range = match stream.color_range.as_deref() {
        Some("tv") => Some("tv"),
        Some("pc") => Some("pc"),
        _ => None,
    };
    let start = [stream.start_time.as_deref(), probe.format.as_ref().and_then(|f| f.start_time.as_deref())]
        .into_iter()
        .flatten()
        .find_map(|t| t.trim().parse::<f64>().ok().filter(|t| t.is_finite()))
        .unwrap_or(0.0);
    let clip = Clip { path, width: width as u32, height: height as u32, frames: frames as u32, rate, sequence: false };
    Ok((clip, Source { matrix, range, start }))
}

/// Reads a file's picture size, rate and length, for the media list.
pub(super) fn probe(path: &Path) -> Result<Clip, String> {
    let path = local_file(path)?;
    Ok(parse_probe(&ffprobe(&path)?, path)?.0)
}

/// Decodes a clip's In–Out frames as RGBA display values at the decode's size: every
/// frame for a movie, resampled to its rate so frame numbers are times, or the one
/// picture of a still. A movie seeks to just before In rather than reading from the
/// start.
fn decode(task: &Decode, going: &dyn Fn(u64) -> bool) -> Result<Frames, String> {
    decode_with(task, going, true)
}

fn decode_with(task: &Decode, going: &dyn Fn(u64) -> bool, seek: bool) -> Result<Frames, String> {
    let path = local_file(&task.path)?;
    let (_, source) = parse_probe(&ffprobe(&path)?, path.clone())?;
    let [width, height] = task.size;
    let mut command = Command::new("ffmpeg");
    command.args(["-nostdin", "-v", "error", "-protocol_whitelist", "file"]);
    let mut filters = Vec::new();
    if let Some([num, den]) = task.rate {
        // The file's own timestamps, and a frame grid from the stream's start, so frame
        // numbers mean the same whether or not the decode seeks.
        command.arg("-copyts");
        let seconds = f64::from(task.first) * f64::from(den) / f64::from(num) - SEEK_MARGIN;
        if seek && seconds > 0.0 {
            command.args(["-ss", &format!("{seconds:.6}")]);
        }
        // A sequence's images are its frames, numbered from zero at the rate chosen.
        let start = if task.sequence { 0.0 } else { source.start };
        filters.push(format!("fps={num}/{den}:start_time={start:.6}"));
        filters.push(format!("trim=start_frame={}:end_frame={}", task.first, u64::from(task.first) + u64::from(task.count)));
    }
    let mut scale = format!("scale={width}:{height}:flags=lanczos+accurate_rnd+full_chroma_int:in_color_matrix={}", source.matrix);
    if let Some(range) = source.range {
        scale += &format!(":in_range={range}");
    }
    if task.compact {
        // The file's own matrix at full range: FFmpeg doesn't convert between YUV
        // matrices, and full range keeps every level.
        scale += &format!(":out_color_matrix={}:out_range=pc", source.matrix);
    }
    filters.push(scale);
    filters.push(if task.compact { "format=yuv420p" } else { "format=rgba" }.into());
    if let (true, Some([num, den])) = (task.sequence, task.rate) {
        let (pattern, number) = sequence_pattern(&path)?;
        command.args(["-f", "image2", "-pattern_type", "sequence", "-framerate", &format!("{num}/{den}")]);
        command.args(["-start_number", &number.to_string(), "-i"]).arg(format!("file:{pattern}"));
    } else {
        command.args(input(&path));
    }
    command
        .args(["-map", "0:v:0", "-vf"])
        .arg(filters.join(","))
        .args(["-frames:v", &task.count.to_string(), "-f", "rawvideo", "pipe:1"]);
    let bytes = run(command, DECODE_TIME, task.bytes() + 1, going)?;
    let got = bytes.len() as u64;
    if got == 0 || got % frame_bytes(task.size, task.compact) != 0 || got > task.bytes() {
        return Err(format!("FFmpeg returned {got} bytes for {width}×{height} frames"));
    }
    Ok(Frames { bytes, weights: weights(source.matrix) })
}

/// A YUV matrix's red and blue weights.
fn weights(matrix: &str) -> [f32; 2] {
    match matrix {
        "bt709" => [0.2126, 0.0722],
        "bt2020" => [0.2627, 0.0593],
        "smpte240m" => [0.212, 0.087],
        "fcc" => [0.30, 0.11],
        _ => [0.299, 0.114],
    }
}

/// Decoded frames, one after another, and the matrix compact frames turn back into
/// RGB with.
#[derive(Debug, PartialEq)]
pub(super) struct Frames {
    bytes: Vec<u8>,
    weights: [f32; 2],
}

impl std::ops::Deref for Frames {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.bytes
    }
}

pub(super) enum Status {
    /// The part decoded so far.
    Loading(f32),
    /// Every frame, one after another.
    Ready(Arc<Frames>),
    Failed(String),
}

pub(super) struct Entry {
    status: Mutex<Status>,
    done: Condvar,
    arrived: AtomicU64,
    bytes: u64,
}

impl Entry {
    fn finish(&self, result: Result<Frames, String>) {
        *self.status.lock().unwrap() = match result {
            Ok(frames) => Status::Ready(Arc::new(frames)),
            Err(e) => Status::Failed(e),
        };
        self.done.notify_all();
    }

    /// Waits until decoding ends; the error if it failed.
    fn wait(&self, until: Instant) -> Result<(), String> {
        let mut status = self.status.lock().unwrap();
        while matches!(*status, Status::Loading(_)) {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err("still decoding".into());
            }
            status = self.done.wait_timeout(status, left).unwrap().0;
        }
        match &*status {
            Status::Failed(e) => Err(e.clone()),
            _ => Ok(()),
        }
    }
}

/// Decoded clips shared by every graph built from one viewport, so applying a graph
/// again doesn't decode its media again. Entries live while a graph holds them, and a
/// decode no graph wants any more stops.
#[derive(Clone, Default)]
pub(crate) struct Library(Arc<Mutex<HashMap<Decode, Weak<Entry>>>>);

impl Library {
    fn request(&self, task: Decode) -> Arc<Entry> {
        let mut entries = self.0.lock().unwrap();
        entries.retain(|_, entry| entry.strong_count() > 0);
        if let Some(entry) = entries.get(&task).and_then(Weak::upgrade) {
            return entry;
        }
        let entry = Arc::new(Entry {
            status: Mutex::new(Status::Loading(0.0)),
            done: Condvar::new(),
            arrived: AtomicU64::new(0),
            bytes: task.bytes(),
        });
        entries.insert(task.clone(), Arc::downgrade(&entry));
        let worker = Arc::downgrade(&entry);
        let spawned = std::thread::Builder::new().name("media decode".into()).spawn(move || {
            let going = |arrived: u64| worker.upgrade().map(|entry| entry.arrived.store(arrived, Ordering::Relaxed)).is_some();
            let result = decode(&task, &going);
            if let Some(entry) = worker.upgrade() {
                entry.finish(result);
            }
        });
        if let Err(e) = spawned {
            entry.finish(Err(e.to_string()));
        }
        entry
    }

    /// How a decode is going, for the panel.
    pub(super) fn status(&self, task: &Decode) -> Option<Status> {
        let entry = self.0.lock().unwrap().get(task)?.upgrade()?;
        let status = entry.status.lock().unwrap();
        Some(match &*status {
            Status::Loading(_) => Status::Loading(entry.arrived.load(Ordering::Relaxed) as f32 / entry.bytes.max(1) as f32),
            Status::Ready(frames) => Status::Ready(frames.clone()),
            Status::Failed(e) => Status::Failed(e.clone()),
        })
    }
}

/// The frame a clock-driven bus will show half a block from now, so that block can load
/// before it's needed: past Out with Loop, back from it with Ping-pong.
fn ahead(tick: u32, params: Params, rate: [u32; 2], count: u32, block: u32) -> u32 {
    let [num, den] = rate;
    let speed = u64::from(params.speed.unsigned_abs()).max(1);
    let ticks = (u64::from(block) * 100 * crate::visual_timeline::TICKS_PER_SECOND * u64::from(den)).div_ceil(2 * u64::from(num.max(1)) * speed);
    let later = tick.saturating_add(u32::try_from(ticks).unwrap_or(u32::MAX));
    frame_at(later, params.speed, rate, params.start, count, params.ends)
}

/// A streamed movie: the blocks of its In–Out part around the frame shown.
struct Stream {
    library: Library,
    whole: Decode,
    /// The block shown and the one it will need next, by number.
    held: Vec<(u32, Arc<Entry>)>,
    /// Set when an export waits for media: from then on each frame waits for its block.
    exact: AtomicBool,
    /// The last frame asked for, which tells a lane's direction.
    last: Option<u32>,
}

impl Stream {
    fn new(library: &Library, whole: Decode) -> Self {
        let mut stream = Self { library: library.clone(), whole, held: Vec::new(), exact: AtomicBool::new(false), last: None };
        stream.keep(&[0]);
        stream
    }

    /// Keeps these blocks, loading any not yet held, and lets the others go.
    fn keep(&mut self, blocks: &[u32]) {
        self.held.retain(|(k, _)| blocks.contains(k));
        for &k in blocks {
            if !self.held.iter().any(|(held, _)| *held == k) {
                self.held.push((k, self.library.request(block(&self.whole, k))));
            }
        }
    }

    /// Block `k`'s frames if loaded; an export waits for them.
    fn frames(&self, k: u32) -> Option<Arc<Frames>> {
        let (_, entry) = self.held.iter().find(|(held, _)| *held == k)?;
        if self.exact.load(Ordering::Relaxed) {
            let _ = entry.wait(Instant::now() + DECODE_TIME);
        }
        match &*entry.status.lock().unwrap() {
            Status::Ready(frames) => Some(frames.clone()),
            _ => None,
        }
    }
}

/// Turns a compact frame back into RGBA: three planes in, the picture out.
const UNPACK_WGSL: &str = r#"
@group(0) @binding(0) var luma: texture_2d<f32>;
@group(0) @binding(1) var blue: texture_2d<f32>;
@group(0) @binding(2) var red: texture_2d<f32>;
@group(0) @binding(3) var between: sampler;
@group(0) @binding(4) var<uniform> weights: vec4<f32>;

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) pixel: vec4<f32>) -> @location(0) vec4<f32> {
    // Luma at its own pixel; each chroma sample sits at the centre of two by two luma
    // pixels, as FFmpeg writes them, and is interpolated between.
    let y = textureLoad(luma, vec2<i32>(pixel.xy), 0).r;
    let at = pixel.xy / (2.0 * vec2<f32>(textureDimensions(blue)));
    let cb = textureSampleLevel(blue, between, at, 0.0).r - 128.0 / 255.0;
    let cr = textureSampleLevel(red, between, at, 0.0).r - 128.0 / 255.0;
    let kr = weights.x;
    let kb = weights.y;
    let r = y + 2.0 * (1.0 - kr) * cr;
    let b = y + 2.0 * (1.0 - kb) * cb;
    let g = (y - kr * r - kb * b) / (1.0 - kr - kb);
    return vec4<f32>(clamp(vec3<f32>(r, g, b), vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
"#;

/// The GPU side of compact frames: the planes, the matrix and the pass into the picture.
struct Unpack {
    planes: [wgpu::Texture; 3],
    weights: wgpu::Buffer,
    group: wgpu::BindGroup,
    pipeline: wgpu::RenderPipeline,
    target: wgpu::TextureView,
}

impl Unpack {
    fn new(device: &wgpu::Device, picture: &wgpu::Texture, [width, height]: [u32; 2]) -> Self {
        let plane = |label, width, height| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::R8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            })
        };
        let (half_width, half_height) = (width.div_ceil(2), height.div_ceil(2));
        let planes = [plane("media luma", width, height), plane("media blue", half_width, half_height), plane("media red", half_width, half_height)];
        let weights = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("media matrix"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("media unpack"),
            source: wgpu::ShaderSource::Wgsl(UNPACK_WGSL.into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("media unpack"),
            layout: None,
            vertex: wgpu::VertexState { module: &module, entry_point: Some("vs_main"), compilation_options: Default::default(), buffers: &[] },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::TextureFormat::Rgba8Unorm.into())],
            }),
            multiview: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("media chroma"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let views = planes.each_ref().map(|plane| plane.create_view(&Default::default()));
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("media unpack"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&views[0]) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&views[1]) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&views[2]) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::Sampler(&sampler) },
                wgpu::BindGroupEntry { binding: 4, resource: weights.as_entire_binding() },
            ],
        });
        let target = picture.create_view(&Default::default());
        Self { planes, weights, group, pipeline, target }
    }

    /// Uploads one frame's planes and draws them into the picture as RGBA.
    fn upload(&self, encoder: &mut wgpu::CommandEncoder, queue: &wgpu::Queue, frame: &[u8], [kr, kb]: [f32; 2]) {
        let weights: Vec<u8> = [kr, kb, 0.0, 0.0].iter().flat_map(|w| w.to_le_bytes()).collect();
        queue.write_buffer(&self.weights, 0, &weights);
        let mut rest = frame;
        for plane in &self.planes {
            let size = plane.size();
            let (data, after) = rest.split_at((size.width * size.height) as usize);
            rest = after;
            queue.write_texture(
                wgpu::TexelCopyTextureInfo { texture: plane, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
                data,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(size.width), rows_per_image: Some(size.height) },
                size,
            );
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("media unpack"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.target,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.group, &[]);
        pass.draw(0..3, 0..1);
    }
}

/// A Media bus: its clip's frames, the one on the GPU, and the pass that places it.
pub(super) struct Stage {
    entry: Option<(Arc<Entry>, PathBuf)>,
    frames: Option<Arc<Frames>>,
    /// A streamed movie's blocks, in place of `entry` and `frames`.
    stream: Option<Stream>,
    /// For compact frames, what turns them into the picture.
    unpack: Option<Unpack>,
    texture: wgpu::Texture,
    pub(super) picture: wgpu::TextureView,
    pipeline: wgpu::RenderPipeline,
    /// One per tick of the graph's period: the bus's inputs with the picture bound.
    pub(super) groups: Vec<wgpu::BindGroup>,
    /// The frame on the GPU.
    shown: Option<u32>,
    /// Where a lane-placed position has glided to.
    glided: Option<i128>,
    params: Params,
    rate: [u32; 2],
}

impl Stage {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        rs: &egui_wgpu::RenderState,
        layout: &wgpu::PipelineLayout,
        format: wgpu::TextureFormat,
        library: &Library,
        params: Params,
        clips: &[Clip],
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        let task = params.decode(clips, width, height);
        let [w, h] = task.as_ref().map_or([1, 1], |task| task.size);
        let compact = task.as_ref().is_some_and(|task| task.compact);
        let texture = rs.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("media picture"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST
                | if compact { wgpu::TextureUsages::RENDER_ATTACHMENT } else { wgpu::TextureUsages::empty() },
            view_formats: &[],
        });
        let unpack = compact.then(|| Unpack::new(&rs.device, &texture, [w, h]));
        let streams = params.streams(clips);
        let stream = task.clone().filter(|_| streams).map(|whole| Stream::new(library, whole));
        let task = task.filter(|_| !streams);
        let picture = texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        Ok(Self {
            entry: task.map(|task| {
                let path = task.path.clone();
                (library.request(task), path)
            }),
            frames: None,
            stream,
            unpack,
            texture,
            picture,
            pipeline: GpuPingPong::compile_pipeline(rs, layout, format, &params.shader(clips, width, height))?,
            groups: Vec::new(),
            shown: None,
            glided: None,
            params,
            rate: params.clip(clips).map_or([1, 1], Clip::rate),
        })
    }

    /// Waits for this bus's clip; the file and the error if it can't be read.
    /// For a stream, the blocks it holds, and from now on it waits for every block, as an
    /// export needs.
    pub(super) fn wait(&self, until: Instant) -> Result<(), String> {
        let (entries, path): (Vec<&Arc<Entry>>, &Path) = match (&self.stream, &self.entry) {
            (Some(stream), _) => {
                stream.exact.store(true, Ordering::Relaxed);
                (stream.held.iter().map(|(_, entry)| entry).collect(), &stream.whole.path)
            }
            (None, Some((entry, path))) => (vec![entry], path),
            (None, None) => return Ok(()),
        };
        let name = path.display().to_string();
        for entry in entries {
            entry.wait(until).map_err(|e| if e.contains(&name) { e } else { format!("{name}: {e}") })?;
        }
        Ok(())
    }

    /// Draws the frame for this tick, uploading it when it changes: from the clock
    /// (`frame_index`), or from the position lane.
    pub(super) fn encode(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        view: &wgpu::TextureView,
        slot: usize,
        uniforms: &VisualUniforms,
        audio: &wgpu::BindGroup,
    ) {
        if self.frames.is_none() {
            if let Some((entry, _)) = &self.entry {
                if let Status::Ready(frames) = &*entry.status.lock().unwrap() {
                    self.frames = Some(frames.clone());
                }
            }
        }
        let size = self.texture.size();
        let bytes = frame_bytes([size.width, size.height], self.unpack.is_some()) as usize;
        // The frames to choose from: the whole In–Out part, decoded or streamed.
        let count = match (&self.stream, &self.frames) {
            (Some(stream), _) => stream.whole.count,
            (None, Some(frames)) => (frames.len() / bytes) as u32,
            (None, None) => 0,
        };
        if count > 0 {
            let p = self.params;
            let frame = match p.position_lane {
                Some(id) => {
                    let target = frame_from_lane(super::studio::lane_unit(id, uniforms), count);
                    let (at, frame) = glide_toward(self.glided, target, p.glide, self.rate);
                    self.glided = Some(at);
                    frame.min(count - 1)
                }
                None => frame_at(uniforms.frame_index, p.speed, self.rate, p.start, count, p.ends),
            };
            // The frames holding it, and where it is in them.
            let found = match &mut self.stream {
                Some(stream) => {
                    let size = block_frames(stream.whole.rate);
                    let k = frame / size;
                    let next = match p.position_lane {
                        Some(_) if stream.last.is_some_and(|last| frame < last) => k.checked_sub(1),
                        Some(_) => Some(k + 1),
                        None => Some(ahead(uniforms.frame_index, p, self.rate, count, size) / size),
                    };
                    stream.last = Some(frame);
                    match next.filter(|&next| next != k && next < count.div_ceil(size)) {
                        Some(next) => stream.keep(&[k, next]),
                        None => stream.keep(&[k]),
                    }
                    stream.frames(k).map(|frames| (frames, frame - k * size))
                }
                None => self.frames.clone().map(|frames| (frames, frame)),
            };
            // Live, a block still loading leaves the last frame up.
            if let Some((frames, at)) = found {
                let available = (frames.len() / bytes) as u32;
                if self.shown != Some(frame) && available > 0 {
                    let data = &frames[at.min(available - 1) as usize * bytes..][..bytes];
                    match &self.unpack {
                        Some(unpack) => unpack.upload(encoder, queue, data, frames.weights),
                        None => queue.write_texture(
                            wgpu::TexelCopyTextureInfo {
                                texture: &self.texture,
                                mip_level: 0,
                                origin: wgpu::Origin3d::ZERO,
                                aspect: wgpu::TextureAspect::All,
                            },
                            data,
                            wgpu::TexelCopyBufferLayout {
                                offset: 0,
                                bytes_per_row: Some(size.width * 4),
                                rows_per_image: Some(size.height),
                            },
                            size,
                        ),
                    }
                    self.shown = Some(frame);
                }
            }
        }
        draw(encoder, view, &self.pipeline, &self.groups[slot], audio, 3);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placement_fits_fills_stretches_and_centres() {
        let frame = [64, 36];
        // A square in a wide frame.
        assert_eq!(placement(Fit::Fit, [16, 16], frame), Placement { offset: [14, 0], size: [36, 36], decode: [16, 16] });
        assert_eq!(placement(Fit::Fill, [16, 16], frame), Placement { offset: [0, -14], size: [64, 64], decode: [16, 16] });
        assert_eq!(placement(Fit::Stretch, [16, 16], frame), Placement { offset: [0, 0], size: [64, 36], decode: [16, 16] });
        assert_eq!(placement(Fit::Original, [16, 16], frame), Placement { offset: [24, 10], size: [16, 16], decode: [16, 16] });
        // A large picture is decoded at the size it's shown, never more.
        assert_eq!(placement(Fit::Fit, [1920, 1080], frame).decode, [64, 36]);
        assert_eq!(placement(Fit::Fill, [1000, 1000], frame), Placement { offset: [0, -14], size: [64, 64], decode: [64, 64] });
        let original = placement(Fit::Original, [101, 51], frame);
        assert_eq!((original.offset, original.decode), ([-19, -8], [101, 51]));
    }

    #[test]
    fn media_settings_validate_round_trip_and_count_storage() {
        let mut cfg = Settings::default();
        assert!(!serde_json::to_string(&cfg).unwrap().contains("clips"));
        cfg.passes[0] = Pass { effect: Effect::Media, source: 0, delay: 1 };
        // No file yet: transparent, and valid.
        assert!(cfg.plan().is_ok());
        cfg.clips.push(Clip::still("/pictures/plate.png", 1920, 1080));
        cfg.media[0] = Params { clip: Some(0), fit: Fit::Fill, alpha: Alpha::Opaque, ..Default::default() };
        let saved = serde_json::to_string(&cfg).unwrap();
        assert!(saved.contains(r#""effect":"Media""#) && saved.contains(r#""fit":"Fill""#), "{saved}");
        assert_eq!(serde_json::from_str::<Settings>(&saved).unwrap(), cfg);
        assert!(serde_json::from_str::<Params>(r#"{"path":"/etc/passwd"}"#).is_err());
        // The decoded picture is counted: 640×360 at four bytes.
        let base = Settings { clips: Vec::new(), media: Default::default(), ..cfg.clone() }.plan().unwrap().target_bytes;
        assert_eq!(cfg.plan().unwrap().target_bytes - base, 640 * 360 * 4);
        cfg.media[0].clip = Some(1);
        assert!(cfg.plan().is_err());
        cfg.media[0].clip = Some(0);
        for bad in [
            Clip::still("", 1, 1),
            Clip::still("a.png", 0, 1),
            Clip::still("a.png", 1, MAX_SIDE + 1),
            Clip { frames: 0, ..Clip::still("a.png", 1, 1) },
            Clip { frames: 2, ..Clip::still("a.mp4", 1, 1) },
            Clip { frames: 2, rate: Some([1, 11]), ..Clip::still("a.mp4", 1, 1) },
            // A sequence needs a rate and a numbered first file.
            Clip { frames: 3, sequence: true, ..Clip::still("take_0007.png", 1, 1) },
            Clip { frames: 3, rate: Some([24, 1]), sequence: true, ..Clip::still("plate.png", 1, 1) },
        ] {
            cfg.clips[0] = bad;
            assert!(cfg.plan().is_err());
        }
        cfg.clips[0] = Clip { frames: 24, rate: Some([12, 1]), sequence: true, ..Clip::still("/shots/take_0007.png", 64, 36) };
        let saved = serde_json::to_string(&cfg).unwrap();
        assert!(saved.contains(r#""sequence":true"#), "{saved}");
        assert_eq!(serde_json::from_str::<Settings>(&saved).unwrap(), cfg);
        assert!(cfg.plan().is_ok());
        assert_eq!(cfg.clips[0].name(), "take_0007–0030.png");
        cfg.clips = vec![Clip::still("a.png", 4, 4); MAX_CLIPS + 1];
        assert!(cfg.plan().is_err());
    }

    #[test]
    fn numbered_images_make_sequences() {
        let n = |name: &str| numbered(Path::new(name)).map(|n| (n.prefix, n.number, n.width, n.suffix));
        assert_eq!(n("take_0007.png"), Some(("take_".into(), 7, 4, ".png".into())));
        assert_eq!(n("frame10.png"), Some(("frame".into(), 10, 0, ".png".into())));
        assert_eq!(n("shot_v2_0001_final.exr"), Some(("shot_v2_".into(), 1, 4, "_final.exr".into())));
        assert_eq!(n("100%.png"), Some(("".into(), 100, 0, "%.png".into())));
        assert_eq!([n("plate.png"), n("1234567890.png")], [None, None]);

        // The run around the opened file: gaps, other extensions and other names end it.
        let dir = std::env::temp_dir().join(format!("leviathan-runs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let touch = |name: String| std::fs::write(dir.join(name), b"").unwrap();
        (7..=30).chain([32]).for_each(|i| touch(format!("take_{i:04}.png")));
        touch("take_0031.jpg".into());
        (1..=12).for_each(|i| touch(format!("f{i}.png")));
        (1..=19).for_each(|i| touch(format!("p{i:02}.png")));
        (10..=14).for_each(|i| touch(format!("p{i}.png")));
        touch("lone_5.png".into());
        let run = |name: &str| sequence_around(&dir.join(name)).map(|(first, count)| (first.file_name().unwrap().to_string_lossy().into_owned(), count));
        assert_eq!(run("take_0015.png"), Some(("take_0007.png".into(), 24)));
        assert_eq!(run("take_0032.png"), None);
        assert_eq!(run("f10.png"), Some(("f1.png".into(), 12)));
        // "p10.png" is in an unpadded run p10…p14 and a padded one p01…p19: the longer wins.
        assert_eq!(run("p10.png"), Some(("p01.png".into(), 19)));
        assert_eq!([run("lone_5.png"), run("plate.png")], [None, None]);
        std::fs::remove_dir_all(&dir).unwrap();

        // FFmpeg's pattern doubles % anywhere in the path.
        let first = Path::new("shots 100%").join("take_0007.png");
        assert_eq!(sequence_pattern(&first), Ok((Path::new("shots 100%%").join("take_%04d.png").to_string_lossy().into_owned(), 7)));
        assert_eq!(sequence_pattern(Path::new("10%_f3.png")), Ok(("10%%_f%d.png".into(), 3)));
        assert!(sequence_pattern(Path::new("plate.png")).is_err());
        // Image names FFmpeg would read as a pattern are read as they are.
        assert!(literal_image(Path::new("frame%d.png")) && literal_image(Path::new("[draft].JPG")));
        assert!(!literal_image(Path::new("plate.png")) && !literal_image(Path::new("50%.mp4")));

        // A still and the sequence starting from it are separate entries.
        let still = Clip::still("/shots/take_0007.png", 4, 4);
        let sequence = Clip { frames: 24, rate: Some([24, 1]), sequence: true, ..still.clone() };
        let mut clips = vec![still];
        assert_eq!(add(&mut clips, sequence.clone()), Ok(1));
        assert_eq!(add(&mut clips, Clip { frames: 30, ..sequence }), Ok(1));
        assert_eq!((clips.len(), clips[1].frames), (2, 30));
    }

    #[test]
    fn tidy_drops_unshown_entries_and_renumbers() {
        let clip = |name: &str| Clip::still(name, 4, 4);
        let mut clips = vec![clip("a"), clip("b"), clip("c")];
        let mut params = [Params { clip: Some(2), ..Default::default() }, Params { clip: Some(0), ..Default::default() }, Params { clip: Some(1), ..Default::default() }];
        // The third bus isn't a Media bus any more, so "b" goes.
        tidy(&mut clips, &mut params, [true, true, false].into_iter());
        assert_eq!(clips, [clip("a"), clip("c")]);
        assert_eq!(params.map(|p| p.clip), [Some(1), Some(0), None]);
        assert_eq!(add(&mut clips, clip("c")), Ok(1));
        assert_eq!(add(&mut clips, clip("d")), Ok(2));
        let mut full: Vec<Clip> = (0..MAX_CLIPS).map(|i| clip(&i.to_string())).collect();
        assert!(add(&mut full, clip("one more")).is_err());
        assert_eq!(add(&mut full, clip("7")), Ok(7));
    }

    #[test]
    fn clip_paths_inside_the_project_folder_are_saved_relative() {
        let mut clips = vec![
            Clip::still("/work/song/media/plate.png", 4, 4),
            Clip::still("/elsewhere/sky.png", 4, 4),
        ];
        relative_to(&mut clips, Path::new("/work/song"));
        assert_eq!(clips[0].path.to_str(), Some("media/plate.png"));
        assert_eq!(clips[1].path, Path::new("/elsewhere/sky.png"));
        resolve_in(&mut clips, Path::new("/moved/song"));
        assert_eq!(clips[0].path, Path::new("/moved/song/media/plate.png"));
        assert_eq!(clips[1].path, Path::new("/elsewhere/sky.png"));
    }

    #[test]
    fn only_existing_regular_files_reach_ffmpeg() {
        let dir = std::env::temp_dir().join(format!("leviathan-media-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(local_file(&dir).unwrap_err().contains("not a file"));
        assert!(local_file(&dir.join("missing.png")).is_err());
        assert!(local_file(Path::new("http://example.com/a.png")).is_err());
        let file = dir.join("x.png");
        std::fs::write(&file, b"x").unwrap();
        assert!(local_file(&file).unwrap().is_absolute());
        assert_eq!(file_url(Path::new("/a/-b.png")), "file:/a/-b.png");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn every_media_shader_validates() {
        let clips = [Clip::still("a.png", 16, 9)];
        for clip in [None, Some(0)] {
            for fit in [Fit::Fit, Fit::Fill, Fit::Stretch, Fit::Original] {
                for alpha in [Alpha::Keep, Alpha::Opaque] {
                    let source = Params { clip, fit, alpha, ..Default::default() }.shader(&clips, 64, 36);
                    let module = wgpu::naga::front::wgsl::parse_str(&source).unwrap_or_else(|e| panic!("{e}"));
                    wgpu::naga::valid::Validator::new(wgpu::naga::valid::ValidationFlags::all(), wgpu::naga::valid::Capabilities::empty())
                        .validate(&module)
                        .unwrap_or_else(|e| panic!("{e:?}"));
                    leviathan_gpu::validate_wgsl_contract(&source).unwrap();
                }
            }
        }
    }

    #[test]
    fn movie_frames_follow_the_clock_at_every_speed_and_end() {
        use Ends::*;
        let at = |ticks: std::ops::Range<u32>, speed, rate, start, count, ends| -> Vec<u32> {
            ticks.map(|t| frame_at(t, speed, rate, start, count, ends)).collect()
        };
        // 24 fps on the 60 Hz clock holds frames for three ticks, then two: 3:2.
        assert_eq!(at(0..10, 100, [24, 1], 0, 30, Loop), [0, 0, 0, 1, 1, 2, 2, 2, 3, 3]);
        // 24000/1001 stays exact over a long song: 1,001 seconds is 24,000 frames, not 24,024.
        assert_eq!(frame_at(60_060, 100, [24_000, 1001], 0, u32::MAX, Loop), 24_000);
        assert_eq!(frame_at(60_059, 100, [24_000, 1001], 0, u32::MAX, Loop), 23_999);
        assert_eq!(frame_at(60_060, 100, [24, 1], 0, u32::MAX, Loop), 24_024);
        // 400% of 25 fps covers five frames in three ticks; 0% holds Start.
        assert_eq!(frame_at(3, 400, [25, 1], 0, 100, Loop), 5);
        assert_eq!(at(0..3, 0, [24, 1], 7, 30, Loop), [7, 7, 7]);
        // Backwards wraps to Out at once, and Loop wraps both ways.
        assert_eq!(at(0..3, -100, [60, 1], 0, 30, Loop), [0, 29, 28]);
        assert_eq!(at(29..32, 100, [60, 1], 0, 30, Loop), [29, 0, 1]);
        // Hold keeps the last frame, or the first playing backwards.
        assert_eq!([frame_at(29, 100, [60, 1], 0, 30, Hold), frame_at(1000, 100, [60, 1], 0, 30, Hold)], [29, 29]);
        assert_eq!(frame_at(5, -100, [60, 1], 3, 30, Hold), 0);
        // Ping-pong bounces without repeating the turning frames.
        assert_eq!(at(0..9, 100, [60, 1], 0, 4, PingPong), [0, 1, 2, 3, 2, 1, 0, 1, 2]);
        assert_eq!(frame_at(1, -100, [60, 1], 0, 4, PingPong), 1);
        for ends in [Loop, Hold, PingPong] {
            assert_eq!(at(0..4, 100, [60, 1], 0, 1, ends), [0; 4]);
            // The far end of the clock at the fastest rates stays in range.
            assert!(frame_at(u32::MAX, -MAX_SPEED, [1000, 1], 0, 30, ends) < 30);
        }
    }

    #[test]
    fn lanes_place_frames_from_in_to_out() {
        use super::super::studio::lane_unit;
        let u = VisualUniforms {
            z_norm: 0.25,
            roll_rad: std::f32::consts::FRAC_PI_2,
            feedback_norm: 0.49,
            gate_energy: [0.0, 0.5, 1.0, 2.0],
            pitch_norm: [2.5, -5.0, 0.0, 0.0],
            byte_mask: 0x180,
            ..Default::default()
        };
        // The transition's mapping: every parameter from 0 to 1, clamped.
        let expected = [0.25, 0.75, 0.5, 0.0, 0.5, 1.0, 1.0, 0.75, 0.0, 128.0 / 255.0];
        for (id, want) in (1..=10).zip(expected) {
            assert!((lane_unit(id, &u) - want).abs() < 1e-6, "parameter {id}: {} not {want}", lane_unit(id, &u));
        }
        assert_eq!(lane_unit(1, &VisualUniforms { z_norm: f32::NAN, ..Default::default() }), 0.0);
        // 0 shows In and 1 shows Out, rounding to the nearest frame between.
        let frames: Vec<u32> = [0.0, 0.25, 0.5, 1.0, 2.0, -1.0].iter().map(|&unit| frame_from_lane(unit, 30)).collect();
        assert_eq!(frames, [0, 7, 15, 29, 29, 0]);
        assert_eq!(frame_from_lane(0.7, 1), 0);
        let clips = [movie()];
        let scrub: Params = serde_json::from_str(r#"{"clip":0,"position_lane":6}"#).unwrap();
        assert_eq!((scrub.position_lane, scrub.glide), (Some(6), DEFAULT_GLIDE));
        assert!(Params { position_lane: Some(10), glide: MAX_GLIDE, ..scrub }.validate(0, &clips).is_ok());
        for bad in [Params { position_lane: Some(0), ..scrub }, Params { position_lane: Some(11), ..scrub }, Params { glide: MAX_GLIDE + 1, ..scrub }] {
            assert!(bad.validate(0, &clips).is_err());
        }
        // Glide: the first tick goes straight to the lane's frame, then 400% of 24 fps
        // covers 1.6 frames a tick toward a jump, so 0 to 29 takes 18 ticks, not one.
        let mut at = None;
        let mut path = Vec::new();
        for target in [0, 29, 29, 29, 29, 29] {
            let (next, frame) = glide_toward(at, target, 400, [24, 1]);
            at = Some(next);
            path.push(frame);
        }
        assert_eq!(path, [0, 2, 3, 5, 6, 8]);
        let ticks = (0..100).scan(Some(glide_toward(None, 0, 400, [24, 1]).0), |at, _| {
            let (next, frame) = glide_toward(*at, 29, 400, [24, 1]);
            *at = Some(next);
            Some(frame)
        });
        assert_eq!(ticks.take_while(|&f| f < 29).count(), 17);
        // Back down, at 24000/1001 exactly, and zero glide jumps.
        let (high, _) = glide_toward(None, 10, 100, [24_000, 1001]);
        assert_eq!(glide_toward(Some(high), 0, 100, [24_000, 1001]).1, 10);
        assert_eq!(glide_toward(Some(high), 0, 0, [24_000, 1001]).1, 0);
    }

    #[test]
    fn probe_reads_rate_length_shape_and_colour() {
        let parse = |json: &str| parse_probe(json.as_bytes(), PathBuf::from("/m/clip.mkv"));
        let read = |json: &str| {
            let (clip, source) = parse(json).unwrap();
            ((clip.width, clip.height, clip.frames, clip.rate), (source.matrix, source.range))
        };
        // Matroska has no frame count: the length comes from the duration.
        assert_eq!(
            read(r#"{"streams":[{"width":16,"height":16,"sample_aspect_ratio":"1:1","r_frame_rate":"24/1","avg_frame_rate":"24/1","color_space":"gbr","color_range":"pc","tags":{"DURATION":"00:00:01.250000000"}}],"format":{"duration":"1.250000"}}"#),
            ((16, 16, 30, Some([24, 1])), ("bt601", Some("pc")))
        );
        // Untagged HD is BT.709, and the NTSC rate stays a fraction.
        assert_eq!(
            read(r#"{"streams":[{"width":1920,"height":1080,"r_frame_rate":"24000/1001","avg_frame_rate":"24000/1001","nb_frames":"48","duration":"2.002000"}]}"#),
            ((1920, 1080, 48, Some([24_000, 1001])), ("bt709", None))
        );
        // Phone footage turns upright, from side data or the older tag.
        let turned = r#"{"streams":[{"width":1920,"height":1080,"avg_frame_rate":"30/1","nb_frames":"9","side_data_list":[{"side_data_type":"Display Matrix","rotation":-90}]}]}"#;
        assert_eq!(read(turned).0, (1080, 1920, 9, Some([30, 1])));
        let tagged = r#"{"streams":[{"width":1920,"height":1080,"avg_frame_rate":"30/1","nb_frames":"9","tags":{"rotate":"270"}}]}"#;
        assert_eq!(read(tagged).0, (1080, 1920, 9, Some([30, 1])));
        // Non-square pixels: DV's 720×480 at 8:9 shows 640 wide. A tagged matrix wins.
        assert_eq!(
            read(r#"{"streams":[{"width":720,"height":480,"sample_aspect_ratio":"8:9","avg_frame_rate":"0/0","r_frame_rate":"30000/1001","nb_frames":"3","color_space":"bt709","color_range":"tv"}]}"#),
            ((640, 480, 3, Some([30_000, 1001])), ("bt709", Some("tv")))
        );
        // A still has no length and keeps no rate.
        assert_eq!(read(r#"{"streams":[{"width":64,"height":48,"r_frame_rate":"25/1","avg_frame_rate":"25/1"}],"format":{}}"#).0, (64, 48, 1, None));
        for (bad, says) in [
            (r#"{"streams":[]}"#, "no picture"),
            (r#"{"streams":[{"codec_type":"video"}]}"#, "no picture"),
            (r#"{"streams":[{"width":9000,"height":10}]}"#, "limit"),
            (r#"{"streams":[{"width":9,"height":9,"avg_frame_rate":"90000/1","nb_frames":"20"}]}"#, "frame rate"),
            (r#"{"streams":[{"width":9,"height":9,"avg_frame_rate":"30/1","nb_frames":"99999999"}]}"#, "frames"),
        ] {
            let error = parse(bad).unwrap_err();
            assert!(error.contains(says) && error.contains("clip.mkv"), "{bad}: {error}");
        }
        // Where the picture starts: the stream's own start, the file's, or zero.
        let start = |json: &str| parse(json).unwrap().1.start;
        assert_eq!(start(r#"{"streams":[{"width":9,"height":9,"start_time":"1.480000"}],"format":{"start_time":"1.400000"}}"#), 1.48);
        assert_eq!(start(r#"{"streams":[{"width":9,"height":9}],"format":{"start_time":"5.000000"}}"#), 5.0);
        assert_eq!(start(r#"{"streams":[{"width":9,"height":9,"start_time":"N/A"}]}"#), 0.0);
        assert_eq!([ratio("60000/1001"), ratio("48/2"), ratio("8:9")], [Some([60_000, 1001]), Some([24, 1]), Some([8, 9])]);
        assert_eq!([ratio("0/0"), ratio("1/0"), ratio("abc"), ratio("99999999999/1")], [None; 4]);
    }

    fn movie() -> Clip {
        Clip { frames: 48, rate: Some([24_000, 1001]), ..Clip::still("/m/street.mp4", 320, 180) }
    }

    #[test]
    fn movie_settings_validate_keep_inside_and_round_trip() {
        // A project saved before movies lists stills without a length.
        let old: Clip = serde_json::from_str(r#"{"path":"a.png","width":4,"height":4}"#).unwrap();
        assert_eq!(old, Clip::still("a.png", 4, 4));
        assert!(!serde_json::to_string(&old).unwrap().contains("frames"));
        let saved = serde_json::to_string(&movie()).unwrap();
        assert!(saved.contains(r#""frames":48"#) && saved.contains(r#""rate":[24000,1001]"#), "{saved}");
        assert_eq!(serde_json::from_str::<Clip>(&saved).unwrap(), movie());
        let params: Params =
            serde_json::from_str(r#"{"clip":0,"in":10,"out":20,"speed":-50,"start":3,"ends":"PingPong","resolution":"Half"}"#).unwrap();
        assert_eq!((params.first, params.last, params.speed, params.start, params.ends), (10, Some(20), -50, 3, Ends::PingPong));
        assert_eq!(params.resolution, Resolution::Half);
        let clips = [movie()];
        let ok = Params { clip: Some(0), first: 10, last: Some(20), start: 10, ..Default::default() };
        assert!(ok.validate(0, &clips).is_ok());
        for bad in [
            Params { start: 11, ..ok },
            Params { last: Some(48), ..ok },
            Params { first: 21, ..ok },
            Params { speed: 401, ..ok },
            Params { clip: None, speed: -401, ..ok },
        ] {
            assert!(bad.validate(1, &clips).unwrap_err().contains("Bus B"), "{bad:?}");
        }
        // The panel keeps edits inside the clip; an Out at the clip's end means "to the end".
        let mut wild = Params { clip: Some(0), first: 100, last: Some(200), start: 99, speed: 900, ..Default::default() };
        wild.keep_inside(&clips);
        assert_eq!((wild.first, wild.last, wild.start, wild.speed), (47, None, 0, MAX_SPEED));
        let mut end = Params { last: Some(47), ..ok };
        end.keep_inside(&clips);
        assert_eq!(end.last, None);
        // A movie bus counts one frame against the GPU budget.
        let mut cfg = Settings::default();
        cfg.passes[0] = Pass { effect: Effect::Media, source: 0, delay: 1 };
        let base = cfg.plan().unwrap().target_bytes;
        cfg.clips = clips.to_vec();
        cfg.media[0] = Params { clip: Some(0), ..Default::default() };
        assert_eq!(cfg.plan().unwrap().target_bytes - base, 320 * 180 * 4);
        assert!(serde_json::from_str::<Settings>(&serde_json::to_string(&cfg).unwrap()).unwrap() == cfg);
    }

    #[test]
    fn memory_limit_counts_shared_decodes_once_and_names_the_biggest() {
        let mut cfg = Settings { output: 0, ..Default::default() };
        cfg.passes = vec![Pass { effect: Effect::Media, source: 0, delay: 1 }; 2];
        cfg.clips = vec![movie()];
        cfg.media[0] = Params { clip: Some(0), ..Default::default() };
        cfg.media[1] = Params { clip: Some(0), speed: -100, ..Default::default() };
        // Two buses at different speeds share one decode of all 48 frames.
        let frame = 320 * 180 * 4;
        assert_eq!(memory_used(cfg.media_shown(), &cfg.clips, cfg.width, cfg.height), 48 * frame);
        cfg.media[1].first = 24;
        assert_eq!(memory_used(cfg.media_shown(), &cfg.clips, cfg.width, cfg.height), 72 * frame);
        // Half the width and height takes a quarter of the memory.
        cfg.media[1].resolution = Resolution::Half;
        assert_eq!(memory_used(cfg.media_shown(), &cfg.clips, cfg.width, cfg.height), 48 * frame + 24 * frame / 4);
        assert!(cfg.plan().is_ok());
        // Five minutes of 1080p at 1080p is refused before anything is decoded.
        cfg.width = 1920;
        cfg.height = 1080;
        cfg.clips[0] = Clip { frames: 7200, rate: Some([24, 1]), ..Clip::still("/m/long.mov", 1920, 1080) };
        cfg.media[1] = Params { clip: Some(0), resolution: Resolution::Quarter, ..Default::default() };
        let error = cfg.plan().unwrap_err();
        assert!(error.contains("55.6 GiB") && error.contains("1.0 GiB limit") && error.contains("bus A takes 55.6 GiB for long.mov"), "{error}");
        cfg.media[0].resolution = Resolution::Quarter;
        cfg.media[0].last = Some(2399);
        cfg.media[1].last = Some(2399);
        let error = cfg.plan().unwrap_err();
        assert!(error.contains("1.2 GiB") && error.contains("turn on Compact"), "{error}");
        // Compact frames take 1.5 bytes a pixel rather than 4, so the same part fits.
        cfg.media[0].compact = true;
        cfg.media[1].compact = true;
        let compact = 480 * 270 + 2 * 240 * 135;
        assert_eq!(memory_used(cfg.media_shown(), &cfg.clips, cfg.width, cfg.height), 2400 * compact);
        assert!(cfg.plan().is_ok());
        // On the GPU: the picture, and the planes it's unpacked from.
        assert_eq!(cfg.media[0].storage(&cfg.clips, cfg.width, cfg.height), 480 * 270 * 4 + compact);
        let saved = serde_json::to_string(&cfg).unwrap();
        assert!(saved.contains(r#""compact":true"#), "{saved}");
        assert_eq!(serde_json::from_str::<Settings>(&saved).unwrap(), cfg);
        assert!(!serde_json::to_string(&Params::default()).unwrap().contains("compact"));
        // Odd sizes round the chroma planes up, as FFmpeg writes them; a still is never compact.
        assert_eq!(frame_bytes([5, 3], true), 15 + 2 * 3 * 2);
        let still = Params { clip: Some(0), compact: true, ..Default::default() }.decode(&[Clip::still("/a.png", 64, 36)], 64, 36);
        assert!(!still.unwrap().compact);
        cfg.media[0].compact = false;
        cfg.media[1].compact = false;
        cfg.media_memory_mib = 2048;
        assert!(cfg.plan().is_ok());
        let saved = serde_json::to_string(&cfg).unwrap();
        assert!(saved.contains(r#""media_memory_mib":2048"#));
        assert_eq!(serde_json::from_str::<Settings>(&saved).unwrap(), cfg);
        cfg.media_memory_mib = 10;
        assert!(cfg.plan().unwrap_err().contains("memory limit"));
        assert!(!serde_json::to_string(&Settings::default()).unwrap().contains("media_memory"));
    }

    #[test]
    fn streams_hold_two_blocks_and_load_the_next_ahead() {
        assert_eq!([block_frames(Some([24, 1])), block_frames(Some([24_000, 1001])), block_frames(Some([60, 1]))], [48, 48, 120]);
        let whole = Decode { path: "/m/a.mov".into(), size: [4, 4], first: 10, count: 100, rate: Some([24, 1]), sequence: false, compact: false };
        assert_eq!((block(&whole, 0).first, block(&whole, 0).count), (10, 48));
        assert_eq!((block(&whole, 2).first, block(&whole, 2).count), (106, 4), "the last block is what's left");

        // Five minutes of 1080p can't be held, but streamed it holds two blocks: four seconds.
        let mut cfg = Settings { width: 1920, height: 1080, output: 0, ..Default::default() };
        cfg.passes = vec![Pass { effect: Effect::Media, source: 0, delay: 1 }; 2];
        cfg.clips = vec![Clip { frames: 7200, rate: Some([24, 1]), ..Clip::still("/m/long.mov", 1920, 1080) }];
        cfg.media[0] = Params { clip: Some(0), ..Default::default() };
        assert!(cfg.plan().unwrap_err().contains("turn on Compact or Stream"));
        cfg.media[0].stream = true;
        let frame = 1920 * 1080 * 4;
        assert_eq!(memory_used(cfg.media_shown(), &cfg.clips, cfg.width, cfg.height), 96 * frame);
        assert!(cfg.plan().is_ok());
        // Two streams of one file each hold their own blocks.
        cfg.media[1] = cfg.media[0];
        assert_eq!(memory_used(cfg.media_shown(), &cfg.clips, cfg.width, cfg.height), 2 * 96 * frame);
        assert!(cfg.plan().is_err());
        cfg.media[0].compact = true;
        cfg.media[1].compact = true;
        assert!(cfg.plan().is_ok());
        let saved = serde_json::to_string(&cfg).unwrap();
        assert!(saved.contains(r#""stream":true"#), "{saved}");
        assert_eq!(serde_json::from_str::<Settings>(&saved).unwrap(), cfg);
        assert!(!serde_json::to_string(&Params::default()).unwrap().contains("stream"));

        // Half a block ahead on the clock: 24 frames at 24 fps, whatever the speed.
        let play = Params::default();
        let at = |params: Params, tick: u32, count: u32| ahead(tick, params, [24, 1], count, 48);
        assert_eq!([at(play, 0, 240), at(play, 100, 240), at(Params { speed: 400, ..play }, 0, 240)], [24, 64, 24]);
        // Past Out a loop comes round to the first block, and Ping-pong turns back.
        assert_eq!(at(play, 225, 100), 14);
        assert_eq!(at(Params { ends: Ends::PingPong, ..play }, 225, 100), 84);
        assert_eq!(at(Params { ends: Ends::Hold, ..play }, 225, 100), 99);
        assert_eq!(at(Params { speed: -100, start: 50, ..play }, 0, 100), 26);
        assert_eq!(at(Params { speed: 0, start: 50, ..play }, 0, 100), 50);
    }

    const W: usize = 64;
    const H: usize = 36;

    /// A 16×16 PNG in four flat quarters: red, green, blue, and white at half alpha.
    fn quarters(dir: &Path) -> PathBuf {
        let mut rgba = Vec::new();
        for y in 0..16 {
            for x in 0..16 {
                rgba.extend_from_slice(match (x < 8, y < 8) {
                    (true, true) => &[255, 0, 0, 255],
                    (false, true) => &[0, 255, 0, 255],
                    (true, false) => &[0, 0, 255, 255],
                    (false, false) => &[255, 255, 255, 128],
                });
            }
        }
        let path = dir.join("quarters.png");
        let mut child = Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgba", "-s", "16x16", "-i", "pipe:0"])
            .arg(&path)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        std::io::Write::write_all(child.stdin.as_mut().unwrap(), &rgba).unwrap();
        drop(child.stdin.take());
        assert!(child.wait().unwrap().success());
        path
    }

    #[test]
    #[ignore = "requires FFmpeg"]
    fn a_dropped_image_opens_on_the_only_media_bus() {
        let dir = std::env::temp_dir().join(format!("leviathan-drop-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let png = quarters(&dir);
        let (mut params, mut clips, library) = (Params::default(), Vec::new(), Library::default());
        let ctx = egui::Context::default();
        let drop = |path: &Path| egui::DroppedFile { path: Some(path.to_path_buf()), ..Default::default() };
        let run = |input: egui::RawInput, only: bool, params: &mut Params, clips: &mut Vec<Clip>| {
            ctx.run(input, |ctx| {
                let mut limit = DEFAULT_MEMORY_MIB;
                let mut editing = Editing { clips, library: &library, only, limit_mib: &mut limit, used: 0, size: [64, 36] };
                egui::CentralPanel::default().show(ctx, |ui| params.edit(ui, 0, &mut editing));
            })
        };
        let frame = |files: Vec<egui::DroppedFile>, only: bool, params: &mut Params, clips: &mut Vec<Clip>| {
            run(egui::RawInput { dropped_files: files, ..Default::default() }, only, params, clips);
        };
        // Clicks the text `label` as last painted.
        let click = |output: &egui::FullOutput, label: &str, params: &mut Params, clips: &mut Vec<Clip>| {
            fn find(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
                match shape {
                    egui::Shape::Text(text) if text.galley.job.text == label => Some(text.pos + text.galley.rect.center().to_vec2()),
                    egui::Shape::Vec(shapes) => shapes.iter().find_map(|s| find(s, label)),
                    _ => None,
                }
            }
            let at = output.shapes.iter().find_map(|s| find(&s.shape, label)).unwrap_or_else(|| panic!("no {label:?} on screen"));
            let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            let events = [vec![egui::Event::PointerMoved(at), button(true)], vec![button(false)], vec![]];
            let mut last = None;
            for events in events {
                last = Some(run(egui::RawInput { events, ..Default::default() }, true, params, clips));
            }
            last.unwrap()
        };
        // With other Media buses and the pointer elsewhere, a drop isn't this bus's.
        frame(vec![drop(&png)], false, &mut params, &mut clips);
        assert_eq!(params.clip, None);
        // A shader dropped with an image: the shader is left to the shader loader.
        frame(vec![drop(&dir.join("look.wgsl")), drop(&png)], true, &mut params, &mut clips);
        assert_eq!((params.clip, clips.len()), (Some(0), 1));
        assert_eq!(clips[0].path, png.canonicalize().unwrap());
        frame(vec![], true, &mut params, &mut clips);
        // A movie joins the list, and its panel shows the movie settings.
        let movie = make_movie(&dir.join("bars.mkv"), "32x18", "25", "2", "", &["-c:v", "ffv1"]);
        params.first = 7;
        frame(vec![drop(&movie)], true, &mut params, &mut clips);
        assert_eq!((params.clip, clips.len(), clips[1].frames, clips[1].rate), (Some(1), 2, 50, Some([25, 1])));
        assert_eq!(params.first, 7);
        params.first = 80;
        frame(vec![], true, &mut params, &mut clips);
        assert_eq!(params.first, 49, "edits stay inside the clip");
        // A lane-placed movie shows Glide, kept inside its range.
        params.position_lane = Some(5);
        params.glide = 5000;
        frame(vec![], true, &mut params, &mut clips);
        assert_eq!((params.position_lane, params.glide), (Some(5), MAX_GLIDE));
        // A numbered image among others offers its run as a movie.
        params = Params::default();
        for i in 1..=12 {
            std::fs::copy(&png, dir.join(format!("shot_{i:03}.png"))).unwrap();
        }
        frame(vec![drop(&dir.join("shot_005.png"))], true, &mut params, &mut clips);
        let shown = run(Default::default(), true, &mut params, &mut clips);
        assert_eq!((params.clip, clips[2].sequence), (Some(2), false));
        let shown = click(&shown, "Play the 12 numbered images as a movie", &mut params, &mut clips);
        assert_eq!(params.clip, Some(3));
        assert_eq!((clips[3].path.file_name().unwrap().to_str(), clips[3].frames, clips[3].rate), (Some("shot_001.png"), 12, Some([24, 1])));
        // Its rate is the entry's, chosen from the list.
        let shown = click(&shown, "24 fps", &mut params, &mut clips);
        let shown = click(&shown, "12 fps", &mut params, &mut clips);
        assert_eq!(clips[3].rate, Some([12, 1]));
        // More images rendered into the folder join on a rescan.
        for i in 13..=20 {
            std::fs::copy(&png, dir.join(format!("shot_{i:03}.png"))).unwrap();
        }
        click(&shown, "Rescan folder", &mut params, &mut clips);
        assert_eq!((clips[3].frames, clips[3].rate), (20, Some([12, 1])));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    #[ignore = "requires FFmpeg and a wgpu adapter"]
    fn stills_decode_place_and_report_missing_files() {
        let dir = std::env::temp_dir().join(format!("leviathan-stills-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let clip = probe(&quarters(&dir)).unwrap();
        assert_eq!((clip.width, clip.height), (16, 16));
        let rs = crate::gpu_view::tests::headless_render_state();
        let mut gpu = GpuPingPong::new(&rs, W as u32, H as u32);
        let show = |gpu: &mut GpuPingPong, clips: Vec<Clip>, params: Params| -> (Vec<u8>, Result<(), String>) {
            let mut cfg = Settings { width: W as u32, height: H as u32, half_float: false, output: 0, ..Default::default() };
            cfg.passes = vec![Pass { effect: Effect::Media, source: 0, delay: 1 }];
            cfg.clips = clips;
            cfg.media[0] = params;
            let mut graph = Graph::new(gpu, cfg, FEEDBACK_SHADER_WGSL).unwrap();
            graph.clear(&rs);
            let waited = graph.wait_for_media(Duration::from_secs(30));
            gpu.graph = Some(graph);
            gpu.step(&Default::default(), &Default::default(), &Default::default(), None, Some(Default::default()));
            let _ = rs.device.poll(wgpu::Maintain::Wait);
            let read = gpu.optical_readback.as_mut().unwrap();
            let (_, rx) = read.pending.take().unwrap();
            rx.recv().unwrap().unwrap();
            let image = read.buffer.slice(..).get_mapped_range().to_vec();
            read.buffer.unmap();
            (image, waited)
        };
        let at = |image: &[u8], x: usize, y: usize| -> [u8; 4] { image[(y * W + x) * 4..][..4].try_into().unwrap() };
        const RED: [u8; 4] = [255, 0, 0, 255];
        const GREEN: [u8; 4] = [0, 255, 0, 255];
        const BLUE: [u8; 4] = [0, 0, 255, 255];
        const NONE: [u8; 4] = [0; 4];
        let clips = vec![clip.clone()];
        let shown = |fit| Params { clip: Some(0), fit, ..Default::default() };
        // Fit: a 36×36 square from x = 14, transparent bars either side.
        let image = show(&mut gpu, clips.clone(), shown(Fit::Fit)).0;
        assert_eq!([at(&image, 13, 18), at(&image, 50, 18)], [NONE, NONE]);
        assert_eq!([at(&image, 20, 5), at(&image, 44, 5), at(&image, 20, 30)], [RED, GREEN, BLUE]);
        assert_eq!(at(&image, 44, 30)[3], 128);
        // Fill: 64×64 from y = −14, so the quarters meet at the frame's centre.
        let image = show(&mut gpu, clips.clone(), shown(Fit::Fill)).0;
        assert_eq!([at(&image, 0, 0), at(&image, 63, 0), at(&image, 0, 35)], [RED, GREEN, BLUE]);
        // Stretch fills the frame; Original is 16×16 at (24, 10).
        let image = show(&mut gpu, clips.clone(), shown(Fit::Stretch)).0;
        assert_eq!([at(&image, 0, 0), at(&image, 63, 0), at(&image, 0, 35)], [RED, GREEN, BLUE]);
        let image = show(&mut gpu, clips.clone(), shown(Fit::Original)).0;
        assert_eq!([at(&image, 23, 12), at(&image, 24, 10), at(&image, 39, 10), at(&image, 24, 25), at(&image, 40, 12)], [NONE, RED, GREEN, BLUE, NONE]);
        // Opaque ignores the picture's alpha.
        let image = show(&mut gpu, clips.clone(), Params { alpha: Alpha::Opaque, ..shown(Fit::Original) }).0;
        assert_eq!(at(&image, 39, 25), [255, 255, 255, 255]);
        // A missing file: the bus is transparent and waiting names the file.
        let gone = vec![Clip { path: dir.join("gone.png"), ..clip }];
        let (image, waited) = show(&mut gpu, gone, shown(Fit::Fit));
        assert!(waited.unwrap_err().contains("gone.png"));
        assert!(image.chunks_exact(4).all(|p| p == NONE));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A movie made by FFmpeg's `lavfi` source: `size` at `rate` for `seconds`, through `filters`.
    fn make_movie(path: &Path, size: &str, rate: &str, seconds: &str, filters: &str, codec: &[&str]) -> PathBuf {
        let source = format!("testsrc=s={size}:r={rate}:d={seconds}{filters}");
        let status = Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", &source])
            .args(codec)
            .arg(path)
            .status()
            .unwrap();
        assert!(status.success());
        path.to_path_buf()
    }

    /// Steps the graph at visual tick `tick` and reads the displayed bus back.
    fn show_tick(rs: &egui_wgpu::RenderState, gpu: &mut GpuPingPong, tick: u32) -> Vec<u8> {
        show_with(rs, gpu, &VisualUniforms { frame_index: tick, ..Default::default() })
    }

    fn show_with(rs: &egui_wgpu::RenderState, gpu: &mut GpuPingPong, uniforms: &VisualUniforms) -> Vec<u8> {
        gpu.step(uniforms, &Default::default(), &Default::default(), None, Some(Default::default()));
        let _ = rs.device.poll(wgpu::Maintain::Wait);
        let read = gpu.optical_readback.as_mut().unwrap();
        let (_, rx) = read.pending.take().unwrap();
        rx.recv().unwrap().unwrap();
        let image = read.buffer.slice(..).get_mapped_range().to_vec();
        read.buffer.unmap();
        image
    }

    #[test]
    #[ignore = "requires FFmpeg and a wgpu adapter"]
    fn movies_show_exact_frames_at_every_speed_end_and_seek() {
        let dir = std::env::temp_dir().join(format!("leviathan-movies-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Thirty frames at 24 fps, coded losslessly, each grey at eight times its number.
        let grey = make_movie(
            &dir.join("grey.mkv"),
            "16x16",
            "24",
            "1.25",
            ",format=rgb24,geq=r='N*8':g='N*8':b='N*8'",
            &["-c:v", "ffv1"],
        );
        let clip = probe(&grey).unwrap();
        assert_eq!((clip.width, clip.height, clip.frames, clip.rate), (16, 16, 30, Some([24, 1])));
        let rs = crate::gpu_view::tests::headless_render_state();
        let mut gpu = GpuPingPong::new(&rs, W as u32, H as u32);
        let apply = |gpu: &mut GpuPingPong, clip: &Clip, params: Params| {
            let mut cfg = Settings { width: W as u32, height: H as u32, half_float: false, output: 0, ..Default::default() };
            cfg.passes = vec![Pass { effect: Effect::Media, source: 0, delay: 1 }];
            cfg.clips = vec![clip.clone()];
            cfg.media[0] = Params { clip: Some(0), ..params };
            let mut graph = Graph::new(gpu, cfg, FEEDBACK_SHADER_WGSL).unwrap();
            graph.clear(&rs);
            graph.wait_for_media(Duration::from_secs(60)).unwrap();
            gpu.graph = Some(graph);
        };
        // The frame each tick shows, read from its grey level.
        let frames = |gpu: &mut GpuPingPong, params: Params, ticks: &[u32]| -> Vec<u32> {
            apply(gpu, &clip, Params { fit: Fit::Stretch, ..params });
            ticks
                .iter()
                .map(|&tick| {
                    let image = show_tick(&rs, gpu, tick);
                    let grey = image[0];
                    assert!(image.chunks_exact(4).all(|p| p == [grey, grey, grey, 255]), "tick {tick} isn't one flat grey");
                    assert_eq!(grey % 8, 0, "tick {tick} shows grey {grey}, between frames");
                    u32::from(grey / 8)
                })
                .collect()
        };
        let play = Params::default();
        // 3:2 cadence, a loop at 30 frames (tick 75), and tick 1,000 is frame 400 mod 30.
        assert_eq!(frames(&mut gpu, play, &[0, 1, 2, 3, 5, 8, 75, 1000]), [0, 0, 0, 1, 2, 3, 0, 10]);
        // Seeking: any order of ticks shows the same frames.
        assert_eq!(frames(&mut gpu, play, &[1000, 3, 75, 0, 8]), [10, 1, 0, 0, 3]);
        assert_eq!(frames(&mut gpu, Params { speed: -100, ..play }, &[0, 1, 3]), [0, 29, 28]);
        assert_eq!(frames(&mut gpu, Params { speed: 250, ends: Ends::Hold, ..play }, &[0, 28, 29, 100]), [0, 28, 29, 29]);
        // 250% of 24 fps is one frame a tick: In 10 to Out 13, back and forth.
        let bounce = Params { speed: 250, ends: Ends::PingPong, first: 10, last: Some(13), ..play };
        assert_eq!(frames(&mut gpu, bounce, &[0, 1, 2, 3, 4, 5, 6, 7, 8]), [10, 11, 12, 13, 12, 11, 10, 11, 12]);
        assert_eq!(frames(&mut gpu, Params { speed: 0, start: 5, ..play }, &[0, 500]), [5, 5]);
        assert_eq!(frames(&mut gpu, Params { resolution: Resolution::Quarter, first: 20, ..play }, &[0, 3]), [20, 21]);
        // Compact frames: a grey is luma alone, so every level comes back exactly.
        let compact = Params { compact: true, ..play };
        assert_eq!(frames(&mut gpu, compact, &[0, 1, 3, 75, 1000, 3]), [0, 0, 1, 0, 10, 1]);
        assert_eq!(frames(&mut gpu, Params { speed: -100, ..compact }, &[0, 1, 3]), [0, 29, 28]);
        // A lane places the frame instead of the clock, whatever the tick: Grid X at 0
        // shows In, at full shows Out.
        apply(&mut gpu, &clip, Params { fit: Fit::Stretch, position_lane: Some(5), glide: 0, first: 10, last: Some(13), speed: 400, ..play });
        let scrubbed: Vec<u8> = [(0.0, 0), (1.0, 500), (0.5, 3), (0.34, 9)]
            .iter()
            .map(|&(unit, tick)| {
                let uniforms = VisualUniforms { frame_index: tick, gate_energy: [0.0, unit, 0.0, 0.0], ..Default::default() };
                show_with(&rs, &mut gpu, &uniforms)[0] / 8
            })
            .collect();
        assert_eq!(scrubbed, [10, 13, 12, 11]);
        // With glide, a jump from In to Out scrubs: 250% of 24 fps is one frame a tick.
        apply(&mut gpu, &clip, Params { fit: Fit::Stretch, position_lane: Some(5), glide: 250, first: 10, last: Some(13), ..play });
        let glided: Vec<u8> = [0.0, 1.0, 1.0, 1.0, 1.0, 0.0]
            .iter()
            .map(|&unit| {
                let uniforms = VisualUniforms { gate_energy: [0.0, unit, 0.0, 0.0], ..Default::default() };
                show_with(&rs, &mut gpu, &uniforms)[0] / 8
            })
            .collect();
        assert_eq!(glided, [10, 11, 12, 13, 13, 12]);
        // The decode is shared across graphs while one holds it, and reports itself ready.
        let task = Params { clip: Some(0), fit: Fit::Stretch, ..play }.decode(&[clip.clone()], W as u32, H as u32).unwrap();
        apply(&mut gpu, &clip, Params { fit: Fit::Stretch, ..play });
        assert!(matches!(gpu.media.status(&task), Some(Status::Ready(frames)) if frames.len() == 30 * 16 * 16 * 4));
        let task = Params { clip: Some(0), fit: Fit::Stretch, compact: true, ..play }.decode(&[clip.clone()], W as u32, H as u32).unwrap();
        apply(&mut gpu, &clip, Params { fit: Fit::Stretch, compact: true, ..play });
        assert!(matches!(gpu.media.status(&task), Some(Status::Ready(frames)) if frames.len() == 30 * (16 * 16 + 2 * 8 * 8)));

        // Two renders of real footage, each decoded afresh, agree byte for byte.
        let street = make_movie(&dir.join("street.mp4"), "320x180", "24000/1001", "3", "", &["-c:v", "mpeg4", "-q:v", "4"]);
        let street = probe(&street).unwrap();
        assert_eq!((street.frames, street.rate), (72, Some([24_000, 1001])));
        let render = |gpu: &mut GpuPingPong| -> Vec<Vec<u8>> {
            gpu.media = Library::default();
            apply(gpu, &street, play);
            [0, 7, 61, 300].iter().map(|&tick| show_tick(&rs, gpu, tick)).collect()
        };
        let (first, second) = (render(&mut gpu), render(&mut gpu));
        assert!(first == second, "two renders differ");
        assert!(first[0] != first[2], "the movie doesn't move");
        // With Fit, 16:9 footage fills the 16:9 frame: no transparent bars.
        assert!(first[0].chunks_exact(4).all(|p| p[3] == 255));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    #[ignore = "requires FFmpeg"]
    fn seeking_to_a_late_in_gives_the_frames_of_a_decode_from_the_start() {
        let dir = std::env::temp_dir().join(format!("leviathan-seek-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Matroska's millisecond timestamps, an inter-coded NTSC movie with a keyframe every
        // twelve frames, and an MPEG-TS stream that starts three seconds in.
        let movies = [
            make_movie(&dir.join("intra.mkv"), "64x36", "30", "12", ",format=rgb24", &["-c:v", "ffv1"]),
            make_movie(&dir.join("gop.mp4"), "64x36", "24000/1001", "12", "", &["-c:v", "mpeg4", "-q:v", "2", "-g", "12"]),
            make_movie(&dir.join("late.ts"), "64x36", "25", "12", "", &["-c:v", "mpeg4", "-g", "25", "-output_ts_offset", "3"]),
        ];
        for movie in movies {
            let clip = probe(&movie).unwrap();
            // Compact frames too, at an odd size whose chroma planes round up.
            for (size, compact) in [([32, 18], false), ([31, 17], true)] {
                for first in [0, 100, 250] {
                    let task = Decode { path: clip.path.clone(), size, first, count: 20, rate: clip.rate, sequence: false, compact };
                    let read = decode_with(&task, &|_| true, false).unwrap();
                    assert_eq!(read.len() as u64, task.bytes(), "{} from {first}", movie.display());
                    assert!(decode_with(&task, &|_| true, true).unwrap() == read, "{} seeking to {first}", movie.display());
                }
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    #[ignore = "requires FFmpeg"]
    fn image_sequences_play_frame_for_frame_and_odd_names_open_as_stills() {
        let dir = std::env::temp_dir().join(format!("leviathan-sequence-{}", std::process::id())).join("shots 100%");
        std::fs::create_dir_all(&dir).unwrap();
        // Forty images numbered from 7, image N a grey of 5N.
        let pattern = dir.join("take_%04d.png").to_string_lossy().replace("100%", "100%%");
        let status = Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "color=black:s=16x16:r=24:d=2,format=rgb24,geq=r='N*5':g='N*5':b='N*5'"])
            .args(["-frames:v", "40", "-start_number", "7", &pattern])
            .status()
            .unwrap();
        assert!(status.success());
        let greys = |frames: &[u8]| frames.chunks(16 * 16 * 4).map(|f| f[0]).collect::<Vec<_>>();
        let (first, count) = sequence_around(&dir.join("take_0020.png")).unwrap();
        assert_eq!((first.file_name().unwrap().to_str(), count), (Some("take_0007.png"), 40));
        let clip = as_sequence(&first, count).unwrap();
        assert_eq!((clip.width, clip.height, clip.frames, clip.rate, clip.sequence), (16, 16, 40, Some([24, 1]), true));
        assert!(clip.validate().is_ok());
        for (rate, from) in [([24, 1], 0), ([24, 1], 30), ([12, 1], 30), ([30_000, 1001], 25)] {
            let task = Decode { path: clip.path.clone(), size: [16, 16], first: from, count: 40 - from, rate: Some(rate), sequence: true, compact: false };
            let read = decode_with(&task, &|_| true, false).unwrap();
            let want: Vec<u8> = (from..40).map(|i| (5 * i) as u8).collect();
            assert_eq!(greys(&read), want, "every image once, in order, at {rate:?} from {from}");
            assert!(decode_with(&task, &|_| true, true).unwrap() == read, "seeking at {rate:?} to {from}");
        }
        // A gap ends the run, and a decode that reaches it stops there.
        std::fs::remove_file(dir.join("take_0040.png")).unwrap();
        assert_eq!(sequence_around(&dir.join("take_0020.png")).map(|(_, n)| n), Some(33));
        assert_eq!(sequence_around(&dir.join("take_0045.png")).map(|(_, n)| n), Some(6));
        let task = Decode { path: clip.path.clone(), size: [16, 16], first: 0, count: 40, rate: Some([24, 1]), sequence: true, compact: false };
        assert_eq!(greys(&decode(&task, &|_| true).unwrap()).len(), 33);

        // Stills whose names look like patterns open as the one picture they are.
        for name in ["frame%d.png", "[draft].png", "100%.png"] {
            std::fs::copy(dir.join("take_0010.png"), dir.join(name)).unwrap();
            let still = probe(&dir.join(name)).unwrap();
            assert_eq!((still.width, still.height, still.frames, still.rate), (16, 16, 1, None), "{name}");
            let task = Decode { path: still.path.clone(), size: [16, 16], first: 0, count: 1, rate: None, sequence: false, compact: false };
            assert_eq!(greys(&decode(&task, &|_| true).unwrap()), [15], "{name}");
        }
        std::fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }

    #[test]
    #[ignore = "requires FFmpeg and a wgpu adapter"]
    fn compact_frames_keep_the_colours_of_full_frames() {
        let dir = std::env::temp_dir().join(format!("leviathan-compact-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Colour bars coded as 4:2:0: untagged SD, which plays as BT.601, and tagged
        // BT.709 at full range. Shown at their own size, the graph sees the middle of the
        // bars: mostly flat, saturated colour, where the wrong matrix would show.
        let bars = |name: &str, filters: &str, codec: &[&str]| {
            let path = dir.join(name);
            let source = format!("smptebars=s=256x144:r=24:d=1{filters}");
            let status = Command::new("ffmpeg").args(["-v", "error", "-y", "-f", "lavfi", "-i", &source]).args(codec).arg(&path).status().unwrap();
            assert!(status.success());
            path
        };
        let sd = bars("sd.mp4", "", &["-c:v", "mpeg4", "-q:v", "2", "-pix_fmt", "yuv420p"]);
        let hd = bars(
            "hd.mkv",
            ",scale=out_color_matrix=bt709:out_range=pc,format=yuvj420p",
            &["-c:v", "ffv1", "-colorspace", "bt709", "-color_range", "pc"],
        );
        let rs = crate::gpu_view::tests::headless_render_state();
        let mut gpu = GpuPingPong::new(&rs, W as u32, H as u32);
        for movie in [sd, hd] {
            let clip = probe(&movie).unwrap();
            let show = |gpu: &mut GpuPingPong, compact: bool| {
                let mut cfg = Settings { width: W as u32, height: H as u32, half_float: false, output: 0, ..Default::default() };
                cfg.passes = vec![Pass { effect: Effect::Media, source: 0, delay: 1 }];
                cfg.clips = vec![clip.clone()];
                cfg.media[0] = Params { clip: Some(0), fit: Fit::Original, compact, ..Default::default() };
                let mut graph = Graph::new(gpu, cfg, FEEDBACK_SHADER_WGSL).unwrap();
                graph.clear(&rs);
                graph.wait_for_media(Duration::from_secs(60)).unwrap();
                gpu.graph = Some(graph);
                show_tick(&rs, gpu, 30)
            };
            let full = show(&mut gpu, false);
            let compact = show(&mut gpu, true);
            assert!(compact.chunks_exact(4).all(|p| p[3] == 255), "compact frames are opaque");
            let diffs: Vec<i32> = full.chunks_exact(4).zip(compact.chunks_exact(4)).flat_map(|(a, b)| (0..3).map(move |i| (i32::from(a[i]) - i32::from(b[i])).abs())).collect();
            let mean = diffs.iter().sum::<i32>() as f64 / diffs.len() as f64;
            let mut sorted = diffs.clone();
            sorted.sort_unstable();
            let median = sorted[sorted.len() / 2];
            // Chroma at half size differs only along the edges between bars. The wrong
            // matrix would give a mean of 10 to 13 here, and a median of 3 to 12.
            assert!(mean < 3.0 && median <= 1, "{}: mean {mean:.2}, median {median}", movie.display());
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    #[ignore = "requires FFmpeg and a wgpu adapter"]
    fn streamed_movies_show_the_frames_of_held_ones() {
        let dir = std::env::temp_dir().join(format!("leviathan-stream-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // 240 frames at 24 fps, five blocks; frame N is red (N mod 32) × 8 and green (N / 32) × 8.
        let coded = make_movie(
            &dir.join("coded.mkv"),
            "16x16",
            "24",
            "10",
            ",format=rgb24,geq=r='mod(N,32)*8':g='floor(N/32)*8':b=0",
            &["-c:v", "ffv1"],
        );
        let clip = probe(&coded).unwrap();
        assert_eq!(clip.frames, 240);
        let rs = crate::gpu_view::tests::headless_render_state();
        let mut gpu = GpuPingPong::new(&rs, W as u32, H as u32);
        let apply = |gpu: &mut GpuPingPong, params: Params, export: bool| {
            let mut cfg = Settings { width: W as u32, height: H as u32, half_float: false, output: 0, ..Default::default() };
            cfg.passes = vec![Pass { effect: Effect::Media, source: 0, delay: 1 }];
            cfg.clips = vec![clip.clone()];
            cfg.media[0] = Params { clip: Some(0), fit: Fit::Stretch, ..params };
            let mut graph = Graph::new(gpu, cfg, FEEDBACK_SHADER_WGSL).unwrap();
            graph.clear(&rs);
            if export {
                graph.wait_for_media(Duration::from_secs(60)).unwrap();
            }
            gpu.graph = Some(graph);
        };
        let id = |image: &[u8]| -> Option<u32> {
            let first = &image[..4];
            assert!(image.chunks_exact(4).all(|p| p == first), "one flat colour");
            (first[3] == 255).then(|| u32::from(first[0]) / 8 + 32 * (u32::from(first[1]) / 8))
        };
        // The frames a bus shows over these uniforms, held in memory and streamed: the same
        // pictures, byte for byte, as an export sees them.
        let mut both = |params: Params, steps: &[VisualUniforms]| -> Vec<u32> {
            let mut shown = Vec::new();
            for stream in [false, true] {
                apply(&mut gpu, Params { stream, ..params }, true);
                shown.push(steps.iter().map(|u| show_with(&rs, &mut gpu, u)).collect::<Vec<_>>());
            }
            assert!(shown[0] == shown[1], "streamed frames differ from held ones");
            shown[1].iter().map(|image| id(image).unwrap()).collect()
        };
        let ticks = |ticks: &[u32]| ticks.iter().map(|&t| VisualUniforms { frame_index: t, ..Default::default() }).collect::<Vec<_>>();
        let play = Params::default();
        assert_eq!(both(play, &ticks(&[0, 100, 119, 120, 121, 300, 599, 600])), [0, 40, 47, 48, 48, 120, 239, 0]);
        // One frame a tick from In 30 to Out 149, across block edges and round the loop.
        let span = Params { speed: 250, first: 30, last: Some(149), ..play };
        assert_eq!(both(span, &ticks(&[0, 47, 48, 95, 96, 119, 120, 121])), [30, 77, 78, 125, 126, 149, 30, 31]);
        assert_eq!(both(Params { speed: -100, start: 200, ..play }, &ticks(&[0, 60, 120, 600])), [200, 176, 152, 200]);
        assert_eq!(both(Params { speed: 250, ends: Ends::PingPong, last: Some(99), ..play }, &ticks(&[0, 99, 100, 150, 197, 198])), [0, 99, 98, 48, 1, 0]);
        // A lane jumping across the clip, block to block.
        let lane = |unit: f32| VisualUniforms { gate_energy: [0.0, unit, 0.0, 0.0], ..Default::default() };
        let jumps: Vec<VisualUniforms> = [0.0, 1.0, 0.5, 0.2, 1.0].map(lane).to_vec();
        assert_eq!(both(Params { position_lane: Some(5), glide: 0, ..play }, &jumps), [0, 239, 120, 48, 239]);

        // Live, a jump to a block not yet loaded keeps the last frame up until it arrives,
        // and never shows another.
        apply(&mut gpu, Params { stream: true, ..play }, false);
        let until = |gpu: &mut GpuPingPong, tick: u32, want: u32, before: Option<u32>| {
            let deadline = Instant::now() + Duration::from_secs(20);
            loop {
                let got = id(&show_tick(&rs, gpu, tick));
                if got == Some(want) {
                    return;
                }
                assert_eq!(got, before, "while block {} loads", want / 48);
                assert!(Instant::now() < deadline, "frame {want} never arrived");
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        until(&mut gpu, 0, 0, None);
        until(&mut gpu, 500, 200, Some(0));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
