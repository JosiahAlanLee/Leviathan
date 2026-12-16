//! Time Machine and slit-scan, after TouchDesigner's Time Machine TOP and the
//! slit-scan patches built from Jitter's matrix sets. The pass keeps its input's last
//! frames in a texture array and shows each pixel from its own moment: chosen by its
//! place in the frame (slit-scan) or by a channel of a map bus. Project files store
//! enum names and bounded integers, never shader text.
use super::*;

/// Four seconds of Composition mode's 60 Hz ticks, inside the default limit of 256 array layers.
pub(super) const MAX_FRAMES: u16 = 240;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Moment {
    /// Each pixel's place in the frame chooses its moment.
    #[default]
    Slit,
    /// A channel of another bus chooses each pixel's moment.
    Map,
}

/// Where the newest moment shows; the opposite side shows the oldest.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Newest {
    #[default]
    Left,
    Right,
    Top,
    Bottom,
    Centre,
    Edges,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Channel {
    #[default]
    Luma,
    Red,
    Green,
    Blue,
    Alpha,
}

/// The size of the stored frames against the graph's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Resolution {
    Full,
    #[default]
    Half,
    Quarter,
}

impl Resolution {
    pub(super) fn divisor(self) -> u32 {
        match self {
            Resolution::Full => 1,
            Resolution::Half => 2,
            Resolution::Quarter => 4,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Params {
    from: Moment,
    newest: Newest,
    map_bus: u8,
    map_delay: u8,
    channel: Channel,
    /// For a map: light is the past instead of the present.
    invert: bool,
    /// How many frames are kept: the oldest moment shown is this many ticks back.
    frames: u16,
    resolution: Resolution,
    /// Mix the two nearest stored frames instead of stepping between them.
    blend: bool,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            from: Moment::Slit,
            newest: Newest::Left,
            map_bus: 0,
            map_delay: 1,
            channel: Channel::Luma,
            invert: false,
            frames: 60,
            resolution: Resolution::Half,
            blend: true,
        }
    }
}

impl Params {
    pub(super) fn validate(self, bus: usize) -> Result<(), String> {
        let route_ok = usize::from(self.map_bus) < MAX_BUSES
            && self.map_delay <= MAX_DELAY
            && (self.map_delay > 0 || usize::from(self.map_bus) < bus);
        if !route_ok || !(2..=MAX_FRAMES).contains(&self.frames) {
            return Err(format!("Invalid time machine settings on bus {}", LABELS[bus]));
        }
        Ok(())
    }

    pub(super) fn route(self) -> Option<(usize, u8)> {
        (self.from == Moment::Map).then_some((usize::from(self.map_bus), self.map_delay))
    }

    /// The stored frames' size.
    fn size(self, width: u32, height: u32) -> (u32, u32) {
        let d = self.resolution.divisor();
        (width.div_ceil(d), height.div_ceil(d))
    }

    /// Bytes of stored frames, counted against the graph's memory budget.
    pub(super) fn storage(self, width: u32, height: u32) -> u64 {
        let (w, h) = self.size(width, height);
        u64::from(self.frames) * u64::from(w) * u64::from(h) * 4
    }

    pub(super) fn edit(&mut self, ui: &mut egui::Ui, bus: usize, buses: usize) {
        ui.horizontal_wrapped(|ui| {
            ui.label("Moment from");
            ui.selectable_value(&mut self.from, Moment::Slit, "Position (slit-scan)");
            ui.selectable_value(&mut self.from, Moment::Map, "Map bus");
        });
        if self.from == Moment::Slit {
            ui.horizontal_wrapped(|ui| {
                ui.label("Newest at");
                for newest in [Newest::Left, Newest::Right, Newest::Top, Newest::Bottom, Newest::Centre, Newest::Edges] {
                    ui.selectable_value(&mut self.newest, newest, format!("{newest:?}"));
                }
            })
            .response
            .on_hover_text("The newest moment shows here and the oldest on the opposite side.");
        } else {
            ui.horizontal_wrapped(|ui| {
                ui.label("Map");
                for (i, name) in LABELS.iter().enumerate().take(buses) {
                    ui.selectable_value(&mut self.map_bus, i as u8, *name);
                }
                let min = u8::from(usize::from(self.map_bus) >= bus);
                self.map_delay = self.map_delay.max(min);
                ui.add(egui::DragValue::new(&mut self.map_delay).range(min..=MAX_DELAY).prefix("Delay "));
                egui::ComboBox::from_id_salt("time channel")
                    .width(64.0)
                    .selected_text(format!("{:?}", self.channel))
                    .show_ui(ui, |ui| {
                        for channel in [Channel::Luma, Channel::Red, Channel::Green, Channel::Blue, Channel::Alpha] {
                            ui.selectable_value(&mut self.channel, channel, format!("{channel:?}"));
                        }
                    });
                ui.checkbox(&mut self.invert, "Invert");
            })
            .response
            .on_hover_text("Dark parts of the map show the present and light parts the oldest frame; Invert swaps them.");
        }
        ui.horizontal_wrapped(|ui| {
            ui.add(egui::DragValue::new(&mut self.frames).range(2..=MAX_FRAMES).suffix(" frames"))
                .on_hover_text("How far back the oldest moment is. In Composition mode, 60 frames is one second.");
            egui::ComboBox::from_id_salt("time resolution")
                .width(72.0)
                .selected_text(format!("{:?}", self.resolution))
                .show_ui(ui, |ui| {
                    for resolution in [Resolution::Full, Resolution::Half, Resolution::Quarter] {
                        ui.selectable_value(&mut self.resolution, resolution, format!("{resolution:?}"));
                    }
                })
                .response
                .on_hover_text("The stored frames' size. Half keeps a quarter of the memory and softens the past slightly.");
            ui.checkbox(&mut self.blend, "Blend").on_hover_text("Mix neighbouring frames for smooth time instead of steps.");
        });
    }

    /// Draws the input into one layer of the store, averaging the input texels each
    /// stored texel covers.
    fn store_shader(self) -> String {
        format!(
            "{helpers}
const SCALE = {scale:?};
@fragment fn fs_main(@builtin(position) pos: vec4f) -> @location(0) vec4f {{
    if SCALE == 1.0 {{
        return textureLoad(primary_image, vec2i(pos.xy), 0);
    }}
    let size = vec2f(textureDimensions(primary_image));
    let base = floor(pos.xy) * SCALE;
    // A bilinear tap on a texel corner averages the 2×2 block around it.
    let taps = SCALE / 2.0;
    var sum = vec4f(0.0);
    for (var j = 0.0; j < taps; j += 1.0) {{
        for (var i = 0.0; i < taps; i += 1.0) {{
            sum += textureSampleLevel(primary_image, linear_filter, (base + vec2f(i, j) * 2.0 + 1.0) / size, 0.0);
        }}
    }}
    return sum / (taps * taps);
}}",
            helpers = leviathan_gpu::PROCESS_WGSL,
            scale = self.resolution.divisor() as f32,
        )
    }

    pub(super) fn shader(self) -> String {
        format!(
            "{helpers}
@group(0) @binding(8) var frames: texture_2d_array<f32>;
struct Store {{ head: u32, filled: u32, count: u32, unused: u32 }}
@group(0) @binding(9) var<uniform> store: Store;
const from_map = {from_map};
const newest = {newest}u;
const channel = {channel}u;
const invert = {invert};
const blend = {blend};
{body}",
            helpers = leviathan_gpu::PROCESS_WGSL,
            from_map = self.from == Moment::Map,
            newest = self.newest as u32,
            channel = self.channel as u32,
            invert = self.invert,
            blend = self.blend,
            body = TIME_WGSL,
        )
    }
}

const TIME_WGSL: &str = r#"
// How far into the past this pixel looks: 0 is now, 1 is the oldest frame kept.
fn moment(pos: vec2f, size: vec2f) -> f32 {
    if from_map {
        let m = textureLoad(auxiliary_image, vec2i(pos), 0);
        var t = luma(m.rgb);
        if channel == 1u { t = m.r; }
        if channel == 2u { t = m.g; }
        if channel == 3u { t = m.b; }
        if channel == 4u { t = m.a; }
        if invert { t = 1.0 - t; }
        return clamp(t, 0.0, 1.0);
    }
    let uv = pos / size;
    let aspect = vec2f(size.x / size.y, 1.0);
    let r = length((uv - 0.5) * aspect) / length(0.5 * aspect);
    switch newest {
        case 1u: { return 1.0 - uv.x; }
        case 2u: { return uv.y; }
        case 3u: { return 1.0 - uv.y; }
        case 4u: { return r; }
        case 5u: { return 1.0 - r; }
        default: { return uv.x; }
    }
}

// The frame `back` ticks before the newest, never older than the oldest stored.
fn past(uv: vec2f, back: u32) -> vec4f {
    let k = min(back, store.filled - 1u);
    let layer = (store.head + store.count - k) % store.count;
    return textureSampleLevel(frames, linear_filter, uv, i32(layer), 0.0);
}

@fragment fn fs_main(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let size = vec2f(textureDimensions(primary_image));
    let uv = pos.xy / size;
    // A fixed time scale: the oldest side waits on the first frame until the store fills.
    let back = moment(pos.xy, size) * f32(store.count - 1u);
    if !blend {
        return past(uv, u32(round(back)));
    }
    let k = floor(back);
    return mix(past(uv, u32(k)), past(uv, u32(k) + 1u), back - k);
}
"#;

/// A Time Machine bus's stored frames and its two pipelines.
pub(super) struct Stage {
    layers: Vec<wgpu::TextureView>,
    pub(super) frames: wgpu::TextureView,
    pub(super) uniform: wgpu::Buffer,
    store: wgpu::RenderPipeline,
    show: wgpu::RenderPipeline,
    /// One per tick of the graph's period: the bus's inputs with the real store bound.
    pub(super) groups: Vec<wgpu::BindGroup>,
    head: u32,
    filled: u32,
}

impl Stage {
    pub(super) fn new(
        rs: &egui_wgpu::RenderState,
        layout: &wgpu::PipelineLayout,
        format: wgpu::TextureFormat,
        params: Params,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        let device = &rs.device;
        let (w, h) = params.size(width, height);
        let count = u32::from(params.frames);
        if count > device.limits().max_texture_array_layers {
            return Err(format!("This GPU keeps at most {} frames", device.limits().max_texture_array_layers));
        }
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("time machine frames"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: count },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: STORE_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let layers = (0..count)
            .map(|layer| {
                texture.create_view(&wgpu::TextureViewDescriptor {
                    dimension: Some(wgpu::TextureViewDimension::D2),
                    base_array_layer: layer,
                    array_layer_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        let frames = texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("time machine store"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Ok(Self {
            layers,
            frames,
            uniform,
            store: GpuPingPong::compile_pipeline(rs, layout, STORE_FORMAT, &params.store_shader())?,
            show: GpuPingPong::compile_pipeline(rs, layout, format, &params.shader())?,
            groups: Vec::new(),
            head: count - 1,
            filled: 0,
        })
    }

    pub(super) fn clear(&mut self) {
        self.head = self.layers.len() as u32 - 1;
        self.filled = 0;
    }

    /// Store this tick's input, then show the bus from the stored frames.
    pub(super) fn encode(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        view: &wgpu::TextureView,
        input: &wgpu::BindGroup,
        tick: usize,
        audio: &wgpu::BindGroup,
    ) {
        let count = self.layers.len() as u32;
        self.head = (self.head + 1) % count;
        self.filled = (self.filled + 1).min(count);
        // The graph submits each tick on its own, so only this tick's draws see this write.
        let bytes: Vec<u8> = [self.head, self.filled, count, 0].iter().flat_map(|v| v.to_le_bytes()).collect();
        queue.write_buffer(&self.uniform, 0, &bytes);
        draw(encoder, &self.layers[self.head as usize], &self.store, input, audio, 3);
        draw(encoder, view, &self.show, &self.groups[tick], audio, 3);
    }
}

/// Stored frames keep display values, like the presentation target.
pub(super) const STORE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_machine_settings_validate_and_round_trip() {
        let mut cfg = Settings::default();
        assert!(!serde_json::to_string(&cfg).unwrap().contains("times"));
        cfg.passes[3] = Pass { effect: Effect::TimeMachine, source: 2, delay: 0 };
        cfg.times[3] = Params { from: Moment::Map, map_bus: 1, map_delay: 5, channel: Channel::Red, frames: 120, ..Default::default() };
        // The map is a graph edge: B keeps five ticks back for it. The stored frames are
        // storage, not history.
        assert_eq!(cfg.plan().unwrap().ring(1), 6);
        cfg.times[3].from = Moment::Slit;
        assert_eq!(cfg.plan().unwrap().ring(1), 2);
        cfg.times[3].from = Moment::Map;
        let saved = serde_json::to_string(&cfg).unwrap();
        assert!(saved.contains(r#""effect":"TimeMachine""#) && saved.contains(r#""channel":"Red""#));
        assert_eq!(serde_json::from_str::<Settings>(&saved).unwrap(), cfg);
        assert!(serde_json::from_str::<Params>(r#"{"shader":"x"}"#).is_err());
        assert_eq!(Params::default().route(), None);
        for bad in [
            Params { frames: 1, ..Default::default() },
            Params { frames: MAX_FRAMES + 1, ..Default::default() },
            Params { map_bus: MAX_BUSES as u8, ..Default::default() },
            Params { map_bus: 3, map_delay: 0, ..Default::default() },
            Params { map_delay: MAX_DELAY + 1, ..Default::default() },
        ] {
            assert!(bad.validate(3).is_err(), "{bad:?}");
        }
        // 240 full-size frames at 1280×720 don't fit the 256 MiB budget; half size does.
        cfg.width = 1280;
        cfg.height = 720;
        cfg.half_float = false;
        cfg.times[3] = Params { frames: MAX_FRAMES, resolution: Resolution::Full, ..Default::default() };
        assert!(cfg.plan().is_err());
        cfg.times[3].resolution = Resolution::Half;
        assert!(cfg.plan().is_ok());
        assert_eq!(cfg.times[3].storage(1280, 720), 240 * 640 * 360 * 4);
    }

    #[test]
    fn every_time_machine_shader_validates() {
        let check = |source: String| {
            let module = wgpu::naga::front::wgsl::parse_str(&source).unwrap_or_else(|e| panic!("{e}"));
            wgpu::naga::valid::Validator::new(wgpu::naga::valid::ValidationFlags::all(), wgpu::naga::valid::Capabilities::empty())
                .validate(&module)
                .unwrap_or_else(|e| panic!("{e:?}"));
            leviathan_gpu::validate_wgsl_contract(&source).unwrap();
        };
        for resolution in [Resolution::Full, Resolution::Half, Resolution::Quarter] {
            check(Params { resolution, ..Default::default() }.store_shader());
        }
        for newest in [Newest::Left, Newest::Right, Newest::Top, Newest::Bottom, Newest::Centre, Newest::Edges] {
            for blend in [false, true] {
                check(Params { newest, blend, ..Default::default() }.shader());
            }
        }
        for channel in [Channel::Luma, Channel::Red, Channel::Green, Channel::Blue, Channel::Alpha] {
            check(Params { from: Moment::Map, channel, invert: true, ..Default::default() }.shader());
        }
    }

    const W: usize = 64;
    const H: usize = 36;

    #[test]
    #[ignore = "requires a wgpu adapter"]
    fn slit_scan_and_map_show_each_pixel_its_own_moment() {
        let rs = crate::gpu_view::tests::headless_render_state();
        let mut gpu = GpuPingPong::new(&rs, W as u32, H as u32);
        // A shows this tick's number as grey, with alpha black on the left half and
        // white on the right as a map. B is the pass under test, reading A.
        let scene = TRANSFER.replace(
            "return value;",
            "return vec4<f32>(controls.xxx, select(0.0, 1.0, p.x > 32.0));",
        );
        let run_as = |gpu: &mut GpuPingPong, params: Params, ticks: u32, half_float: bool| -> Vec<u8> {
            let mut cfg = Settings { width: W as u32, height: H as u32, half_float, output: 1, ..Default::default() };
            cfg.passes = vec![
                Pass { effect: Effect::Scene, source: 0, delay: 1 },
                Pass { effect: Effect::TimeMachine, source: 0, delay: 0 },
            ];
            cfg.times[1] = params;
            let mut graph = Graph::new(gpu, cfg, &scene).unwrap();
            graph.clear(&rs);
            gpu.graph = Some(graph);
            let mut image = Vec::new();
            for t in 0..ticks {
                gpu.step(
                    &VisualUniforms { beat: t as f32 / 255.0, ..Default::default() },
                    &Default::default(),
                    &Default::default(),
                    None,
                    Some(Default::default()),
                );
                let _ = rs.device.poll(wgpu::Maintain::Wait);
                let read = gpu.optical_readback.as_mut().unwrap();
                let (_, rx) = read.pending.take().unwrap();
                rx.recv().unwrap().unwrap();
                image = read.buffer.slice(..).get_mapped_range().to_vec();
                read.buffer.unmap();
            }
            image
        };
        let run = |gpu: &mut GpuPingPong, params: Params, ticks: u32| run_as(gpu, params, ticks, false);
        let at = |image: &[u8], x: usize| image[(H / 2 * W + x) * 4];
        let row = |image: &[u8]| (0..W).map(|x| at(image, x)).collect::<Vec<_>>();
        // Slit-scan, newest at the left over 31 frames, full size, no blend: at tick 40
        // the left column is tick 40 and the right column 30 ticks earlier.
        let slit = Params { frames: 31, resolution: Resolution::Full, blend: false, ..Default::default() };
        let image = run(&mut gpu, slit, 41);
        assert_eq!((at(&image, 0), at(&image, W / 2), at(&image, W - 1)), (40, 25, 10));
        assert!(row(&image).windows(2).all(|p| p[0] >= p[1]), "{:?}", row(&image));
        // Half-float buses store the same moments.
        let image = run_as(&mut gpu, slit, 41, true);
        assert_eq!((at(&image, 0), at(&image, W / 2), at(&image, W - 1)), (40, 25, 10));
        // Newest at the right mirrors it; top and bottom don't vary along a row.
        let image = run(&mut gpu, Params { newest: Newest::Right, ..slit }, 41);
        assert_eq!((at(&image, 0), at(&image, W - 1)), (10, 40));
        let image = run(&mut gpu, Params { newest: Newest::Top, ..slit }, 41);
        assert!(row(&image).iter().all(|&v| v == at(&image, 0)) && image[4 * W / 2] > image[4 * (W * (H - 1))]);
        // Before the store fills, the old side holds the first frame rather than black.
        let image = run(&mut gpu, slit, 6);
        assert_eq!((at(&image, 0), at(&image, W - 1)), (5, 0));
        let image = run(&mut gpu, slit, 1);
        assert!(image.chunks_exact(4).all(|p| p[0] == 0 && p[1] == 0 && p[2] == 0));
        // Blend moves smoothly between stored frames: no step along the row is more
        // than one tick, where stepping jumps between whole ticks.
        let image = run(&mut gpu, Params { blend: true, ..slit }, 41);
        assert!(row(&image).windows(2).all(|p| p[0] >= p[1] && p[0] - p[1] <= 1), "{:?}", row(&image));
        // Half and quarter size keep the same moments.
        for resolution in [Resolution::Half, Resolution::Quarter] {
            let image = run(&mut gpu, Params { resolution, ..slit }, 41);
            assert_eq!((at(&image, 0), at(&image, W - 1)), (40, 10), "{resolution:?}");
        }
        // A map from A's alpha: the black left half is now, the white right half the
        // oldest frame; Invert swaps them.
        let map = Params { from: Moment::Map, map_bus: 0, map_delay: 0, channel: Channel::Alpha, ..slit };
        let image = run(&mut gpu, map, 41);
        assert_eq!((at(&image, 0), at(&image, W - 1)), (40, 10));
        let image = run(&mut gpu, Params { invert: true, ..map }, 41);
        assert_eq!((at(&image, 0), at(&image, W - 1)), (10, 40));
        // Luma 40/255 looks back 40/255 × 30 ≈ 4.7, so five frames, everywhere.
        let image = run(&mut gpu, Params { channel: Channel::Luma, ..map }, 41);
        assert!(row(&image).iter().all(|&v| v == 35), "{:?}", row(&image));
    }
}
