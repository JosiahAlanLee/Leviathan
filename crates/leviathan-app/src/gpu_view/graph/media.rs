//! Media: a still image as a source bus, after TouchDesigner's Movie File In TOP and
//! Jitter's `jit.movie` (see docs/MEDIA_INPUT.md; movies follow). FFmpeg decodes each
//! image once, at the size it is shown, on a worker thread. Clip paths come from
//! shared project files, so only regular local files reach FFmpeg, as `file:` URLs
//! under a file-only protocol whitelist, with no shell and with time limits.
use super::*;
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

/// The longest side FFmpeg is asked to decode.
pub(crate) const MAX_SIDE: u32 = 8192;
/// Files in one project's media list.
pub(super) const MAX_CLIPS: usize = 64;
const PROBE_TIME: Duration = Duration::from_secs(5);
const DECODE_TIME: Duration = Duration::from_secs(60);

/// One entry of the project's media list: a file and its size when last probed, so a
/// missing file still describes itself and lays out the same.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Clip {
    pub(crate) path: PathBuf,
    width: u32,
    height: u32,
}

impl Clip {
    pub(super) fn validate(&self) -> Result<(), String> {
        if self.path.as_os_str().is_empty()
            || !(1..=MAX_SIDE).contains(&self.width)
            || !(1..=MAX_SIDE).contains(&self.height)
        {
            return Err(format!("Invalid media entry {}", self.path.display()));
        }
        Ok(())
    }

    fn name(&self) -> String {
        self.path.file_name().map_or_else(|| self.path.display().to_string(), |n| n.to_string_lossy().into_owned())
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Params {
    /// An index into the media list; none shows transparent black.
    clip: Option<u8>,
    fit: Fit,
    alpha: Alpha,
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

impl Params {
    pub(super) fn validate(self, bus: usize, clips: &[Clip]) -> Result<(), String> {
        if self.clip.is_some_and(|clip| usize::from(clip) >= clips.len()) {
            return Err(format!("Bus {} shows a media entry that isn't in the project", LABELS[bus]));
        }
        Ok(())
    }

    fn clip(self, clips: &[Clip]) -> Option<&Clip> {
        clips.get(usize::from(self.clip?))
    }

    fn placement(self, clip: &Clip, width: u32, height: u32) -> Placement {
        placement(self.fit, [clip.width, clip.height], [width, height])
    }

    /// Bytes of the decoded picture on the GPU, counted against the graph's budget.
    pub(super) fn storage(self, clips: &[Clip], width: u32, height: u32) -> u64 {
        self.clip(clips).map_or(0, |clip| {
            let [w, h] = self.placement(clip, width, height).decode;
            u64::from(w) * u64::from(h) * 4
        })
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

    /// `only` says this is the graph's one Media bus, which takes a file dropped anywhere.
    pub(super) fn edit(&mut self, ui: &mut egui::Ui, bus: usize, only: bool, clips: &mut Vec<Clip>, library: &Library) {
        let id = ui.id().with(("media path", bus));
        let mut typed = ui.data_mut(|d| d.get_temp::<String>(id)).unwrap_or_default();
        let current = self.clip(clips).cloned();
        let opened = ui
            .horizontal_wrapped(|ui| {
                ui.label("File");
                let field = ui.add(egui::TextEdit::singleline(&mut typed).hint_text("Path to an image").desired_width(220.0));
                let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let open = ui.button("Open").on_hover_text("Or drop an image file here.").clicked() || enter;
                open.then(|| PathBuf::from(typed.trim()))
            })
            .inner;
        if let Some(error) = ui.data(|d| d.get_temp::<String>(id.with("error"))) {
            ui.colored_label(egui::Color32::LIGHT_RED, error);
        }
        if let Some(clip) = &current {
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("{} · {}×{}", clip.name(), clip.width, clip.height))
                    .on_hover_text(clip.path.display().to_string());
                match library.status(&clip.path) {
                    Some(Status::Loading) => {
                        ui.spinner();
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
            egui::ComboBox::from_id_salt(("media clip", bus))
                .width(200.0)
                .selected_text(current.as_ref().map_or("No file".into(), Clip::name))
                .show_ui(ui, |ui| {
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
        // A file dropped over this bus's settings opens here; shaders go to the shader loader.
        let dropped = (only || ui.rect_contains_pointer(ui.min_rect()))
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
        ui.data_mut(|d| d.insert_temp(id, typed));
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
fn run(mut command: Command, time: Duration, limit: u64) -> Result<Vec<u8>, String> {
    let tool = command.get_program().to_string_lossy().into_owned();
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Can't start {tool}: {e}. Media needs FFmpeg on the PATH."))?;
    let mut stdout = child.stdout.take().expect("piped");
    let mut stderr = child.stderr.take().expect("piped");
    let out = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        (&mut stdout).take(limit).read_to_end(&mut bytes).map(|_| bytes)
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
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{tool} took longer than {} s", time.as_secs()));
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

/// Reads a file's picture size, for the media list.
pub(super) fn probe(path: &Path) -> Result<Clip, String> {
    let path = local_file(path)?;
    let mut command = Command::new("ffprobe");
    command
        .args(["-v", "error", "-protocol_whitelist", "file", "-select_streams", "v:0"])
        .args(["-show_entries", "stream=width,height", "-of", "json"])
        .arg(file_url(&path));
    let json = run(command, PROBE_TIME, 64 * 1024)?;
    #[derive(Deserialize)]
    struct Probe {
        streams: Vec<Stream>,
    }
    #[derive(Deserialize)]
    struct Stream {
        width: u32,
        height: u32,
    }
    let probe: Probe = serde_json::from_slice(&json).map_err(|e| format!("Unexpected ffprobe output: {e}"))?;
    let stream = probe.streams.first().ok_or_else(|| format!("{} has no picture", path.display()))?;
    let clip = Clip { path, width: stream.width, height: stream.height };
    if !(1..=MAX_SIDE).contains(&clip.width) || !(1..=MAX_SIDE).contains(&clip.height) {
        return Err(format!("{} is {}×{}; the limit is {MAX_SIDE} pixels a side", clip.name(), clip.width, clip.height));
    }
    Ok(clip)
}

/// Decodes the first picture of a file as RGBA display values at `size`.
fn decode(path: &Path, [width, height]: [u32; 2]) -> Result<Vec<u8>, String> {
    let path = local_file(path)?;
    let bytes = u64::from(width) * u64::from(height) * 4;
    let mut command = Command::new("ffmpeg");
    command
        .args(["-nostdin", "-v", "error", "-protocol_whitelist", "file", "-i"])
        .arg(file_url(&path))
        .args(["-frames:v", "1", "-vf"])
        .arg(format!("scale={width}:{height}:flags=lanczos+accurate_rnd+full_chroma_int,format=rgba"))
        .args(["-f", "rawvideo", "pipe:1"]);
    let image = run(command, DECODE_TIME, bytes + 1)?;
    if image.len() as u64 != bytes {
        return Err(format!("FFmpeg returned {} bytes for a {width}×{height} picture", image.len()));
    }
    Ok(image)
}

pub(super) enum Status {
    Loading,
    Ready(Arc<Vec<u8>>),
    Failed(String),
}

pub(super) struct Entry {
    status: Mutex<Status>,
    done: Condvar,
}

impl Entry {
    fn finish(&self, result: Result<Vec<u8>, String>) {
        *self.status.lock().unwrap() = match result {
            Ok(image) => Status::Ready(Arc::new(image)),
            Err(e) => Status::Failed(e),
        };
        self.done.notify_all();
    }

    /// Waits until decoding ends; the error if it failed.
    fn wait(&self, until: Instant) -> Result<(), String> {
        let mut status = self.status.lock().unwrap();
        while matches!(*status, Status::Loading) {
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

/// Decoded pictures shared by every graph built from one viewport, so applying a graph
/// again doesn't decode its media again. Entries live while a graph holds them.
#[derive(Clone, Default)]
pub(crate) struct Library(Arc<Mutex<HashMap<(PathBuf, [u32; 2]), Weak<Entry>>>>);

impl Library {
    fn request(&self, path: &Path, size: [u32; 2]) -> Arc<Entry> {
        let mut entries = self.0.lock().unwrap();
        entries.retain(|_, entry| entry.strong_count() > 0);
        let key = (path.to_path_buf(), size);
        if let Some(entry) = entries.get(&key).and_then(Weak::upgrade) {
            return entry;
        }
        let entry = Arc::new(Entry { status: Mutex::new(Status::Loading), done: Condvar::new() });
        entries.insert(key, Arc::downgrade(&entry));
        let worker = entry.clone();
        let path = path.to_path_buf();
        let spawned = std::thread::Builder::new()
            .name("media decode".into())
            .spawn(move || worker.finish(decode(&path, size)));
        if let Err(e) = spawned {
            entry.finish(Err(e.to_string()));
        }
        entry
    }

    /// How the newest decode of this file is going, for the panel.
    pub(super) fn status(&self, path: &Path) -> Option<Status> {
        let entries = self.0.lock().unwrap();
        let entry = entries.iter().filter(|((p, _), _)| p == path).find_map(|(_, e)| e.upgrade())?;
        let status = entry.status.lock().unwrap();
        Some(match &*status {
            Status::Loading => Status::Loading,
            Status::Ready(image) => Status::Ready(image.clone()),
            Status::Failed(e) => Status::Failed(e.clone()),
        })
    }
}

/// A Media bus: its decoded picture on the GPU and the pass that places it.
pub(super) struct Stage {
    entry: Option<(Arc<Entry>, PathBuf)>,
    texture: wgpu::Texture,
    pub(super) picture: wgpu::TextureView,
    pipeline: wgpu::RenderPipeline,
    /// One per tick of the graph's period: the bus's inputs with the picture bound.
    pub(super) groups: Vec<wgpu::BindGroup>,
    uploaded: bool,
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
        let clip = params.clip(clips);
        let [w, h] = clip.map_or([1, 1], |clip| params.placement(clip, width, height).decode);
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
            entry: clip.map(|clip| (library.request(&clip.path, [w, h]), clip.path.clone())),
            texture,
            picture,
            pipeline: GpuPingPong::compile_pipeline(rs, layout, format, &params.shader(clips, width, height))?,
            groups: Vec::new(),
            uploaded: false,
        })
    }

    /// Waits for this bus's picture; the file and the error if it can't be read.
    pub(super) fn wait(&self, until: Instant) -> Result<(), String> {
        let Some((entry, path)) = &self.entry else { return Ok(()) };
        let name = path.display().to_string();
        entry.wait(until).map_err(|e| if e.contains(&name) { e } else { format!("{name}: {e}") })
    }

    pub(super) fn encode(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        view: &wgpu::TextureView,
        tick: usize,
        audio: &wgpu::BindGroup,
    ) {
        if !self.uploaded {
            if let Some((entry, _)) = &self.entry {
                if let Status::Ready(image) = &*entry.status.lock().unwrap() {
                    let size = self.texture.size();
                    queue.write_texture(
                        wgpu::TexelCopyTextureInfo {
                            texture: &self.texture,
                            mip_level: 0,
                            origin: wgpu::Origin3d::ZERO,
                            aspect: wgpu::TextureAspect::All,
                        },
                        image,
                        wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(size.width * 4),
                            rows_per_image: Some(size.height),
                        },
                        size,
                    );
                    self.uploaded = true;
                }
            }
        }
        draw(encoder, view, &self.pipeline, &self.groups[tick], audio, 3);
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
        cfg.clips.push(Clip { path: "/pictures/plate.png".into(), width: 1920, height: 1080 });
        cfg.media[0] = Params { clip: Some(0), fit: Fit::Fill, alpha: Alpha::Opaque };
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
            Clip { path: "".into(), width: 1, height: 1 },
            Clip { path: "a.png".into(), width: 0, height: 1 },
            Clip { path: "a.png".into(), width: 1, height: MAX_SIDE + 1 },
        ] {
            cfg.clips[0] = bad;
            assert!(cfg.plan().is_err());
        }
        cfg.clips = vec![Clip { path: "a.png".into(), width: 4, height: 4 }; MAX_CLIPS + 1];
        assert!(cfg.plan().is_err());
    }

    #[test]
    fn tidy_drops_unshown_entries_and_renumbers() {
        let clip = |name: &str| Clip { path: name.into(), width: 4, height: 4 };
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
            Clip { path: "/work/song/media/plate.png".into(), width: 4, height: 4 },
            Clip { path: "/elsewhere/sky.png".into(), width: 4, height: 4 },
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
        let clips = [Clip { path: "a.png".into(), width: 16, height: 9 }];
        for clip in [None, Some(0)] {
            for fit in [Fit::Fit, Fit::Fill, Fit::Stretch, Fit::Original] {
                for alpha in [Alpha::Keep, Alpha::Opaque] {
                    let source = Params { clip, fit, alpha }.shader(&clips, 64, 36);
                    let module = wgpu::naga::front::wgsl::parse_str(&source).unwrap_or_else(|e| panic!("{e}"));
                    wgpu::naga::valid::Validator::new(wgpu::naga::valid::ValidationFlags::all(), wgpu::naga::valid::Capabilities::empty())
                        .validate(&module)
                        .unwrap_or_else(|e| panic!("{e:?}"));
                    leviathan_gpu::validate_wgsl_contract(&source).unwrap();
                }
            }
        }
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
                egui::CentralPanel::default().show(ctx, |ui| params.edit(ui, 0, only, clips, &library));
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
        let shown = |fit| Params { clip: Some(0), fit, alpha: Alpha::Keep };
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
}
