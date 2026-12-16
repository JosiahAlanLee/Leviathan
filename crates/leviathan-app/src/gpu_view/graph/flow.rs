//! Optical flow and smear, after TouchDesigner's Optical Flow TOP feeding a displaced
//! Feedback loop. Flow measures how its input moved since the previous frame. Smear
//! carries its own previous output along a flow bus, so moving parts drag their past
//! with them. Project files store enum names and bounded integers, never shader text.
use super::*;

/// Encoded vectors are 0.5 + UNIT x motion, in frame heights per frame: red rightwards,
/// green downwards, as Process Displace reads them. Displace at 25% moves a picture by
/// exactly the measured motion.
pub(super) const UNIT: f32 = 4.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum View {
    /// Motion as red and green around 0.5, speed in blue, for Smear and Displace.
    #[default]
    Vectors,
    /// Direction as hue and speed as brightness.
    Colour,
    /// Speed in grey, a motion matte.
    Speed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Params {
    view: View,
    /// Coarse-to-fine levels. Each doubles the motion followed: about 2, 4, 8 and 16 px a frame.
    levels: u8,
    /// Motion slower than this, in tenths of a pixel a frame, is ignored.
    threshold: u8,
    /// Percent of the previous frame's result kept, to steady the field.
    smoothing: u8,
    /// The speed shown at full brightness, in tenths of a percent of the frame height a frame.
    range: u8,
}

impl Default for Params {
    fn default() -> Self {
        Self { view: View::Vectors, levels: 3, threshold: 2, smoothing: 50, range: 20 }
    }
}

impl Params {
    pub(super) fn uses_history(&self) -> bool {
        self.smoothing != 0
    }

    pub(super) fn validate(self) -> Result<(), String> {
        if !(1..=4).contains(&self.levels) || self.threshold > 50 || self.smoothing > 95 || !(1..=100).contains(&self.range) {
            return Err("Flow parameter outside supported range".into());
        }
        Ok(())
    }

    /// The previous frame of the main input arrives as the auxiliary input.
    pub(super) fn route(pass: Pass) -> Option<(usize, u8)> {
        Some((pass.source, pass.delay + 1))
    }

    pub(super) fn edit(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label("Show");
            for (choice, label) in [(View::Vectors, "Vectors"), (View::Colour, "Colour"), (View::Speed, "Speed")] {
                ui.selectable_value(&mut self.view, choice, label);
            }
        })
        .response
        .on_hover_text(
            "Vectors feed Smear and Process Displace: red is rightward motion and green downward, \
             around mid-grey. Colour shows direction as hue. Speed is a grey motion matte.",
        );
        ui.horizontal_wrapped(|ui| {
            ui.add(egui::DragValue::new(&mut self.levels).range(1..=4).prefix("Levels "))
                .on_hover_text("Each level doubles the motion followed, at more cost: about 2, 4, 8 or 16 px a frame.");
            let mut threshold = f32::from(self.threshold) / 10.0;
            if ui
                .add(egui::DragValue::new(&mut threshold).range(0.0..=5.0).speed(0.05).prefix("Threshold ").suffix(" px"))
                .on_hover_text("Ignores slower motion, such as noise and shimmer.")
                .changed()
            {
                self.threshold = (threshold * 10.0).round() as u8;
            }
            ui.add(egui::DragValue::new(&mut self.smoothing).range(0..=95).prefix("Smoothing ").suffix("%"))
                .on_hover_text("Keeps this much of the last frame's field, to steady it.");
            if self.view != View::Vectors {
                let mut range = f32::from(self.range) / 10.0;
                if ui
                    .add(egui::DragValue::new(&mut range).range(0.1..=10.0).speed(0.05).prefix("Range ").suffix("%"))
                    .on_hover_text("The speed shown at full brightness, in percent of the frame height a frame.")
                    .changed()
                {
                    self.range = (range * 10.0).round().clamp(1.0, 100.0) as u8;
                }
            }
        });
    }

    pub(super) fn shader(self) -> String {
        format!(
            "{helpers}
@group(0) @binding(3) var history: texture_2d<f32>;
const UNIT = {UNIT:?};
const levels = {levels}u;
const threshold = {threshold:?};
const smoothing = {smoothing:?};
const range = {range:?};
const view = {view}u;
{body}",
            helpers = leviathan_gpu::PROCESS_WGSL,
            levels = self.levels,
            threshold = f32::from(self.threshold) / 10.0,
            smoothing = f32::from(self.smoothing) / 100.0,
            range = f32::from(self.range) / 1000.0,
            view = self.view as u32,
            body = FLOW_WGSL,
        )
    }
}

// Pyramidal Lucas-Kanade without a pyramid: each level samples a 5x5 grid spaced `h`
// pixels apart, prefiltered by four taps, and solves the 3x3 window's least squares for
// the motion left over after warping the previous frame by the estimate so far.
const FLOW_WGSL: &str = r#"
fn brightness(image: texture_2d<f32>, pos: vec2f, h: f32, size: vec2f) -> f32 {
    if h < 1.5 {
        return luma(textureSampleLevel(image, linear_filter, pos / size, 0.0).rgb);
    }
    let o = 0.25 * h;
    var sum = 0.0;
    for (var k = 0u; k < 4u; k++) {
        let corner = vec2f(select(-o, o, (k & 1u) == 1u), select(-o, o, k > 1u));
        sum += luma(textureSampleLevel(image, linear_filter, (pos + corner) / size, 0.0).rgb);
    }
    return 0.25 * sum;
}

// One least-squares step at spacing h from the estimate v, in pixels.
fn refine(pos: vec2f, v: vec2f, h: f32, size: vec2f) -> vec2f {
    var now: array<f32, 25>;
    var then: array<f32, 25>;
    for (var k = 0; k < 25; k++) {
        let o = vec2f(f32(k % 5 - 2), f32(k / 5 - 2));
        if abs(o.x) + abs(o.y) > 3.0 { continue; }
        now[k] = brightness(primary_image, pos + o * h, h, size);
        then[k] = brightness(auxiliary_image, pos + o * h - v, h, size);
    }
    var a = vec3f(0.0);
    var b = vec2f(0.0);
    for (var j = -1; j <= 1; j++) {
        for (var i = -1; i <= 1; i++) {
            let k = (j + 2) * 5 + i + 2;
            let gx = (now[k + 1] - now[k - 1] + then[k + 1] - then[k - 1]) / (4.0 * h);
            let gy = (now[k + 5] - now[k - 5] + then[k + 5] - then[k - 5]) / (4.0 * h);
            let gt = now[k] - then[k];
            let w = f32((2 - abs(i)) * (2 - abs(j)));
            a += w * vec3f(gx * gx, gx * gy, gy * gy);
            b += w * vec2f(gx * gt, gy * gt);
        }
    }
    // Regularised so flat regions report no motion instead of noise.
    let lambda = 0.0004;
    let det = (a.x + lambda) * (a.z + lambda) - a.y * a.y;
    var d = -vec2f((a.z + lambda) * b.x - a.y * b.y, (a.x + lambda) * b.y - a.y * b.x) / det;
    let step = length(d);
    if step > h { d = d * (h / step); }
    return v + d;
}

// Direction as hue at one lightness (OKLab), so turning never changes brightness: only
// speed does. Noisy flow flips direction often, and a plain hue wheel would flicker.
fn direction_colour(angle: f32, shown: f32) -> vec3f {
    let lightness = 0.8 * shown;
    let chroma = 0.13 * shown;
    let a = chroma * cos(angle);
    let b = chroma * sin(angle);
    let cone = vec3f(
        lightness + 0.3963377774 * a + 0.2158037573 * b,
        lightness - 0.1055613458 * a - 0.0638541728 * b,
        lightness - 0.0894841775 * a - 1.2914855480 * b,
    );
    let l = cone.x * cone.x * cone.x;
    let m = cone.y * cone.y * cone.y;
    let s = cone.z * cone.z * cone.z;
    let linear = clamp(vec3f(
        4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
        -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
        -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s,
    ), vec3f(0.0), vec3f(1.0));
    // Buses hold display (sRGB-encoded) values.
    return select(1.055 * pow(linear, vec3f(1.0 / 2.4)) - 0.055, 12.92 * linear, linear <= vec3f(0.0031308));
}

@fragment fn fs_main(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let size = vec2f(textureDimensions(primary_image));
    var v = vec2f(0.0);
    for (var level = levels; level > 0u; level--) {
        v = refine(pos.xy, v, f32(1u << (level - 1u)), size);
    }
    v = refine(pos.xy, v, 1.0, size);
    // Confidence: how much of the change the motion explains. Where warping the previous
    // frame barely helps, the change isn't motion (something appearing, a cut, a fade,
    // shimmer, or the empty frame after a reset), so report none.
    var moved = 0.0;
    var still = 0.0;
    for (var k = 0; k < 9; k++) {
        let o = pos.xy + vec2f(f32(k % 3 - 1), f32(k / 3 - 1));
        let now = brightness(primary_image, o, 1.0, size);
        moved += abs(now - brightness(auxiliary_image, o - v, 1.0, size));
        still += abs(now - brightness(auxiliary_image, o, 1.0, size));
    }
    v *= 1.0 - smoothstep(0.4, 0.8, moved / (still + 0.09));
    var speed = length(v);
    if threshold > 0.0 {
        v *= clamp((speed - threshold) / threshold, 0.0, 1.0);
        speed = length(v);
    }
    let shown = clamp(speed / (range * size.y), 0.0, 1.0);
    var out = vec4f(0.5 + UNIT * v / size.y, shown, 1.0);
    if view == 1u {
        out = vec4f(direction_colour(atan2(-v.y, v.x), shown), 1.0);
    } else if view == 2u {
        out = vec4f(vec3f(shown), 1.0);
    }
    return mix(out, textureLoad(history, vec2i(pos.xy), 0), smoothing);
}
"#;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Hold {
    /// Only moving parts keep their past; still parts show the input.
    #[default]
    Moving,
    /// The whole picture keeps its past, like Echo, and moves with the flow.
    Everywhere,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Smear {
    flow_bus: u8,
    flow_delay: u8,
    /// Percent of the measured motion the past is carried; negative runs it backwards.
    amount: i16,
    /// Percent of the carried past kept each frame.
    persistence: u8,
    hold: Hold,
    /// Scale persistence by the Feedback lane.
    lane: bool,
    /// Pixels around each point the motion is gathered from, weighted by speed, so it
    /// reaches past moving edges.
    spread: u8,
    /// Square blocks, in pixels, the past moves in, like a broken video codec; 0 is smooth.
    blocks: u8,
}

impl Default for Smear {
    fn default() -> Self {
        Self {
            flow_bus: 0,
            flow_delay: 1,
            amount: 100,
            persistence: 92,
            hold: Hold::Moving,
            lane: false,
            spread: 6,
            blocks: 0,
        }
    }
}

impl Smear {
    pub(super) fn uses_history(&self) -> bool {
        self.persistence != 0
    }

    pub(super) fn validate(self, bus: usize) -> Result<(), String> {
        let (source, delay) = (usize::from(self.flow_bus), self.flow_delay);
        if source >= MAX_BUSES
            || delay > MAX_DELAY
            || (delay == 0 && source >= bus)
            || !(-400..=400).contains(&self.amount)
            || self.persistence > 99
            || self.spread > 32
            || !(self.blocks == 0 || (2..=64).contains(&self.blocks))
        {
            return Err(format!("Invalid smear settings on bus {}", LABELS[bus]));
        }
        Ok(())
    }

    pub(super) fn route(self) -> Option<(usize, u8)> {
        Some((usize::from(self.flow_bus), self.flow_delay))
    }

    pub(super) fn edit(&mut self, ui: &mut egui::Ui, bus: usize, buses: usize) {
        ui.horizontal_wrapped(|ui| {
            ui.label("Flow from");
            for (i, name) in LABELS.iter().enumerate().take(buses) {
                ui.selectable_value(&mut self.flow_bus, i as u8, *name);
            }
            let min = u8::from(usize::from(self.flow_bus) >= bus);
            self.flow_delay = self.flow_delay.max(min);
            ui.add(egui::DragValue::new(&mut self.flow_delay).range(min..=MAX_DELAY).prefix("Delay "));
        })
        .response
        .on_hover_text("A Flow bus showing Vectors.");
        ui.horizontal_wrapped(|ui| {
            ui.add(egui::DragValue::new(&mut self.amount).range(-400..=400).prefix("Amount ").suffix("%"))
                .on_hover_text("100% carries the past exactly with the motion; more overshoots, negative runs it back.");
            ui.add(egui::DragValue::new(&mut self.persistence).range(0..=99).prefix("Persistence ").suffix("%"))
                .on_hover_text("How much of the carried past stays each frame.");
            for (choice, label) in [(Hold::Moving, "Moving parts"), (Hold::Everywhere, "Everywhere")] {
                ui.selectable_value(&mut self.hold, choice, label);
            }
            ui.checkbox(&mut self.lane, "Feedback lane")
                .on_hover_text("Scales persistence by the Feedback lane, for live control.");
        });
        ui.horizontal_wrapped(|ui| {
            ui.add(egui::DragValue::new(&mut self.spread).range(0..=32).prefix("Spread ").suffix(" px"))
                .on_hover_text("Carries motion this far past moving edges, so the past streaks into empty space.");
            let mut blocky = self.blocks > 0;
            if ui.checkbox(&mut blocky, "Blocks").on_hover_text("Moves the past in square blocks, like a broken video codec.").changed() {
                self.blocks = if blocky { 16 } else { 0 };
            }
            if self.blocks > 0 {
                ui.add(egui::DragValue::new(&mut self.blocks).range(2..=64).suffix(" px"));
            }
        });
    }

    pub(super) fn shader(self) -> String {
        format!(
            "{helpers}
@group(0) @binding(3) var history: texture_2d<f32>;
const UNIT = {UNIT:?};
const amount = {amount:?};
const persistence = {persistence:?};
const moving_only = {moving};
const lane = {lane};
const spread = {spread}.0;
const blocks = {blocks}.0;
{body}",
            helpers = leviathan_gpu::PROCESS_WGSL,
            amount = f32::from(self.amount) / 100.0,
            persistence = f32::from(self.persistence) / 100.0,
            moving = self.hold == Hold::Moving,
            lane = self.lane,
            spread = self.spread,
            blocks = self.blocks,
            body = SMEAR_WGSL,
        )
    }
}

// Semi-Lagrangian advection: each pixel takes the past from where the flow says it came.
const SMEAR_WGSL: &str = r#"
const TAPS = 16u;
const GOLDEN = 2.39996323;

fn motion(at: vec2f, size: vec2f) -> vec2f {
    return (textureSampleLevel(auxiliary_image, linear_filter, at / size, 0.0).rg - 0.5) / UNIT * size.y;
}

// The motion around a point in pixels, weighted by speed so still neighbours don't dilute it.
fn gathered(pos: vec2f, size: vec2f) -> vec2f {
    var centre = pos;
    if blocks > 0.0 { centre = (floor(pos / blocks) + 0.5) * blocks; }
    if spread == 0.0 { return motion(centre, size); }
    var sum = vec2f(0.0);
    var weight = 0.0;
    for (var i = 0u; i < TAPS; i++) {
        let r = spread * sqrt((f32(i) + 0.5) / f32(TAPS));
        let a = f32(i) * GOLDEN;
        let v = motion(centre + r * vec2f(cos(a), sin(a)), size);
        let w = length(v);
        sum += w * v;
        weight += w;
    }
    return sum / max(weight, 0.0001);
}

@fragment fn fs_main(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let size = vec2f(textureDimensions(primary_image));
    let v = gathered(pos.xy, size);
    let past = textureSampleLevel(history, linear_filter, (pos.xy - amount * v) / size, 0.0);
    var keep = persistence;
    if lane { keep *= clamp(u.feedback, 0.0, 1.0); }
    if moving_only { keep *= smoothstep(0.25, 1.0, length(v)); }
    return mix(textureLoad(primary_image, vec2i(pos.xy), 0), past, keep);
}
"#;

/// The smear preset: Flow on B and Smear on C, both reading A, displaying C. Other
/// buses keep their settings; a graph with fewer than three buses gains some.
pub(super) fn smear_example(cfg: &mut Settings) {
    while cfg.passes.len() < 3 {
        cfg.add_bus();
    }
    cfg.passes[1] = Pass { effect: Effect::Flow, source: 0, delay: 0 };
    cfg.flows[1] = Params::default();
    cfg.passes[2] = Pass { effect: Effect::Smear, source: 0, delay: 0 };
    cfg.smears[2] = Smear { flow_bus: 1, flow_delay: 0, ..Default::default() };
    cfg.output = 2;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flow_settings_default_validate_and_round_trip() {
        let mut cfg = Settings::default();
        let saved = serde_json::to_string(&cfg).unwrap();
        assert!(!saved.contains("flows") && !saved.contains("smears"));
        smear_example(&mut cfg);
        assert!(cfg.plan().is_ok());
        let saved = serde_json::to_string(&cfg).unwrap();
        assert!(saved.contains(r#""effect":"Flow""#) && saved.contains(r#""flow_bus":1"#));
        assert_eq!(serde_json::from_str::<Settings>(&saved).unwrap(), cfg);
        let partial: Params = serde_json::from_str(r#"{"view":"Speed","levels":4}"#).unwrap();
        assert_eq!(partial, Params { view: View::Speed, levels: 4, ..Default::default() });
        assert!(serde_json::from_str::<Smear>(r#"{"shader":"x"}"#).is_err());
        for bad in [
            Params { levels: 0, ..Default::default() },
            Params { levels: 5, ..Default::default() },
            Params { threshold: 51, ..Default::default() },
            Params { smoothing: 96, ..Default::default() },
            Params { range: 0, ..Default::default() },
            Params { range: 101, ..Default::default() },
        ] {
            assert!(bad.validate().is_err(), "{bad:?}");
            let mut broken = cfg.clone();
            broken.flows[1] = bad;
            assert!(broken.plan().is_err());
        }
        for bad in [
            Smear { flow_bus: 2, flow_delay: 0, ..Default::default() },
            Smear { flow_bus: 4, ..Default::default() },
            Smear { flow_delay: 17, ..Default::default() },
            Smear { amount: 401, ..Default::default() },
            Smear { persistence: 100, ..Default::default() },
            Smear { spread: 33, ..Default::default() },
            Smear { blocks: 1, ..Default::default() },
            Smear { blocks: 65, ..Default::default() },
        ] {
            let mut broken = cfg.clone();
            broken.smears[2] = bad;
            assert!(broken.plan().is_err(), "{bad:?}");
        }
        // Flow reads the frame before its input's, so its own delay stops one short.
        cfg.passes[1].delay = MAX_DELAY;
        assert!(cfg.plan().is_err());
        cfg.passes[1].delay = MAX_DELAY - 1;
        assert!(cfg.plan().is_ok());
    }

    #[test]
    fn every_flow_and_smear_shader_validates() {
        let check = |source: String| {
            let module = wgpu::naga::front::wgsl::parse_str(&source).unwrap_or_else(|e| panic!("{e}"));
            wgpu::naga::valid::Validator::new(wgpu::naga::valid::ValidationFlags::all(), wgpu::naga::valid::Capabilities::empty())
                .validate(&module)
                .unwrap_or_else(|e| panic!("{e:?}"));
        };
        for view in [View::Vectors, View::Colour, View::Speed] {
            for levels in 1..=4 {
                check(Params { view, levels, threshold: levels * 5, ..Default::default() }.shader());
            }
        }
        for hold in [Hold::Moving, Hold::Everywhere] {
            for (spread, blocks) in [(0, 0), (6, 0), (0, 16), (32, 64)] {
                check(Smear { hold, lane: hold == Hold::Moving, amount: -150, spread, blocks, ..Default::default() }.shader());
            }
        }
    }

    const W: usize = 256;
    const H: usize = 144;

    // A smooth two-way pattern, period 31 px, slid by `controls.x` times (vx, vy) pixels.
    fn pattern(v: [f32; 2]) -> String {
        TRANSFER.replace(
            "return value;",
            &format!(
                "let q = p.xy - controls.x * vec2<f32>({:?}, {:?});
    let s = 0.5 + 0.25 * sin(q.x * 0.2027) + 0.25 * sin(q.y * 0.2027 + 0.6 * sin(q.x * 0.0507));
    return vec4<f32>(vec3<f32>(s), 1.0);",
                v[0], v[1]
            ),
        )
    }

    fn step(gpu: &mut GpuPingPong, tick: u32, read: bool) -> Option<Vec<u8>> {
        gpu.step(
            &VisualUniforms { beat: tick as f32, width: gpu.width as f32, height: gpu.height as f32, ..Default::default() },
            &Default::default(),
            &Default::default(),
            None,
            read.then(Default::default),
        );
        if !read {
            return None;
        }
        let _ = gpu.render_state.device.poll(wgpu::Maintain::Wait);
        let readback = gpu.optical_readback.as_mut().unwrap();
        let (_, rx) = readback.pending.take().unwrap();
        rx.recv().unwrap().unwrap();
        let bytes = readback.buffer.slice(..).get_mapped_range().to_vec();
        readback.buffer.unmap();
        Some(bytes)
    }

    fn install(rs: &egui_wgpu::RenderState, gpu: &mut GpuPingPong, scene: &str, configure: impl FnOnce(&mut Settings)) {
        let mut cfg = Settings { width: W as u32, height: H as u32, ..Default::default() };
        cfg.passes[0] = Pass { effect: Effect::Scene, source: 0, delay: 1 };
        configure(&mut cfg);
        let mut graph = Graph::new(gpu, cfg, scene).unwrap();
        graph.clear(rs);
        gpu.graph = Some(graph);
    }

    // The mean decoded motion over the middle of the frame, in pixels a frame.
    fn measured(image: &[u8]) -> [f32; 2] {
        let mut sum = [0.0f32; 2];
        let mut n = 0.0;
        for y in H / 4..3 * H / 4 {
            for x in W / 4..3 * W / 4 {
                for c in 0..2 {
                    sum[c] += (f32::from(image[(y * W + x) * 4 + c]) / 255.0 - 0.5) / UNIT * H as f32;
                }
                n += 1.0;
            }
        }
        sum.map(|s| s / n)
    }

    #[test]
    #[ignore = "requires a wgpu adapter"]
    fn flow_measures_known_motion_and_smear_carries_the_past() {
        let rs = crate::gpu_view::tests::headless_render_state();
        let mut gpu = GpuPingPong::new(&rs, W as u32, H as u32);
        let raw = Params { smoothing: 0, threshold: 0, ..Default::default() };
        for (v, levels, tolerance) in [([2.5, -1.5], 3, 0.25), ([7.0, 3.0], 3, 0.6), ([0.6, 0.4], 1, 0.15), ([12.0, -5.0], 4, 1.0)] {
            install(&rs, &mut gpu, &pattern(v), |cfg| {
                cfg.passes[1] = Pass { effect: Effect::Flow, source: 0, delay: 0 };
                cfg.flows[1] = Params { levels, ..raw };
                cfg.output = 1;
            });
            // The first frame follows an empty one: the pattern appears rather than moves.
            let first = measured(&step(&mut gpu, 0, true).unwrap());
            assert!(first[0].abs() < 0.075 && first[1].abs() < 0.075, "first frame {first:?}");
            let got = measured(&step(&mut gpu, 1, true).unwrap());
            assert!((got[0] - v[0]).abs() < tolerance && (got[1] - v[1]).abs() < tolerance, "{v:?} at {levels} levels: {got:?}");
        }
        // The Colour view: one speed in five directions reads at about one brightness. Small
        // speed errors move it a little (luminance goes as lightness cubed); a plain hue wheel
        // would differ tenfold between blue and green.
        let lightness: Vec<f32> = [[3.0, 0.0], [0.0, 3.0], [-3.0, 0.0], [0.0, -3.0], [2.1, 2.1]]
            .into_iter()
            .map(|v| {
                install(&rs, &mut gpu, &pattern(v), |cfg| {
                    cfg.passes[1] = Pass { effect: Effect::Flow, source: 0, delay: 0 };
                    cfg.flows[1] = Params { view: View::Colour, range: 40, ..raw };
                    cfg.output = 1;
                });
                step(&mut gpu, 0, false);
                let image = step(&mut gpu, 1, true).unwrap();
                let linear = |c: u8| {
                    let c = f32::from(c) / 255.0;
                    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
                };
                let (mut sum, mut n) = (0.0, 0.0);
                for y in H / 4..3 * H / 4 {
                    for x in W / 4..3 * W / 4 {
                        let i = (y * W + x) * 4;
                        sum += 0.2126 * linear(image[i]) + 0.7152 * linear(image[i + 1]) + 0.0722 * linear(image[i + 2]);
                        n += 1.0;
                    }
                }
                sum / n
            })
            .collect();
        let (low, high) = lightness.iter().fold((f32::MAX, 0.0f32), |(a, b), &l| (a.min(l), b.max(l)));
        assert!(low > 0.02 && high / low < 1.25, "luminance by direction {lightness:?}");
        // A still picture shows no motion, and the threshold silences slow drift. The
        // readback is RGBA8, so zero reads back within one step, 0.07 px here.
        install(&rs, &mut gpu, &pattern([0.0, 0.0]), |cfg| {
            cfg.passes[1] = Pass { effect: Effect::Flow, source: 0, delay: 0 };
            cfg.flows[1] = raw;
            cfg.output = 1;
        });
        step(&mut gpu, 0, false);
        let got = measured(&step(&mut gpu, 1, true).unwrap());
        assert!(got[0].abs() < 0.075 && got[1].abs() < 0.075, "{got:?}");
        install(&rs, &mut gpu, &pattern([0.3, 0.0]), |cfg| {
            cfg.passes[1] = Pass { effect: Effect::Flow, source: 0, delay: 0 };
            cfg.flows[1] = Params { threshold: 5, ..raw };
            cfg.output = 1;
        });
        step(&mut gpu, 0, false);
        assert!(measured(&step(&mut gpu, 1, true).unwrap())[0].abs() < 0.075);

        // Smear: a textured square moving right 4 px a frame over black, spanning
        // x = 120..144 by tick 20. Everywhere, with no motion it is Echo: the past stays
        // where it was and fades. At 100% the past travels with the square, so little is
        // left behind. At 300% Spread carries the motion past the leading edge, and the
        // past is thrown ahead of the square.
        let square = TRANSFER.replace(
            "return value;",
            "let x = p.x - 40.0 - 4.0 * controls.x;
    if x > 0.0 && x < 24.0 && abs(p.y - 72.0) < 12.0 {
        let s = 0.6 + 0.2 * sin(p.y * 0.7) * sin(x * 0.9);
        return vec4<f32>(vec3<f32>(s), 1.0);
    }
    return vec4<f32>(0.0, 0.0, 0.0, 1.0);",
        );
        let mut row = |hold, amount, spread| {
            install(&rs, &mut gpu, &square, |cfg: &mut Settings| {
                smear_example(cfg);
                cfg.flows[1] = Params { smoothing: 0, ..Default::default() };
                cfg.smears[2] =
                    Smear { flow_bus: 1, flow_delay: 0, hold, amount, spread, persistence: 90, ..Default::default() };
            });
            for tick in 0..20 {
                step(&mut gpu, tick, false);
            }
            let image = step(&mut gpu, 20, true).unwrap();
            [90, 110, 130, 150, 160].map(|x| image[(72 * W + x) * 4])
        };
        let echo = row(Hold::Everywhere, 0, 0);
        let carried = row(Hold::Everywhere, 100, 0);
        let thrown = row(Hold::Everywhere, 300, 12);
        assert!(echo[1] > 40 && echo[1] > echo[0] && echo[3] < 8, "echo {echo:?}");
        assert!(carried[2] > 100 && carried[1] < echo[1] / 2 && carried[3] < 8, "carried {carried:?}");
        assert!(thrown[3] > 40 && thrown[3] > carried[3] + 30, "thrown {thrown:?}");
        // Moving parts only: a still picture passes straight through, no ghosts.
        install(&rs, &mut gpu, &pattern([0.0, 0.0]), |cfg: &mut Settings| {
            smear_example(cfg);
            cfg.flows[1] = Params { smoothing: 0, ..Default::default() };
        });
        for tick in 0..3 {
            step(&mut gpu, tick, false);
        }
        let image = step(&mut gpu, 3, true).unwrap();
        install(&rs, &mut gpu, &pattern([0.0, 0.0]), |cfg| cfg.output = 0);
        assert_eq!(image, step(&mut gpu, 0, true).unwrap());
    }
}
