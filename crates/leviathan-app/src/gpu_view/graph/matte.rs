//! Matte: cut the main input out along a matte and lay it over a background, after
//! TouchDesigner's Matte TOP. The matte comes from the foreground, the background or a
//! third bus, from any channel or by its distance from a key colour (TouchDesigner's
//! Chroma Key TOP, Jitter's `jit.chromakey`), and its edge can be keyed, choked and
//! feathered.
//! Project files store enum names and bounded integers, never shader text.
use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Output {
    /// The foreground where the matte is white, the background where it is black.
    #[default]
    Composite,
    /// The foreground with the matte as its alpha, for a later Over, Under or AlphaMask.
    Cutout,
    /// The matte itself in grey, to check the edge.
    Matte,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum MatteFrom {
    #[default]
    Foreground,
    Background,
    Bus,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Channel {
    #[default]
    Alpha,
    Luma,
    Red,
    Green,
    Blue,
    /// How far the colour lies from the key colour: 0 at the key, 1 at grey.
    Chroma,
}

const CHANNELS: [Channel; 6] = [Channel::Alpha, Channel::Luma, Channel::Red, Channel::Green, Channel::Blue, Channel::Chroma];

/// Chroma-key green and blue, as screens are painted.
const GREEN_SCREEN: [u8; 3] = [0, 177, 64];
const BLUE_SCREEN: [u8; 3] = [0, 71, 187];

pub(super) const MAX_CHOKE: i8 = 16;
pub(super) const MAX_FEATHER: u8 = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Params {
    output: Output,
    background: u8,
    background_delay: u8,
    from: MatteFrom,
    matte_bus: u8,
    matte_delay: u8,
    channel: Channel,
    invert: bool,
    /// Percent of the channel's range where the edge sits.
    threshold: u8,
    /// Percent of the channel's range the edge ramps across; 0 is a hard key.
    softness: u8,
    /// Pixels the edge moves inwards; negative spreads it outwards.
    choke: i8,
    /// Pixels the edge softens over on each side.
    feather: u8,
    /// For Chroma: the colour keyed out, as displayed (sRGB).
    key: [u8; 3],
    /// For Chroma: percent of the key colour's tint taken out of the foreground.
    spill: u8,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            output: Output::Composite,
            background: 0,
            background_delay: 1,
            from: MatteFrom::Foreground,
            matte_bus: 0,
            matte_delay: 1,
            channel: Channel::Alpha,
            invert: false,
            threshold: 50,
            softness: 100,
            choke: 0,
            feather: 0,
            key: GREEN_SCREEN,
            spill: 0,
        }
    }
}

fn valid_route(bus: usize, source: u8, delay: u8) -> bool {
    usize::from(source) < MAX_BUSES && delay <= MAX_DELAY && (delay > 0 || usize::from(source) < bus)
}

fn route_editor(ui: &mut egui::Ui, bus: usize, buses: usize, label: &str, source: &mut u8, delay: &mut u8) {
    ui.horizontal_wrapped(|ui| {
        ui.label(label);
        for (i, name) in LABELS.iter().enumerate().take(buses) {
            ui.selectable_value(source, i as u8, *name);
        }
        let min = u8::from(usize::from(*source) >= bus);
        *delay = (*delay).max(min);
        ui.add(egui::DragValue::new(delay).range(min..=MAX_DELAY).prefix("Delay "));
    });
}

impl Params {
    pub(super) fn validate(self, bus: usize) -> Result<(), String> {
        if !valid_route(bus, self.background, self.background_delay)
            || !valid_route(bus, self.matte_bus, self.matte_delay)
            || self.threshold > 100
            || self.softness > 100
            || !(-MAX_CHOKE..=MAX_CHOKE).contains(&self.choke)
            || self.feather > MAX_FEATHER
            || self.spill > 100
        {
            return Err(format!("Invalid matte settings on bus {}", LABELS[bus]));
        }
        Ok(())
    }

    /// The auxiliary (background) and third (matte) edges this pass reads. A matte
    /// taken from the foreground needs no third edge: it aliases the main input.
    pub(super) fn routes(self) -> (Option<(usize, u8)>, Option<(usize, u8)>) {
        let background = (usize::from(self.background), self.background_delay);
        let needs_background = self.output == Output::Composite || self.from == MatteFrom::Background;
        let matte = match self.from {
            MatteFrom::Foreground => None,
            MatteFrom::Background => Some(background),
            MatteFrom::Bus => Some((usize::from(self.matte_bus), self.matte_delay)),
        };
        (needs_background.then_some(background), matte)
    }

    pub(super) fn edit(&mut self, ui: &mut egui::Ui, bus: usize, buses: usize) {
        ui.horizontal_wrapped(|ui| {
            ui.label("Output");
            for (choice, label) in [
                (Output::Composite, "Composite"),
                (Output::Cutout, "Cutout"),
                (Output::Matte, "Matte"),
            ] {
                ui.selectable_value(&mut self.output, choice, label);
            }
        })
        .response
        .on_hover_text(
            "Composite lays the main input over the background where the matte is white. \
             Cutout keeps only the main input, with the matte as its alpha. Matte shows the matte.",
        );
        if self.output == Output::Composite || self.from == MatteFrom::Background {
            route_editor(ui, bus, buses, "Background", &mut self.background, &mut self.background_delay);
        }
        ui.horizontal_wrapped(|ui| {
            ui.label("Matte from");
            for (choice, label) in [
                (MatteFrom::Foreground, "Main"),
                (MatteFrom::Background, "Background"),
                (MatteFrom::Bus, "Bus"),
            ] {
                ui.selectable_value(&mut self.from, choice, label);
            }
            egui::ComboBox::from_id_salt("matte channel")
                .width(72.0)
                .selected_text(format!("{:?}", self.channel))
                .show_ui(ui, |ui| {
                    for channel in CHANNELS {
                        ui.selectable_value(&mut self.channel, channel, format!("{channel:?}"));
                    }
                })
                .response
                .on_hover_text("Chroma keys by how far each colour is from the key colour, ignoring brightness.");
            ui.checkbox(&mut self.invert, "Invert");
        });
        if self.channel == Channel::Chroma {
            ui.horizontal_wrapped(|ui| {
                ui.label("Key");
                ui.color_edit_button_srgb(&mut self.key);
                for (name, colour) in [("Green", GREEN_SCREEN), ("Blue", BLUE_SCREEN)] {
                    if ui.selectable_label(self.key == colour, name).clicked() {
                        self.key = colour;
                    }
                }
                ui.add(egui::DragValue::new(&mut self.spill).range(0..=100).prefix("Spill ").suffix("%"))
                    .on_hover_text("Takes the key colour's tint out of what is kept, such as green light reflected onto edges.");
            });
        }
        if self.from == MatteFrom::Bus {
            route_editor(ui, bus, buses, "Matte bus", &mut self.matte_bus, &mut self.matte_delay);
        }
        ui.horizontal_wrapped(|ui| {
            ui.add(egui::DragValue::new(&mut self.threshold).range(0..=100).prefix("Threshold ").suffix("%"));
            ui.add(egui::DragValue::new(&mut self.softness).range(0..=100).prefix("Softness ").suffix("%"));
            ui.add(egui::DragValue::new(&mut self.choke).range(-MAX_CHOKE..=MAX_CHOKE).prefix("Choke ").suffix(" px"))
                .on_hover_text("Moves the edge inwards; negative spreads it outwards.");
            ui.add(egui::DragValue::new(&mut self.feather).range(0..=MAX_FEATHER).prefix("Feather ").suffix(" px"))
                .on_hover_text("Softens the edge this many pixels to each side.");
        });
    }

    pub(super) fn shader(self) -> String {
        let threshold = f32::from(self.threshold) / 100.0;
        let half = f32::from(self.softness) / 200.0;
        format!(
            "{helpers}
@group(0) @binding(7) var matte_image: texture_2d<f32>;
const channel = {channel}u;
const invert = {invert};
const low = {low:?};
const high = {high:?};
const choke = {choke}.0;
const feather = {feather}.0;
const output = {output}u;
const key_chroma = vec2f({kx:?}, {ky:?});
const spill = {spill:?};
{body}",
            helpers = leviathan_gpu::PROCESS_WGSL,
            channel = self.channel as u32,
            invert = self.invert,
            low = threshold - half,
            high = threshold + half,
            choke = self.choke,
            feather = self.feather,
            output = self.output as u32,
            kx = chroma(self.key)[0],
            ky = chroma(self.key)[1],
            spill = f32::from(self.spill) / 100.0,
            body = MATTE_WGSL,
        )
    }
}

/// A display colour's OKLab (L, a, b).
fn oklab(rgb: [u8; 3]) -> [f64; 3] {
    let [r, g, b] = rgb.map(|c| {
        let c = f64::from(c) / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    });
    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).max(1e-9).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).max(1e-9).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).max(1e-9).cbrt();
    [
        0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
        1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
        0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s,
    ]
}

/// OKLab's a and b over lightness: unchanged when a colour is only lit more or less
/// brightly, so a shadow on a screen keys like the screen. Must match the shader.
fn chroma(rgb: [u8; 3]) -> [f32; 2] {
    let [l, a, b] = oklab(rgb);
    let d = l.max(CHROMA_FLOOR);
    [(a / d) as f32, (b / d) as f32]
}

/// Below this lightness chroma fades, so near-black (hair, shadowed costume) stays
/// foreground instead of turning into noise.
const CHROMA_FLOOR: f64 = 0.05;

const MATTE_WGSL: &str = r#"
const TAPS = 64u;
const GOLDEN = 2.39996323;

// OKLab from a display (sRGB-encoded) colour, and back.
fn oklab(rgb: vec3f) -> vec3f {
    let x = clamp(rgb, vec3f(0.0), vec3f(1.0));
    let c = select(pow((x + 0.055) / 1.055, vec3f(2.4)), x / 12.92, x <= vec3f(0.04045));
    let lms = pow(max(vec3f(
        0.4122214708 * c.r + 0.5363325363 * c.g + 0.0514459929 * c.b,
        0.2119034982 * c.r + 0.6806995451 * c.g + 0.1073969566 * c.b,
        0.0883024619 * c.r + 0.2817188376 * c.g + 0.6299787005 * c.b,
    ), vec3f(1e-9)), vec3f(1.0 / 3.0));
    return vec3f(
        0.2104542553 * lms.x + 0.7936177850 * lms.y - 0.0040720468 * lms.z,
        1.9779984951 * lms.x - 2.4285922050 * lms.y + 0.4505937099 * lms.z,
        0.0259040371 * lms.x + 0.7827717662 * lms.y - 0.8086757660 * lms.z,
    );
}

fn display(lab: vec3f) -> vec3f {
    let cone = vec3f(
        lab.x + 0.3963377774 * lab.y + 0.2158037573 * lab.z,
        lab.x - 0.1055613458 * lab.y - 0.0638541728 * lab.z,
        lab.x - 0.0894841775 * lab.y - 1.2914855480 * lab.z,
    );
    let lms = cone * cone * cone;
    let linear = clamp(vec3f(
        4.0767416621 * lms.x - 3.3077115913 * lms.y + 0.2309699292 * lms.z,
        -1.2684380046 * lms.x + 2.6097574011 * lms.y - 0.3413193965 * lms.z,
        -0.0041960863 * lms.x - 0.7034186147 * lms.y + 1.7076147010 * lms.z,
    ), vec3f(0.0), vec3f(1.0));
    return select(1.055 * pow(linear, vec3f(1.0 / 2.4)) - 0.055, 12.92 * linear, linear <= vec3f(0.0031308));
}

// How far a colour lies from the key: 0 at the key, 1 at grey. Chroma over lightness
// ignores how brightly the screen is lit.
fn key_distance(rgb: vec3f) -> f32 {
    let lab = oklab(rgb);
    let q = lab.yz / max(lab.x, 0.05);
    return length(q - key_chroma) / max(length(key_chroma), 0.02);
}

// Spill suppression: take out the part of the colour that leans toward the key.
fn unspill(rgb: vec3f) -> vec3f {
    let reach = length(key_chroma);
    if spill == 0.0 || reach < 0.0001 { return rgb; }
    let lab = oklab(rgb);
    let along = dot(lab.yz, key_chroma / reach);
    if along <= 0.0 { return rgb; }
    return display(vec3f(lab.x, lab.yz - key_chroma / reach * along * spill));
}

// The keyed matte at a point, before choke and feather.
fn keyed(uv: vec2f) -> f32 {
    let c = textureSampleLevel(matte_image, linear_filter, uv, 0.0);
    var v = c.a;
    if channel == 1u { v = luma(c.rgb); }
    if channel == 2u { v = c.r; }
    if channel == 3u { v = c.g; }
    if channel == 4u { v = c.b; }
    if channel == 5u { v = key_distance(c.rgb); }
    v = clamp(v, 0.0, 1.0);
    if invert { v = 1.0 - v; }
    if high - low < 0.0001 { return select(0.0, 1.0, v >= low); }
    return clamp((v - low) / (high - low), 0.0, 1.0);
}

// The share of a disc that lies inside a straight edge whose distance from the
// centre is t radii (positive inside).
fn coverage(t: f32) -> f32 {
    let s = clamp(t, -1.0, 1.0);
    return 0.5 + (s * sqrt(1.0 - s * s) + asin(s)) / PI;
}

// Feather blurs the keyed matte over a disc. Choke re-keys that blur at a shifted
// level, as After Effects' Matte Choker does: across a straight edge the blur's value
// says how far inside the edge a pixel is. With no choke the re-key is the identity.
fn matte(pos: vec2f, size: vec2f) -> f32 {
    if choke == 0.0 && feather == 0.0 { return keyed(pos / size); }
    let soft = max(feather, 0.5);
    let radius = abs(choke) + soft;
    var sum = 0.0;
    for (var i = 0u; i < TAPS; i++) {
        let r = radius * sqrt((f32(i) + 0.5) / f32(TAPS));
        let a = f32(i) * GOLDEN;
        sum += keyed((pos + r * vec2f(cos(a), sin(a))) / size);
    }
    let edge = choke / radius;
    let half = soft / radius;
    let lo = coverage(edge - half);
    let hi = coverage(edge + half);
    return clamp((sum / f32(TAPS) - lo) / (hi - lo), 0.0, 1.0);
}

@fragment fn fs_main(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let size = vec2f(textureDimensions(primary_image));
    let pixel = vec2i(pos.xy);
    let fg = textureLoad(primary_image, pixel, 0);
    let m = matte(pos.xy, size);
    if output == 2u { return vec4f(vec3f(m), 1.0); }
    var colour = fg.rgb;
    if channel == 5u { colour = unspill(colour); }
    let cut = vec4f(colour, clamp(fg.a, 0.0, 1.0) * m);
    if output == 1u { return cut; }
    return over(cut, textureLoad(auxiliary_image, pixel, 0));
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matte_settings_default_validate_and_round_trip() {
        let mut cfg = Settings::default();
        let legacy = serde_json::to_string(&cfg).unwrap();
        assert!(!legacy.contains("mattes"));
        cfg.passes[2].effect = Effect::Matte;
        assert_eq!(cfg.plan().unwrap().ring(3), 2);
        cfg.mattes[2] = Params {
            from: MatteFrom::Bus,
            matte_bus: 3,
            matte_delay: 5,
            channel: Channel::Luma,
            invert: true,
            choke: -4,
            feather: 3,
            ..Default::default()
        };
        assert!(cfg.plan().unwrap().ring(3) > 5);
        let saved = serde_json::to_string(&cfg).unwrap();
        assert!(saved.contains(r#""matte_bus":3"#) && saved.contains(r#""channel":"Luma""#));
        assert_eq!(serde_json::from_str::<Settings>(&saved).unwrap(), cfg);
        cfg.mattes[2] = Params { channel: Channel::Chroma, key: BLUE_SCREEN, spill: 40, ..Default::default() };
        let saved = serde_json::to_string(&cfg).unwrap();
        assert!(saved.contains(r#""channel":"Chroma""#) && saved.contains(r#""key":[0,71,187],"spill":40"#), "{saved}");
        assert_eq!(serde_json::from_str::<Settings>(&saved).unwrap(), cfg);
        let partial: Params = serde_json::from_str(r#"{"output":"Cutout"}"#).unwrap();
        assert_eq!(partial, Params { output: Output::Cutout, ..Default::default() });
        assert!(serde_json::from_str::<Params>(r#"{"shader":"x"}"#).is_err());
        for bad in [
            Params { background: MAX_BUSES as u8, ..Default::default() },
            Params { background: 2, background_delay: 0, ..Default::default() },
            Params { matte_delay: MAX_DELAY + 1, ..Default::default() },
            Params { threshold: 101, ..Default::default() },
            Params { softness: 101, ..Default::default() },
            Params { choke: MAX_CHOKE + 1, ..Default::default() },
            Params { feather: MAX_FEATHER + 1, ..Default::default() },
            Params { spill: 101, ..Default::default() },
        ] {
            assert!(bad.validate(2).is_err(), "{bad:?}");
        }
        assert!(Params { background: 1, background_delay: 0, ..Default::default() }.validate(2).is_ok());
    }

    #[test]
    fn routes_follow_output_and_matte_source() {
        let p = Params { background: 1, background_delay: 2, matte_bus: 3, matte_delay: 4, ..Default::default() };
        assert_eq!(p.routes(), (Some((1, 2)), None));
        assert_eq!(Params { output: Output::Cutout, ..p }.routes(), (None, None));
        assert_eq!(Params { output: Output::Matte, from: MatteFrom::Background, ..p }.routes(), (Some((1, 2)), Some((1, 2))));
        assert_eq!(Params { from: MatteFrom::Bus, ..p }.routes(), (Some((1, 2)), Some((3, 4))));
    }

    #[test]
    fn every_matte_shader_validates() {
        for output in [Output::Composite, Output::Cutout, Output::Matte] {
            for channel in CHANNELS {
                for (softness, choke, feather, spill) in [(100, 0, 0, 0), (0, 0, 0, 100), (40, MAX_CHOKE, 0, 50), (0, -MAX_CHOKE, MAX_FEATHER, 0)] {
                    let params = Params { output, channel, softness, choke, feather, spill, invert: true, ..Default::default() };
                    let module = wgpu::naga::front::wgsl::parse_str(&params.shader())
                        .unwrap_or_else(|e| panic!("{params:?}: {e}"));
                    wgpu::naga::valid::Validator::new(wgpu::naga::valid::ValidationFlags::all(), wgpu::naga::valid::Capabilities::empty())
                        .validate(&module)
                        .unwrap_or_else(|e| panic!("{params:?}: {e:?}"));
                }
            }
        }
    }

    #[test]
    fn chroma_follows_oklab_and_ignores_brightness() {
        // Björn Ottosson's reference value for sRGB red.
        let [l, a, b] = oklab([255, 0, 0]);
        assert!((l - 0.627955).abs() < 1e-5 && (a - 0.224863).abs() < 1e-5 && (b - 0.125846).abs() < 1e-5);
        let distance = |rgb: [u8; 3]| {
            let (q, k) = (chroma(rgb), chroma(GREEN_SCREEN));
            (q[0] - k[0]).hypot(q[1] - k[1]) / k[0].hypot(k[1])
        };
        // The key green at a quarter of the light keys like the lit screen.
        assert!(distance([0, 93, 30]) < 0.01);
        for neutral in [[0, 0, 0], [128, 128, 128], [255, 255, 255]] {
            assert!((distance(neutral) - 1.0).abs() < 1e-3, "{neutral:?}");
        }
        assert!(distance([230, 153, 128]) > 1.0 && distance(BLUE_SCREEN) > 2.0);
    }

    fn read(gpu: &mut GpuPingPong) -> Vec<u8> {
        gpu.step(
            &VisualUniforms { width: gpu.width as f32, height: gpu.height as f32, ..Default::default() },
            &Default::default(),
            &Default::default(),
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

    // Bus A is a white disc of radius 20 px on opaque blue. B inverts it: a black
    // disc on yellow. C mattes A over B. The row y = 36 runs through the disc's centre,
    // and its left edge is at x = 44.
    fn disc_graph(rs: &egui_wgpu::RenderState, gpu: &mut GpuPingPong, matte: Params) -> Vec<u8> {
        scene_graph(rs, gpu, "if distance(p.xy, vec2<f32>(64.0, 36.0)) < 20.0 { return vec4<f32>(1.0); }
    return vec4<f32>(0.0, 0.0, 1.0, 1.0);", matte)
    }

    fn scene_graph(rs: &egui_wgpu::RenderState, gpu: &mut GpuPingPong, body: &str, matte: Params) -> Vec<u8> {
        let scene = TRANSFER.replace("return value;", body);
        let mut cfg = Settings { width: 128, height: 72, output: 2, ..Default::default() };
        cfg.passes[0] = Pass { effect: Effect::Scene, source: 0, delay: 1 };
        cfg.passes[1] = Pass { effect: Effect::Process, source: 0, delay: 0 };
        let mut invert = serde_json::to_value(cfg.processors[1]).unwrap();
        invert["colour"] = "Invert".into();
        cfg.processors[1] = serde_json::from_value(invert).unwrap();
        cfg.passes[2] = Pass { effect: Effect::Matte, source: 0, delay: 0 };
        cfg.mattes[2] = matte;
        let mut graph = Graph::new(gpu, cfg, &scene).unwrap();
        graph.clear(rs);
        gpu.graph = Some(graph);
        read(gpu)
    }

    fn row(image: &[u8], x: usize) -> [u8; 4] {
        let i = (36 * 128 + x) * 4;
        image[i..i + 4].try_into().unwrap()
    }

    const WHITE: [u8; 4] = [255, 255, 255, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];
    const YELLOW: [u8; 4] = [255, 255, 0, 255];
    const BLACK: [u8; 4] = [0, 0, 0, 255];

    #[test]
    #[ignore = "requires a wgpu adapter"]
    fn matte_composites_cuts_out_chokes_and_feathers() {
        let rs = crate::gpu_view::tests::headless_render_state();
        let mut gpu = GpuPingPong::new(&rs, 128, 72);
        // By default the matte is the main input's alpha: an opaque input passes through.
        let base = Params { background: 1, background_delay: 0, ..Default::default() };
        let image = disc_graph(&rs, &mut gpu, base);
        assert_eq!((row(&image, 64), row(&image, 30)), (WHITE, BLUE));
        // A hard luma key puts the disc over the yellow background.
        let key = Params { channel: Channel::Luma, softness: 0, ..base };
        let image = disc_graph(&rs, &mut gpu, key);
        assert_eq!((row(&image, 64), row(&image, 30)), (WHITE, YELLOW));
        let image = disc_graph(&rs, &mut gpu, Params { invert: true, ..key });
        assert_eq!((row(&image, 64), row(&image, 30)), (BLACK, BLUE));
        // Cutout keeps the main input and makes the rest transparent.
        let image = disc_graph(&rs, &mut gpu, Params { output: Output::Cutout, ..key });
        assert_eq!((row(&image, 64), row(&image, 30)), (WHITE, [0, 0, 255, 0]));
        // The matte view: choke moves the edge in by 6 px, a negative choke out by 6 px.
        let view = Params { output: Output::Matte, ..key };
        let plain = disc_graph(&rs, &mut gpu, view);
        assert_eq!((row(&plain, 64), row(&plain, 30)), (WHITE, BLACK));
        let edge = |image: &[u8]| (0..64).find(|&x| row(image, x)[0] >= 128).unwrap() as i32;
        let choked = disc_graph(&rs, &mut gpu, Params { choke: 6, ..view });
        let spread = disc_graph(&rs, &mut gpu, Params { choke: -6, ..view });
        assert_eq!(edge(&plain), 44);
        assert!((edge(&choked) - 50).abs() <= 1, "choked edge {}", edge(&choked));
        assert!((edge(&spread) - 38).abs() <= 1, "spread edge {}", edge(&spread));
        // Feather softens the edge over about 8 px each side without moving it.
        let soft = disc_graph(&rs, &mut gpu, Params { feather: 8, ..view });
        let ramp = |image: &[u8]| (0..64).filter(|&x| (8..248).contains(&row(image, x)[0])).count();
        assert_eq!(ramp(&plain), 0);
        assert!((10..=16).contains(&ramp(&soft)), "feathered ramp {}", ramp(&soft));
        assert!((edge(&soft) - 44).abs() <= 2, "feathered edge {}", edge(&soft));
        // The same key read from bus A as a third input matches the main-input key.
        let bus = Params { from: MatteFrom::Bus, matte_bus: 0, matte_delay: 0, ..view };
        assert_eq!(disc_graph(&rs, &mut gpu, bus), plain);
        // Feather alone never fills a gap: the blur at the disc's centre stays white and
        // the surround stays black, and nothing beyond feather + radius is touched.
        assert_eq!(row(&soft, 64), WHITE);
        assert_eq!(row(&soft, 30), BLACK);
        // A key from the background's luma: the yellow surround is bright.
        let image = disc_graph(&rs, &mut gpu, Params { from: MatteFrom::Background, ..view });
        assert_eq!((row(&image, 64), row(&image, 30)), (BLACK, WHITE));
    }

    // A green screen: a warm disc at the centre, a green-tinted grey strip at the left
    // (x < 16), the screen in shadow at the right (x >= 112). B inverts it.
    const SCREEN: &str = "if distance(p.xy, vec2<f32>(64.0, 36.0)) < 20.0 { return vec4<f32>(0.9, 0.6, 0.5, 1.0); }
    if p.x < 16.0 { return vec4<f32>(0.5, 0.65, 0.5, 1.0); }
    if p.x >= 112.0 { return vec4<f32>(0.0, 93.0 / 255.0, 30.0 / 255.0, 1.0); }
    return vec4<f32>(0.0, 177.0 / 255.0, 64.0 / 255.0, 1.0);";

    #[test]
    #[ignore = "requires a wgpu adapter"]
    fn chroma_keys_the_screen_and_its_shadow_and_takes_out_spill() {
        let rs = crate::gpu_view::tests::headless_render_state();
        let mut gpu = GpuPingPong::new(&rs, 128, 72);
        let base = Params { background: 1, background_delay: 0, ..Default::default() };
        let plain = scene_graph(&rs, &mut gpu, SCREEN, base);
        let key = Params { channel: Channel::Chroma, threshold: 30, softness: 0, ..base };
        // The matte: the disc and the tinted grey stay, the lit and the shadowed screen go.
        let view = scene_graph(&rs, &mut gpu, SCREEN, Params { output: Output::Matte, ..key });
        assert_eq!([8, 30, 64, 120].map(|x| row(&view, x)[0]), [255, 0, 255, 0]);
        // Composite: the screen shows the background, the inverted green.
        let image = scene_graph(&rs, &mut gpu, SCREEN, key);
        assert_eq!(row(&image, 30), [255, 78, 191, 255]);
        assert_eq!((row(&image, 64), row(&image, 8)), (row(&plain, 64), row(&plain, 8)));
        // Invert keeps only the screen.
        let image = scene_graph(&rs, &mut gpu, SCREEN, Params { invert: true, ..key });
        assert_eq!(row(&image, 30), row(&plain, 30));
        assert_ne!(row(&image, 64), row(&plain, 64));
        // Spill takes the green out of the tinted grey and leaves the warm disc alone.
        let image = scene_graph(&rs, &mut gpu, SCREEN, Params { spill: 100, ..key });
        let tint = |p: [u8; 4]| i32::from(p[1]) - (i32::from(p[0]) + i32::from(p[2])) / 2;
        assert!(tint(row(&plain, 8)) > 30, "{:?}", row(&plain, 8));
        assert!(tint(row(&image, 8)).abs() <= 4, "{:?}", row(&image, 8));
        assert_eq!(row(&image, 64), row(&plain, 64));
        // A blue key leaves the green screen in place.
        let image = scene_graph(&rs, &mut gpu, SCREEN, Params { output: Output::Matte, key: BLUE_SCREEN, ..key });
        assert_eq!([8, 30, 64, 120].map(|x| row(&image, x)[0]), [255; 4]);
    }
}
