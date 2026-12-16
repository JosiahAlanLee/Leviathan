//! Audio passes: draw the `audio_spectra` texture (spectrum, triggered trace, spectrogram
//! history) as a picture, like TouchDesigner's CHOP to TOP or Jitter's `jit.catch~`. They are
//! white, or warm and cool for stereo, so Process can colour them. Settings are enum names
//! and bounded integers; no shader text comes from a project.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Kind {
    Spectrum,
    Spectrogram,
    Scope,
    Vectorscope,
}
use Kind::*;

pub(super) const ALL: [Kind; 4] = [Spectrum, Spectrogram, Scope, Vectorscope];

/// The trace has 512 points, so 511 segments of six vertices each.
const SEGMENT_VERTICES: u32 = 511 * 6;

impl Kind {
    /// Scope draws a second stroke for the right channel in stereo.
    pub(super) fn vertices(self) -> u32 {
        match self {
            Scope => 2 * SEGMENT_VERTICES,
            Vectorscope => SEGMENT_VERTICES,
            Spectrum | Spectrogram => 3,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Channel {
    #[default]
    Mid,
    Left,
    Right,
    /// Left above the centre, right below it.
    Stereo,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Style {
    #[default]
    Fill,
    Line,
    Bars,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Params {
    channel: Channel,
    style: Style,
    /// Spectrum grows both ways from the centre.
    mirror: bool,
    /// Spectrum draws mid's slowly falling peak as a line.
    peaks: bool,
    bars: u8,
    low_hz: u16,
    high_hz: u16,
    floor_db: i8,
    ceiling_db: i8,
    gain_pct: u16,
    thickness: u8,
    /// Vectorscope plots left against right instead of side against mid.
    lissajous: bool,
    /// Spectrogram shows this many visual frames, newest at the bottom.
    frames: u16,
    /// Spectrum levels take at least this many frames to climb the full height; 0 is instant.
    rise: u8,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            channel: Channel::Mid,
            style: Style::Fill,
            mirror: false,
            peaks: true,
            bars: 48,
            low_hz: 30,
            high_hz: 16_000,
            floor_db: -72,
            ceiling_db: -6,
            gain_pct: 100,
            thickness: 2,
            lissajous: false,
            frames: 240,
            rise: 10,
        }
    }
}

pub(super) fn defaults(params: &[Params; BUSES]) -> bool {
    *params == [Params::default(); BUSES]
}

impl Params {
    pub(super) fn validate(self) -> Result<(), String> {
        if !(8..=128).contains(&self.bars)
            || !(20..=5_000).contains(&self.low_hz)
            || !(200..=20_000).contains(&self.high_hz)
            || u32::from(self.low_hz) * 2 > u32::from(self.high_hz)
            || !(-100..=-12).contains(&self.floor_db)
            || !(-60..=0).contains(&self.ceiling_db)
            || self.floor_db + 12 > self.ceiling_db
            || !(10..=1_000).contains(&self.gain_pct)
            || !(1..=16).contains(&self.thickness)
            || !(16..=256).contains(&self.frames)
            || self.rise > 30
        {
            return Err("Audio pass parameter outside supported range".into());
        }
        Ok(())
    }

    pub(super) fn edit(&mut self, ui: &mut egui::Ui, kind: Kind) {
        ui.horizontal_wrapped(|ui| {
            if kind != Vectorscope {
                ui.label("Channel");
                for (choice, label) in [
                    (Channel::Mid, "Mid"),
                    (Channel::Left, "Left"),
                    (Channel::Right, "Right"),
                    (Channel::Stereo, "Stereo"),
                ] {
                    ui.selectable_value(&mut self.channel, choice, label);
                }
            } else {
                ui.selectable_value(&mut self.lissajous, false, "Mid/Side")
                    .on_hover_text("Mono is a vertical line; wide sound spreads sideways.");
                ui.selectable_value(&mut self.lissajous, true, "Left/Right")
                    .on_hover_text("Left across, right up: mono is a diagonal.");
            }
        });
        if kind == Spectrum {
            ui.horizontal_wrapped(|ui| {
                for (choice, label) in [(Style::Fill, "Fill"), (Style::Line, "Line"), (Style::Bars, "Bars")] {
                    ui.selectable_value(&mut self.style, choice, label);
                }
                if self.style == Style::Bars {
                    ui.add(egui::DragValue::new(&mut self.bars).range(8..=128).prefix("Bars "));
                }
                if self.channel != Channel::Stereo {
                    ui.checkbox(&mut self.mirror, "Mirror");
                }
                ui.checkbox(&mut self.peaks, "Peaks");
                ui.add(egui::DragValue::new(&mut self.rise).range(0..=30).prefix("Rise ").suffix(" frames")).on_hover_text(
                    "Frames a level takes to climb the full height. A slow rise keeps a bright fill \
                     from flashing on kicks and entrances; 0 follows the analyser exactly.",
                );
            });
        }
        if matches!(kind, Spectrum | Spectrogram) {
            ui.horizontal_wrapped(|ui| {
                ui.add(egui::DragValue::new(&mut self.low_hz).range(20..=5_000).prefix("Low ").suffix(" Hz"));
                ui.add(egui::DragValue::new(&mut self.high_hz).range(200..=20_000).prefix("High ").suffix(" Hz"));
                self.high_hz = self.high_hz.max(self.low_hz.saturating_mul(2).min(20_000));
                ui.add(egui::DragValue::new(&mut self.floor_db).range(-100..=-12).prefix("Floor ").suffix(" dB"));
                ui.add(egui::DragValue::new(&mut self.ceiling_db).range(-60..=0).prefix("Ceiling ").suffix(" dB"));
                self.ceiling_db = self.ceiling_db.max(self.floor_db + 12);
                if kind == Spectrogram {
                    ui.add(egui::DragValue::new(&mut self.frames).range(16..=256).prefix("Length ").suffix(" frames"))
                        .on_hover_text("At 60 frames a second, 240 frames is four seconds.");
                }
            });
        } else {
            ui.horizontal_wrapped(|ui| {
                ui.add(egui::DragValue::new(&mut self.gain_pct).range(10..=1_000).prefix("Gain ").suffix("%"));
            });
        }
        if kind != Spectrogram && (kind != Spectrum || self.style == Style::Line) {
            ui.add(egui::DragValue::new(&mut self.thickness).range(1..=16).prefix("Thickness ").suffix(" px"));
        }
    }

    pub(super) fn shader(self, kind: Kind) -> String {
        let header = format!(
            "{HEADER}
const channel = {channel}u;
const style = {style}u;
const mirror = {mirror};
const peaks = {peaks};
const bars = {bars}.0;
const low_hz = {low}.0;
const high_hz = {high}.0;
const floor_db = {floor}.0;
const ceiling_db = {ceiling}.0;
const gain = {gain}.0 / 100.0;
const thickness = {thickness}.0;
const lissajous = {lissajous};
const frames = {frames}.0;
const rise = {rise}u;
",
            channel = self.channel as u32,
            style = self.style as u32,
            mirror = self.mirror && self.channel != Channel::Stereo,
            peaks = self.peaks,
            bars = self.bars,
            low = self.low_hz,
            high = self.high_hz,
            floor = self.floor_db,
            ceiling = self.ceiling_db,
            gain = self.gain_pct,
            thickness = self.thickness,
            lissajous = self.lissajous,
            frames = self.frames,
            rise = self.rise,
        );
        // Module-scope WGSL declarations may come in any order.
        match kind {
            Spectrum => header + SPECTRUM,
            Spectrogram => header + SPECTROGRAM,
            Scope => header + SCOPE + STROKE,
            Vectorscope => header + VECTORSCOPE + STROKE,
        }
    }
}

const HEADER: &str = r#"
struct Visual {
    beat: f32, zoom: f32, roll: f32, feedback: f32,
    gates: vec4f, pitch: vec4f,
    word: u32, frame: u32, width: f32, height: f32,
}
@group(0) @binding(0) var<uniform> u: Visual;
@group(0) @binding(2) var linear_filter: sampler;
@group(1) @binding(2) var audio_spectra: texture_2d<f32>;
const ROWS = 258.0;
const HISTORY = 256u;
const WARM = vec3f(1.0, 0.74, 0.46);
const COOL = vec3f(0.48, 0.8, 1.0);

fn size() -> vec2f {
    return max(vec2f(1.0), vec2f(u.width, u.height));
}
// Screen x, 0..1, to a texel x: bands run from 20 Hz to 20 kHz logarithmically.
fn band(x: f32) -> f32 {
    let hz = low_hz * pow(high_hz / low_hz, clamp(x, 0.0, 1.0));
    return log2(hz / 20.0) / log2(1000.0);
}
// Stored levels are 0..1 for -100..0 dBFS. Show floor..ceiling as 0..1.
fn shown(level: vec4f) -> vec4f {
    return clamp((level * 100.0 - 100.0 - floor_db) / (ceiling_db - floor_db), vec4f(0.0), vec4f(1.0));
}
// The spectrum `age` frames ago, sampled at a row centre so rows never blend.
fn history(x: f32, age: u32) -> vec4f {
    let head = u32(textureLoad(audio_spectra, vec2i(0, 1), 0).a + 0.5);
    let row = 2u + (head + HISTORY - min(age, HISTORY - 1u)) % HISTORY;
    return textureSampleLevel(audio_spectra, linear_filter, vec2f(band(x), (f32(row) + 0.5) / ROWS), 0.0);
}
// Shown levels, climbing at most 1/rise of the height a frame: the least of each recent
// level plus the climb allowed since. Levels fall as the analyser does.
fn spectrum_at(x: f32) -> vec4f {
    var level = shown(textureSampleLevel(audio_spectra, linear_filter, vec2f(band(x), 0.5 / ROWS), 0.0));
    for (var k = 1u; k < rise; k++) {
        level = min(level, shown(history(x, k)) + f32(k) / f32(rise));
    }
    return level;
}
fn pick(levels: vec4f, which: u32) -> f32 {
    if which == 1u { return levels.r; }
    if which == 2u { return levels.g; }
    return levels.b;
}
// One trace point: left, right and mid, full scale 1.
fn trace(i: u32) -> vec3f {
    return textureLoad(audio_spectra, vec2i(i32(min(i, 511u)), 1), 0).rgb;
}
"#;

const SPECTRUM: &str = r#"
@vertex fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let p = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4f(p * 2.0 - 1.0, 0.0, 1.0);
}
// Coverage of a level drawn from the base up, with a one-pixel soft edge. A line measures
// its distance across the slope to the next pixel's level, so steep edges keep their width.
fn shape(x: f32, y: f32, height: f32, next: f32, pixel: f32) -> f32 {
    if style == 1u {
        let slope = (next - height) / pixel;
        let distance = abs(y - height) / pixel / sqrt(1.0 + slope * slope);
        return 1.0 - smoothstep(0.5 * thickness - 0.5, 0.5 * thickness + 0.5, distance);
    }
    if style == 2u {
        let cell = fract(x * bars);
        if cell < 0.12 || cell > 0.88 { return 0.0; }
    }
    return select(0.0, clamp((height - y) / pixel + 0.5, 0.0, 1.0), height > 0.0);
}
@fragment fn fs_main(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let uv = pos.xy / size();
    var x = uv.x;
    if style == 2u { x = (floor(x * bars) + 0.5) / bars; }
    var y = 1.0 - uv.y;
    var pixel = 1.0 / size().y;
    var which = channel;
    var colour = vec3f(1.0);
    if channel == 3u {
        // Left grows up from the centre, right grows down.
        if y >= 0.5 { which = 1u; colour = WARM; } else { which = 2u; colour = COOL; }
    }
    if channel == 3u || mirror {
        y = abs(y - 0.5) * 2.0;
        pixel = 2.0 * pixel;
    }
    let levels = spectrum_at(x);
    let height = pick(levels, which);
    let next = pick(spectrum_at(x + 1.0 / size().x), which);
    var light = shape(uv.x, y, height, next, pixel);
    if peaks && channel != 3u && levels.a > 0.002 {
        light = max(light, 0.6 * (1.0 - smoothstep(0.5, 1.5, abs(y - levels.a) / pixel)));
    }
    return vec4f(colour * light, 1.0);
}
"#;

const SPECTROGRAM: &str = r#"
@vertex fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let p = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4f(p * 2.0 - 1.0, 0.0, 1.0);
}
// Frequency across, time up: the newest frame is at the bottom.
@fragment fn fs_main(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let uv = pos.xy / size();
    let age = clamp(1.0 - uv.y, 0.0, 1.0) * (frames - 1.0);
    let older = min(u32(age) + 1u, u32(frames) - 1u);
    let levels = shown(mix(history(uv.x, u32(age)), history(uv.x, older), fract(age)));
    if channel == 3u {
        return vec4f(min(vec3f(1.0), levels.r * WARM + levels.g * COOL), 1.0);
    }
    return vec4f(vec3f(pick(levels, channel)), 1.0);
}
"#;

const STROKE: &str = r#"
struct Stroke {
    @builtin(position) position: vec4f,
    @location(0) colour: vec3f,
    @location(1) across: f32,
}
// A ribbon between two points in centred pixels, thickness wide at 720 lines.
fn ribbon(a: vec2f, b: vec2f, k: u32, colour: vec3f) -> Stroke {
    let delta = b - a;
    let normal = vec2f(-delta.y, delta.x) / max(length(delta), 0.0001);
    let side = select(-1.0, 1.0, k == 1u || k == 4u || k == 5u);
    let half_width = max(0.75, 0.5 * thickness * size().y / 720.0) + 0.5;
    let p = select(a, b, k == 2u || k == 3u || k == 5u) + normal * side * half_width;
    var out: Stroke;
    out.position = vec4f(2.0 * p / size(), 0.0, 1.0);
    out.colour = colour;
    out.across = side;
    return out;
}
@fragment fn fs_main(in: Stroke) -> @location(0) vec4f {
    return vec4f(in.colour * (1.0 - smoothstep(0.55, 1.0, abs(in.across))), 1.0);
}
"#;

const SCOPE: &str = r#"
@vertex fn vs_main(@builtin(vertex_index) v: u32) -> Stroke {
    let right = v >= 3066u;
    let i = v % 3066u;
    let s = i / 6u;
    let k = i % 6u;
    var which = channel;
    var centre = 0.0;
    var scale = 0.5 * gain * size().y;
    var colour = vec3f(1.0);
    if channel == 3u {
        which = select(1u, 2u, right);
        centre = select(0.25, -0.25, right) * size().y;
        scale = 0.5 * scale;
        colour = select(WARM, COOL, right);
    } else if right {
        // Only stereo draws the second stroke.
        return ribbon(vec2f(0.0), vec2f(0.0), 0u, vec3f(0.0));
    }
    let a = trace(s);
    let b = trace(s + 1u);
    let pa = vec2f((f32(s) / 511.0 - 0.5) * size().x, centre + scale * pick(vec4f(a, 0.0), which));
    let pb = vec2f((f32(s + 1u) / 511.0 - 0.5) * size().x, centre + scale * pick(vec4f(b, 0.0), which));
    return ribbon(pa, pb, k, colour);
}
"#;

const VECTORSCOPE: &str = r#"
fn plot(t: vec3f) -> vec2f {
    let scale = 0.5 * gain * size().y;
    if lissajous { return vec2f(t.r, t.g) * scale; }
    // Side across, mid up, so mono stands upright.
    return vec2f(t.r - t.g, t.r + t.g) * 0.70710678 * scale;
}
@vertex fn vs_main(@builtin(vertex_index) v: u32) -> Stroke {
    let s = v / 6u;
    return ribbon(plot(trace(s)), plot(trace(s + 1u)), v % 6u, vec3f(1.0));
}
"#;

impl Kind {
    pub(super) fn label(self) -> &'static str {
        match self {
            Spectrum => "Spectrum",
            Spectrogram => "Spectrogram",
            Scope => "Scope",
            Vectorscope => "Vectorscope",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use leviathan_gpu::{AudioScopeSnapshot, SPECTRUM_BANDS};

    #[test]
    fn audio_settings_default_validate_and_round_trip() {
        let mut cfg = Settings::default();
        assert!(!serde_json::to_string(&cfg).unwrap().contains("audio"));
        cfg.passes[1] = Pass { effect: Effect::Audio(Spectrogram), source: 0, delay: 1 };
        cfg.audio[1] = Params { channel: Channel::Stereo, low_hz: 40, floor_db: -90, ..Default::default() };
        let saved = serde_json::to_string(&cfg).unwrap();
        assert!(saved.contains(r#""Audio":"Spectrogram""#) && saved.contains(r#""channel":"Stereo""#));
        assert_eq!(serde_json::from_str::<Settings>(&saved).unwrap(), cfg);
        assert!(cfg.plan().is_ok());
        let partial: Params = serde_json::from_str(r#"{"style":"Bars","bars":64}"#).unwrap();
        assert_eq!(partial, Params { style: Style::Bars, bars: 64, ..Default::default() });
        assert!(serde_json::from_str::<Params>(r#"{"shader":"x"}"#).is_err());
        for bad in [
            Params { bars: 7, ..Default::default() },
            Params { low_hz: 19, ..Default::default() },
            Params { low_hz: 5_000, high_hz: 9_999, ..Default::default() },
            Params { high_hz: 20_001, ..Default::default() },
            Params { floor_db: -101, ..Default::default() },
            Params { floor_db: -20, ceiling_db: -10, ..Default::default() },
            Params { ceiling_db: 1, ..Default::default() },
            Params { gain_pct: 9, ..Default::default() },
            Params { thickness: 0, ..Default::default() },
            Params { thickness: 17, ..Default::default() },
            Params { frames: 15, ..Default::default() },
            Params { frames: 257, ..Default::default() },
            Params { rise: 31, ..Default::default() },
        ] {
            assert!(bad.validate().is_err(), "{bad:?}");
            cfg.audio[1] = bad;
            assert!(cfg.plan().is_err());
        }
    }

    fn frame(gpu: &mut GpuPingPong, scope: &AudioScopeSnapshot) -> Vec<u8> {
        gpu.step(
            &VisualUniforms { width: gpu.width as f32, height: gpu.height as f32, ..Default::default() },
            &Default::default(),
            scope,
            None,
            Some(Default::default()),
        );
        let _ = gpu.render_state.device.poll(wgpu::Maintain::Wait);
        let read = gpu.optical_readback.as_mut().unwrap();
        let (_, rx) = read.pending.take().unwrap();
        rx.recv().unwrap().unwrap();
        let bytes = read.buffer.slice(..).get_mapped_range().to_vec();
        read.buffer.unmap();
        bytes
    }

    fn step(gpu: &mut GpuPingPong, scope: &AudioScopeSnapshot) {
        gpu.step(
            &VisualUniforms { width: gpu.width as f32, height: gpu.height as f32, ..Default::default() },
            &Default::default(),
            scope,
            None,
            None,
        );
    }

    fn lit(image: &[u8], x: usize, y: usize) -> u8 {
        image[(y * 256 + x) * 4]
    }

    fn install(rs: &egui_wgpu::RenderState, gpu: &mut GpuPingPong, kind: Kind, params: Params) {
        let mut cfg = Settings { width: 256, height: 144, output: 0, ..Default::default() };
        cfg.passes[0] = Pass { effect: Effect::Audio(kind), source: 0, delay: 1 };
        cfg.audio[0] = params;
        let mut graph = Graph::new(gpu, cfg, TRANSFER).unwrap();
        graph.clear(rs);
        gpu.graph = Some(graph);
    }

    #[test]
    #[ignore = "requires a wgpu adapter"]
    fn audio_passes_draw_where_the_sound_is() {
        let rs = crate::gpu_view::tests::headless_render_state();
        let mut gpu = GpuPingPong::new(&rs, 256, 144);
        // Full-scale bands around 1 kHz, about 0.4 octave wide (one band is narrower than a
        // pixel at this width): on a 30 Hz..16 kHz axis 1 kHz sits 55.85% across.
        let mut tone = AudioScopeSnapshot::default();
        let band = (0..SPECTRUM_BANDS).min_by_key(|&b| (leviathan_gpu::spectra::band_centre_hz(b) - 1_000.0).abs() as u32).unwrap();
        for level in &mut tone.spectrum[band - 10..=band + 10] {
            *level = [65_535, 0, 65_535, 65_535];
        }
        let column = (0.5585_f32 * 256.0) as usize;
        // From silence, a rise of 4 frames climbs a quarter of the height a frame.
        install(&rs, &mut gpu, Spectrum, Params { rise: 4, peaks: false, ..Default::default() });
        gpu.spectra.clear();
        let heights: Vec<usize> = (0..5)
            .map(|_| {
                let image = frame(&mut gpu, &tone);
                (0..144).filter(|&y| lit(&image, column, y) > 128).count()
            })
            .collect();
        for (height, expected) in heights.iter().zip([36, 72, 108, 144, 144]) {
            assert!(height.abs_diff(expected) <= 2, "{heights:?}");
        }
        // It falls as the analyser does, at once.
        let image = frame(&mut gpu, &AudioScopeSnapshot::default());
        assert_eq!(lit(&image, column, 140), 0);
        install(&rs, &mut gpu, Spectrum, Params { rise: 0, ..Default::default() });
        let image = frame(&mut gpu, &tone);
        assert!(lit(&image, column, 140) > 200 && lit(&image, column, 4) > 200, "the column is full height");
        assert!(lit(&image, 20, 140) == 0 && lit(&image, 230, 140) == 0, "elsewhere is silent");
        // Stereo: left (red here) grows up from the centre and right is silent.
        install(&rs, &mut gpu, Spectrum, Params { channel: Channel::Stereo, rise: 0, ..Default::default() });
        let image = frame(&mut gpu, &tone);
        assert!(lit(&image, column, 40) > 200 && lit(&image, column, 110) == 0);
        // Spectrogram over 16 frames: three frames of tone across the end of the history
        // ring, then three of silence. The newest is at the bottom, so the tone shows a
        // few rows up from it.
        install(&rs, &mut gpu, Spectrogram, Params { frames: 16, ..Default::default() });
        let silence = AudioScopeSnapshot::default();
        gpu.spectra.clear();
        for _ in 0..254 {
            step(&mut gpu, &silence);
        }
        for scope in [&tone, &tone, &tone, &silence, &silence] {
            step(&mut gpu, scope);
        }
        let image = frame(&mut gpu, &silence);
        let row = |age: f32| (144.0 * (1.0 - age / 15.0)) as usize;
        assert!(lit(&image, column, row(4.0)) > 200, "tone rows");
        assert!(lit(&image, column, row(6.5)) < 40 && lit(&image, column, row(1.0)) < 40, "silent rows");
        assert!(lit(&image, 20, row(4.0)) == 0);
        // Scope: a half-scale sine peaks a quarter of the height from the centre.
        let mut sine = AudioScopeSnapshot::default();
        for (i, point) in sine.trace.iter_mut().enumerate() {
            let v = (0.5 * (std::f32::consts::TAU * 4.0 * i as f32 / 511.0).sin() * 16_384.0) as i16;
            *point = [v, v];
        }
        install(&rs, &mut gpu, Scope, Params::default());
        let image = frame(&mut gpu, &sine);
        let rows: Vec<usize> = (0..144).filter(|&y| (0..256).any(|x| lit(&image, x, y) > 128)).collect();
        assert!(rows.first().is_some_and(|&y| (34..=38).contains(&y)), "top {:?}", rows.first());
        assert!(rows.last().is_some_and(|&y| (105..=109).contains(&y)), "bottom {:?}", rows.last());
        // Vectorscope: mono stands upright in mid/side and lies on the diagonal in left/right.
        install(&rs, &mut gpu, Vectorscope, Params::default());
        let image = frame(&mut gpu, &sine);
        let columns: Vec<usize> = (0..256).filter(|&x| (0..144).any(|y| lit(&image, x, y) > 128)).collect();
        assert!(columns.iter().all(|&x| (125..=131).contains(&x)), "columns {columns:?}");
        install(&rs, &mut gpu, Vectorscope, Params { lissajous: true, ..Default::default() });
        let image = frame(&mut gpu, &sine);
        assert!(lit(&image, 128 + 20, 72 - 20) > 128 && lit(&image, 128 - 20, 72 + 20) > 128);
        assert!(lit(&image, 128 - 20, 72 - 20) == 0 && lit(&image, 128, 72 - 30) == 0);
    }

    #[test]
    fn every_audio_shader_validates() {
        for kind in ALL {
            for channel in [Channel::Mid, Channel::Left, Channel::Right, Channel::Stereo] {
                for style in [Style::Fill, Style::Line, Style::Bars] {
                    for (mirror, lissajous, rise) in [(false, false, 0), (true, true, 30)] {
                        let params = Params { channel, style, mirror, lissajous, rise, ..Default::default() };
                        let module = wgpu::naga::front::wgsl::parse_str(&params.shader(kind))
                            .unwrap_or_else(|e| panic!("{kind:?} {params:?}: {e}"));
                        wgpu::naga::valid::Validator::new(
                            wgpu::naga::valid::ValidationFlags::all(),
                            wgpu::naga::valid::Capabilities::empty(),
                        )
                        .validate(&module)
                        .unwrap_or_else(|e| panic!("{kind:?} {params:?}: {e:?}"));
                    }
                }
            }
        }
    }
}
