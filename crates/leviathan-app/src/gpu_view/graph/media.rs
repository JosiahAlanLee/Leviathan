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
use std::sync::atomic::{AtomicU64, Ordering};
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
        Self { path: path.into(), width, height, frames: 1, rate: None }
    }

    pub(super) fn validate(&self) -> Result<(), String> {
        if self.path.as_os_str().is_empty()
            || !(1..=MAX_SIDE).contains(&self.width)
            || !(1..=MAX_SIDE).contains(&self.height)
            || !(1..=MAX_FRAMES).contains(&self.frames)
            || (self.frames > 1 && !self.rate.is_some_and(usable_rate))
        {
            return Err(format!("Invalid media entry {}", self.path.display()));
        }
        Ok(())
    }

    fn name(&self) -> String {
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
            text += &format!(" · {fps_text} fps · {} frames ({:.1} s)", self.frames, f64::from(self.frames) / fps);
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
}

fn frame_bytes([width, height]: [u32; 2]) -> u64 {
    u64::from(width) * u64::from(height) * 4
}

impl Decode {
    fn bytes(&self) -> u64 {
        u64::from(self.count) * frame_bytes(self.size)
    }
}

/// The distinct decodes the shown Media buses need, each with the first bus that needs it.
fn decodes(shown: impl IntoIterator<Item = (usize, Params)>, clips: &[Clip], width: u32, height: u32) -> Vec<(usize, Decode)> {
    let mut found: Vec<(usize, Decode)> = Vec::new();
    for (bus, params) in shown {
        if let Some(decode) = params.decode(clips, width, height) {
            if !found.iter().any(|(_, seen)| *seen == decode) {
                found.push((bus, decode));
            }
        }
    }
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
            "Media needs {} of memory, more than the {} limit. Lower the Resolution or shorten In–Out: bus {} takes {} for {}.",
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

    pub(super) fn decode(self, clips: &[Clip], width: u32, height: u32) -> Option<Decode> {
        let clip = self.clip(clips)?;
        let shown = self.placement(clip, width, height).decode;
        let (first, count) = self.span(clip);
        Some(Decode {
            path: clip.path.clone(),
            size: shown.map(|side| (side / self.resolution.divisor()).max(1)),
            first,
            count,
            rate: (clip.frames > 1).then(|| clip.rate()),
        })
    }

    /// Bytes of one decoded frame on the GPU, counted against the graph's budget.
    pub(super) fn storage(self, clips: &[Clip], width: u32, height: u32) -> u64 {
        self.decode(clips, width, height).map_or(0, |d| frame_bytes(d.size))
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
                let status = self.decode(clips, editing.size[0], editing.size[1]).and_then(|d| library.status(&d));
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
            self.edit_movie(ui, &clip);
        }
        if self.clip.is_some() {
            ui.horizontal_wrapped(|ui| {
                let mine = self.decode(clips, editing.size[0], editing.size[1]).map_or(0, |d| d.bytes());
                let over = editing.used > u64::from(*editing.limit_mib) << 20;
                let text = format!("Memory: {} here, {} for all media, of", size_text(mine), size_text(editing.used));
                if over {
                    ui.colored_label(egui::Color32::LIGHT_RED, text);
                } else {
                    ui.label(text);
                }
                ui.add(egui::DragValue::new(&mut *editing.limit_mib).range(MEMORY_MIB).speed(16).suffix(" MiB"))
                    .on_hover_text("Memory every clip's decoded frames share. Lower the Resolution or shorten In–Out to fit more.");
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

    fn edit_movie(&mut self, ui: &mut egui::Ui, clip: &Clip) {
        let end = clip.frames - 1;
        ui.horizontal_wrapped(|ui| {
            ui.label("Resolution");
            for (resolution, hint) in [
                (Resolution::Full, "Decoded at the size it's shown"),
                (Resolution::Half, "Half the width and height: four times the frames in the same memory"),
                (Resolution::Quarter, "A quarter of the width and height: sixteen times the frames"),
            ] {
                ui.selectable_value(&mut self.resolution, resolution, format!("{resolution:?}")).on_hover_text(hint);
            }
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
    }
}

/// Adds a clip to the media list, or finds the same file already there.
fn add(clips: &mut Vec<Clip>, clip: Clip) -> Result<u8, String> {
    if let Some(i) = clips.iter().position(|c| c.path == clip.path) {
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
        .args(["-show_streams", "-show_format", "-of", "json"])
        .arg(file_url(path));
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
    let clip = Clip { path, width: width as u32, height: height as u32, frames: frames as u32, rate };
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
fn decode(task: &Decode, going: &dyn Fn(u64) -> bool) -> Result<Vec<u8>, String> {
    decode_with(task, going, true)
}

fn decode_with(task: &Decode, going: &dyn Fn(u64) -> bool, seek: bool) -> Result<Vec<u8>, String> {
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
        filters.push(format!("fps={num}/{den}:start_time={:.6}", source.start));
        filters.push(format!("trim=start_frame={}:end_frame={}", task.first, u64::from(task.first) + u64::from(task.count)));
    }
    let mut scale = format!("scale={width}:{height}:flags=lanczos+accurate_rnd+full_chroma_int:in_color_matrix={}", source.matrix);
    if let Some(range) = source.range {
        scale += &format!(":in_range={range}");
    }
    filters.push(scale);
    filters.push("format=rgba".into());
    command
        .arg("-i")
        .arg(file_url(&path))
        .args(["-map", "0:v:0", "-vf"])
        .arg(filters.join(","))
        .args(["-frames:v", &task.count.to_string(), "-f", "rawvideo", "pipe:1"]);
    let frames = run(command, DECODE_TIME, task.bytes() + 1, going)?;
    let got = frames.len() as u64;
    if got == 0 || got % frame_bytes(task.size) != 0 || got > task.bytes() {
        return Err(format!("FFmpeg returned {got} bytes for {width}×{height} frames"));
    }
    Ok(frames)
}

pub(super) enum Status {
    /// The part decoded so far.
    Loading(f32),
    /// Every frame, one after another.
    Ready(Arc<Vec<u8>>),
    Failed(String),
}

pub(super) struct Entry {
    status: Mutex<Status>,
    done: Condvar,
    arrived: AtomicU64,
    bytes: u64,
}

impl Entry {
    fn finish(&self, result: Result<Vec<u8>, String>) {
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

/// A Media bus: its clip's frames, the one on the GPU, and the pass that places it.
pub(super) struct Stage {
    entry: Option<(Arc<Entry>, PathBuf)>,
    frames: Option<Arc<Vec<u8>>>,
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
        let texture = rs.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("media picture"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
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
    pub(super) fn wait(&self, until: Instant) -> Result<(), String> {
        let Some((entry, path)) = &self.entry else { return Ok(()) };
        let name = path.display().to_string();
        entry.wait(until).map_err(|e| if e.contains(&name) { e } else { format!("{name}: {e}") })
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
        if let Some(frames) = &self.frames {
            let size = self.texture.size();
            let bytes = frame_bytes([size.width, size.height]) as usize;
            let count = (frames.len() / bytes) as u32;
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
            if self.shown != Some(frame) {
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &self.texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    &frames[frame as usize * bytes..][..bytes],
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(size.width * 4),
                        rows_per_image: Some(size.height),
                    },
                    size,
                );
                self.shown = Some(frame);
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
        ] {
            cfg.clips[0] = bad;
            assert!(cfg.plan().is_err());
        }
        cfg.clips = vec![Clip::still("a.png", 4, 4); MAX_CLIPS + 1];
        assert!(cfg.plan().is_err());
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
        assert!(error.contains("1.2 GiB"), "{error}");
        cfg.media_memory_mib = 2048;
        assert!(cfg.plan().is_ok());
        let saved = serde_json::to_string(&cfg).unwrap();
        assert!(saved.contains(r#""media_memory_mib":2048"#));
        assert_eq!(serde_json::from_str::<Settings>(&saved).unwrap(), cfg);
        cfg.media_memory_mib = 10;
        assert!(cfg.plan().unwrap_err().contains("memory limit"));
        assert!(!serde_json::to_string(&Settings::default()).unwrap().contains("media_memory"));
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
        let frame = |files: Vec<egui::DroppedFile>, only: bool, params: &mut Params, clips: &mut Vec<Clip>| {
            let _ = ctx.run(egui::RawInput { dropped_files: files, ..Default::default() }, |ctx| {
                let mut limit = DEFAULT_MEMORY_MIB;
                let mut editing = Editing { clips, library: &library, only, limit_mib: &mut limit, used: 0, size: [64, 36] };
                egui::CentralPanel::default().show(ctx, |ui| params.edit(ui, 0, &mut editing));
            });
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
            for first in [0, 100, 250] {
                let task = Decode { path: clip.path.clone(), size: [32, 18], first, count: 20, rate: clip.rate };
                let read = decode_with(&task, &|_| true, false).unwrap();
                assert_eq!(read.len() as u64, task.bytes(), "{} from {first}", movie.display());
                assert!(decode_with(&task, &|_| true, true).unwrap() == read, "{} seeking to {first}", movie.display());
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
