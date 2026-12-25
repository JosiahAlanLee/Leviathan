//! Light: lamps drawn on one bus shine on bodies drawn on another, with soft shadows,
//! coloured bleed and light soaking through. `leviathan_gpu::light` has the method.
//! Nothing carries over between frames, so any frame can be drawn on its own.
//! Project files store enum names and bounded integers, never shader text.
use super::*;
use leviathan_gpu::light::{self, Outside, LIGHT_WGSL};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum View {
    /// Lamps, lit bodies and haze.
    #[default]
    Lit,
    /// The bare light, to multiply with or to read as sound.
    Light,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Detail {
    Low,
    #[default]
    Medium,
    High,
}

impl Detail {
    pub(super) fn cells(self) -> u32 { light::SIZES[self as usize] }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Params {
    view: View,
    detail: Detail,
    /// The bus that blocks light: brightness is density, hue the colour passed on.
    bodies: u8,
    bodies_delay: u8,
    /// Whether open space shows a picture of its own, which light falls on freely.
    ground: bool,
    ground_bus: u8,
    ground_delay: u8,
    power_pct: u16,
    exposure_pct: u16,
    /// Optical depth of a fully bright body across the picture's height.
    density: u16,
    /// Share of the light a body passes on rather than absorbs.
    scatter_pct: u8,
    /// 0: light spreads inside like milk. 100: it goes straight through, like stained glass.
    stain_pct: u8,
    /// Times light may be passed on.
    bounces: u8,
    /// Hundredths of optical depth across the picture's height.
    haze_pct: u16,
    air_pct: u8,
    relief_pct: u16,
    shine_pct: u16,
    sky: [u8; 3],
    horizon: [u8; 3],
    sky_pct: u16,
    sun: [u8; 3],
    sun_pct: u16,
    sun_deg: u16,
    sun_size_deg: u8,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            view: View::Lit,
            detail: Detail::Medium,
            bodies: 0,
            bodies_delay: 1,
            ground: false,
            ground_bus: 0,
            ground_delay: 1,
            power_pct: 100,
            exposure_pct: 100,
            density: 60,
            scatter_pct: 90,
            stain_pct: 0,
            bounces: 3,
            haze_pct: 50,
            air_pct: 30,
            relief_pct: 0,
            shine_pct: 30,
            sky: [120, 160, 255],
            horizon: [255, 170, 110],
            sky_pct: 0,
            sun: [255, 236, 205],
            sun_pct: 0,
            sun_deg: 60,
            sun_size_deg: 6,
        }
    }
}

fn linear(rgb: [u8; 3], percent: u16) -> [f32; 3] {
    rgb.map(|c| (f32::from(c) / 255.0).powf(2.2) * f32::from(percent) / 100.0)
}

fn valid_route(bus: usize, source: u8, delay: u8) -> bool {
    usize::from(source) < MAX_BUSES && delay <= MAX_DELAY && (delay > 0 || usize::from(source) < bus)
}

fn route_editor(ui: &mut egui::Ui, bus: usize, buses: usize, source: &mut u8, delay: &mut u8) {
    for (i, name) in LABELS.iter().enumerate().take(buses) {
        ui.selectable_value(source, i as u8, *name);
    }
    let min = u8::from(usize::from(*source) >= bus);
    *delay = (*delay).max(min);
    ui.add(egui::DragValue::new(delay).range(min..=MAX_DELAY).prefix("Delay "));
}

impl Params {
    /// Bus B is thin and translucent, lit by A from within and by a low sun.
    pub(super) fn leaf() -> Self {
        Self { bodies: 1, bodies_delay: 0, density: 14, scatter_pct: 97, power_pct: 45, relief_pct: 50, shine_pct: 40, sky_pct: 25, sun_pct: 35, sun_deg: 125, haze_pct: 15, air_pct: 15, detail: Detail::High, ..Default::default() }
    }

    pub(super) fn validate(self, bus: usize) -> Result<(), String> {
        if !valid_route(bus, self.bodies, self.bodies_delay)
            || !valid_route(bus, self.ground_bus, self.ground_delay)
            || self.power_pct > 1000
            || self.exposure_pct > 1000
            || self.density > 400
            || self.scatter_pct > 100
            || self.stain_pct > 100
            || !(1..=8).contains(&self.bounces)
            || self.haze_pct > 400
            || self.air_pct > 100
            || self.relief_pct > 400
            || self.shine_pct > 400
            || self.sky_pct > 400
            || self.sun_pct > 400
            || self.sun_deg > 360
            || !(2..=90).contains(&self.sun_size_deg)
        {
            return Err(format!("Invalid light settings on bus {}", LABELS[bus]));
        }
        Ok(())
    }

    /// The bodies, and the ground if there is one.
    pub(super) fn routes(self) -> (Option<Route>, Option<Route>) {
        (
            Some((self.bodies.into(), self.bodies_delay)),
            self.ground.then_some((self.ground_bus.into(), self.ground_delay)),
        )
    }

    pub(super) fn storage(self) -> u64 { light::storage(self.detail.cells()) }

    fn outside(self) -> Outside {
        Outside {
            sky: [linear(self.sky, self.sky_pct), linear(self.horizon, self.sky_pct)],
            sun: linear(self.sun, self.sun_pct),
            sun_angle: f32::from(self.sun_deg).to_radians(),
            sun_size: f32::from(self.sun_size_deg).to_radians(),
        }
    }

    pub(super) fn edit(&mut self, ui: &mut egui::Ui, bus: usize, buses: usize) {
        ui.small("The main input is the lamps: colour is their light, brightness its strength.");
        ui.horizontal_wrapped(|ui| {
            ui.label("Bodies").on_hover_text("What is in the way. Brightness is how dense it is, hue the colour of light it passes on.");
            route_editor(ui, bus, buses, &mut self.bodies, &mut self.bodies_delay);
        });
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut self.ground, "Ground").on_hover_text("A picture that light falls on without being blocked, such as a table or a stone slab.");
            if self.ground { route_editor(ui, bus, buses, &mut self.ground_bus, &mut self.ground_delay); }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Show");
            ui.selectable_value(&mut self.view, View::Lit, "Picture");
            ui.selectable_value(&mut self.view, View::Light, "Light only").on_hover_text("The light without lamps or bodies, for Process or the optical reader.");
            ui.label("Detail");
            for detail in [Detail::Low, Detail::Medium, Detail::High] {
                ui.selectable_value(&mut self.detail, detail, format!("{detail:?}"));
            }
        }).response.on_hover_text("Detail sharpens the shadows of small things. Bodies are always drawn at full size.");
        ui.horizontal_wrapped(|ui| {
            ui.add(egui::DragValue::new(&mut self.power_pct).range(0..=1000).prefix("Power ").suffix("%"));
            ui.add(egui::DragValue::new(&mut self.exposure_pct).range(0..=1000).prefix("Exposure ").suffix("%"));
            ui.add(egui::DragValue::new(&mut self.density).range(0..=400).prefix("Density "))
                .on_hover_text("5 to 30 looks like jelly, petals or wax. Above 100 looks like stone. 0 leaves the bodies out, to light only the ground.");
            ui.add(egui::DragValue::new(&mut self.scatter_pct).range(0..=100).prefix("Scatter ").suffix("%"))
                .on_hover_text("How much light a body passes on rather than absorbs.");
            ui.add(egui::DragValue::new(&mut self.stain_pct).range(0..=100).prefix("Stain ").suffix("%"))
                .on_hover_text("0% spreads light inside a body, like milk. 100% lets it straight through in the body's colour, like stained glass.");
            ui.add(egui::DragValue::new(&mut self.bounces).range(1..=8).prefix("Bounces "))
                .on_hover_text("How often light may be passed on. Each one solves the whole picture again.");
        });
        ui.horizontal_wrapped(|ui| {
            ui.add(egui::DragValue::new(&mut self.haze_pct).range(0..=400).prefix("Haze ").suffix("%"));
            ui.add(egui::DragValue::new(&mut self.air_pct).range(0..=100).prefix("Air ").suffix("%"))
                .on_hover_text("How visible light is in open space.");
            ui.add(egui::DragValue::new(&mut self.relief_pct).range(0..=400).prefix("Relief ").suffix("%"))
                .on_hover_text("Shades brightness as height, from the side the light comes from.");
            ui.add_enabled(self.relief_pct > 0, egui::DragValue::new(&mut self.shine_pct).range(0..=400).prefix("Shine ").suffix("%"));
        });
        ui.horizontal_wrapped(|ui| {
            ui.add(egui::DragValue::new(&mut self.sky_pct).range(0..=400).prefix("Sky ").suffix("%"));
            ui.color_edit_button_srgb(&mut self.sky).on_hover_text("From above");
            ui.color_edit_button_srgb(&mut self.horizon).on_hover_text("From below");
            ui.add(egui::DragValue::new(&mut self.sun_pct).range(0..=400).prefix("Sun ").suffix("%"));
            ui.color_edit_button_srgb(&mut self.sun);
            ui.add(egui::DragValue::new(&mut self.sun_deg).range(0..=360).prefix("Angle ").suffix("°"))
                .on_hover_text("Towards the sun: 90° is overhead.");
            ui.add(egui::DragValue::new(&mut self.sun_size_deg).range(2..=90).prefix("Size ").suffix("°"))
                .on_hover_text("A larger sun casts softer shadows.");
        });
    }

    fn constants(self) -> String {
        let pct = |v: u16| f32::from(v) / 100.0;
        format!(
            "const power = {:?};
const exposure = {:?};
const density = {}.0;
const scattering = {:?};
const stain = {:?};
const haze = {:?};
const air = {:?};
const relief = {:?};
const shine = {:?};
const has_ground = {};
const light_only = {};
",
            pct(self.power_pct), pct(self.exposure_pct), self.density, pct(self.scatter_pct.into()),
            pct(self.stain_pct.into()), pct(self.haze_pct), pct(self.air_pct.into()), pct(self.relief_pct),
            pct(self.shine_pct), self.ground, self.view == View::Light,
        )
    }

    fn picture_shader(self) -> String {
        format!(
            "{}
@group(0) @binding(7) var ground_image: texture_2d<f32>;
@group(0) @binding(8) var light_image: texture_2d_array<f32>;
{}{SHARED}{PICTURE}",
            leviathan_gpu::PROCESS_WGSL,
            self.constants(),
        )
    }
}

/// The grid is square and the picture lies across its middle; around it is open space.
const SHARED: &str = r#"
fn grid_scale(size: vec2f, cells: f32) -> f32 { return max(size.x, size.y) / cells; }
fn grid_margin(size: vec2f, cells: f32) -> vec2f { return 0.5 * (cells - size / grid_scale(size, cells)); }
fn to_linear(rgb: vec3f) -> vec3f { return pow(max(rgb, vec3f(0.0)), vec3f(2.2)); }
// Brightness is how much there is, and the rest is its colour.
fn amount(c: vec4f) -> f32 { return clamp(max(c.r, max(c.g, c.b)), 0.0, 1.0) * clamp(c.a, 0.0, 1.0); }
fn tint(c: vec3f) -> vec3f { return to_linear(clamp(c / max(max(c.r, max(c.g, c.b)), 1e-4), vec3f(0.0), vec3f(1.0))); }
"#;

const PREPARE: &str = r#"
struct Level { length: u32, n: u32, orientation: u32, unused: u32 }
struct Matter { lamp: vec4f, sigma: vec4f, albedo: vec4f }
@group(0) @binding(0) var<uniform> level: Level;
@group(0) @binding(1) var<storage, read_write> matter: array<Matter>;
@group(0) @binding(9) var<storage, read_write> emission: array<vec4f>;
@group(0) @binding(11) var lamps: texture_2d<f32>;
@group(0) @binding(12) var bodies: texture_2d<f32>;
@group(0) @binding(13) var smooth_filter: sampler;

@compute @workgroup_size(8, 8) fn prepare(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= level.n || id.y >= level.n { return; }
    let i = id.y * level.n + id.x;
    let size = vec2f(textureDimensions(lamps));
    let cells = f32(level.n);
    let scale = grid_scale(size, cells);
    let corner = (vec2f(id.xy) - grid_margin(size, cells)) * scale;
    // Average every texel the cell covers, four to a tap.
    let taps = clamp(i32(ceil(scale * 0.5)), 1, 8);
    var lamp = vec3f(0.0);
    var body = 0.0;
    var colour = vec3f(0.0);
    var inside = 0.0;
    for (var y = 0; y < taps; y++) {
        for (var x = 0; x < taps; x++) {
            let at = corner + (vec2f(vec2i(x, y)) + 0.5) * scale / f32(taps);
            if any(at < vec2f(0.0)) || any(at >= size) { continue; }
            inside += 1.0;
            let l = textureSampleLevel(lamps, smooth_filter, at / size, 0.0);
            lamp += to_linear(l.rgb) * clamp(l.a, 0.0, 1.0);
            let b = textureSampleLevel(bodies, smooth_filter, at / size, 0.0);
            let there = amount(b);
            body += there;
            colour += there * tint(b.rgb);
        }
    }
    let count = f32(taps * taps);
    colour /= max(body, 1e-6);
    // Measured across the picture's height, so Detail changes neither light nor shade.
    let cell = scale / size.y;
    let thick = density * cell * body / count;
    let fog = haze * cell * inside / count;
    let stopped = thick * mix(vec3f(1.0), 1.0 - colour, stain);
    let passed = thick * scattering * (1.0 - stain) * colour;
    let sigma = stopped + fog;
    matter[i].lamp = vec4f(lamp / count * power * 220.0 * cell, 0.0);
    matter[i].sigma = vec4f(sigma, 0.0);
    matter[i].albedo = vec4f((passed + fog) / max(sigma, vec3f(1e-9)), 0.0);
    emission[i] = matter[i].lamp;
}
"#;

const PICTURE: &str = r#"
fn light_at(cell: vec2f, cells: f32) -> vec3f {
    return textureSampleLevel(light_image, linear_filter, cell / cells, 0, 0.0).rgb;
}
fn height_at(pixel: vec2i, size: vec2i) -> f32 {
    let p = clamp(pixel, vec2i(0), size - 1);
    if has_ground {
        let body = textureLoad(auxiliary_image, p, 0);
        return max(luma(textureLoad(ground_image, p, 0).rgb), select(0.0, amount(body), density > 0.0));
    }
    return amount(textureLoad(auxiliary_image, p, 0));
}

@fragment fn fs_main(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let size = vec2f(textureDimensions(primary_image));
    let cells = f32(textureDimensions(light_image).x);
    let cell = pos.xy / grid_scale(size, cells) + grid_margin(size, cells);
    let light = light_at(cell, cells);
    if light_only { return vec4f(exposure * light, 1.0); }
    let pixel = vec2i(pos.xy);
    let body = textureLoad(auxiliary_image, pixel, 0);
    let there = select(0.0, amount(body), density > 0.0);
    var open = vec3f(air);
    if has_ground { open = to_linear(clamp(textureLoad(ground_image, pixel, 0).rgb, vec3f(0.0), vec3f(1.0))); }
    let skin = mix(scattering, 1.0, stain) * tint(body.rgb);
    var lit = light * mix(open, skin, there);
    if relief > 0.0 {
        // Light grows towards its source, so its slope says which side is lit. Each
        // colour has its own, and two lamps model a bump from both flanks.
        let dx = light_at(cell + vec2f(1.5, 0.0), cells) - light_at(cell - vec2f(1.5, 0.0), cells);
        let dy = light_at(cell + vec2f(0.0, 1.5), cells) - light_at(cell - vec2f(0.0, 1.5), cells);
        let steep = 1.0 / sqrt(dx * dx + dy * dy + 0.0004 * light * light + 1e-12);
        let whole = vec2i(size);
        let slope = vec2f(
            height_at(pixel + vec2i(1, 0), whole) - height_at(pixel - vec2i(1, 0), whole),
            height_at(pixel + vec2i(0, 1), whole) - height_at(pixel - vec2i(0, 1), whole),
        ) * relief * size.y / 180.0;
        let normal = normalize(vec3f(-slope, 1.0));
        // Lamps hang a little above the picture.
        let facing = max((dx * normal.x + dy * normal.y) * steep * 0.8 + 0.6 * normal.z, vec3f(0.0)) / 0.6;
        lit *= mix(vec3f(1.0), facing, min(relief, 1.0));
        let gleam = pow(clamp(facing * 0.6, vec3f(0.0), vec3f(1.0)), vec3f(24.0));
        lit += light * gleam * shine * 0.5;
    }
    let lamp = textureLoad(primary_image, pixel, 0);
    lit += to_linear(lamp.rgb) * clamp(lamp.a, 0.0, 1.0) * power * 2.0;
    return vec4f(pow(1.0 - exp(-exposure * lit), vec3f(1.0 / 2.2)), 1.0);
}
"#;

fn supported(rs: &egui_wgpu::RenderState) -> bool {
    let limits = rs.device.limits();
    limits.max_storage_buffers_per_shader_stage >= 6
        && limits.max_compute_invocations_per_workgroup >= 64
        && rs.adapter.get_downlevel_capabilities().flags.contains(wgpu::DownlevelFlags::COMPUTE_SHADERS)
}

struct Step {
    pipeline: usize,
    group: wgpu::BindGroup,
    size: [u32; 2],
}

/// The solver alone: matter and emission in, light out.
struct Solver {
    cells: u32,
    pipelines: Vec<wgpu::ComputePipeline>,
    first: wgpu::Buffer,
    matter: wgpu::Buffer,
    emission: wgpu::Buffer,
    #[cfg_attr(not(test), allow(dead_code))]
    light: wgpu::Buffer,
    solve: Vec<Step>,
    scatter: Step,
    publish: Step,
    /// The light as one layer, to sample.
    picture: wgpu::TextureView,
}

fn compute(device: &wgpu::Device, module: &wgpu::ShaderModule, entry: &str) -> wgpu::ComputePipeline {
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some(entry),
        layout: None,
        module,
        entry_point: Some(entry),
        compilation_options: Default::default(),
        cache: None,
    })
}

fn module(device: &wgpu::Device, code: String) -> wgpu::ShaderModule {
    device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("light"), source: wgpu::ShaderSource::Wgsl(code.into()) })
}

fn group(device: &wgpu::Device, pipeline: &wgpu::ComputePipeline, entries: &[(u32, wgpu::BindingResource)]) -> wgpu::BindGroup {
    let entries: Vec<_> = entries.iter().map(|(binding, resource)| wgpu::BindGroupEntry { binding: *binding, resource: resource.clone() }).collect();
    device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("light"), layout: &pipeline.get_bind_group_layout(0), entries: &entries })
}

impl Solver {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue, n: u32, outside: &Outside) -> Self {
        let module = module(device, LIGHT_WGSL.into());
        const NAMES: [&str; 6] = ["leaves", "merge_up", "merge_down", "gather", "scatter", "publish"];
        let pipelines: Vec<_> = NAMES.iter().map(|name| compute(device, &module, name)).collect();
        let buffer = |label, size: u64| device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let level = |length: u32, orientation: u32| {
            let uniform = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("light level"), size: 16,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
            });
            let bytes: Vec<u8> = [length, n, orientation, 0].iter().flat_map(|v| v.to_le_bytes()).collect();
            queue.write_buffer(&uniform, 0, &bytes);
            uniform
        };
        let area = u64::from(n) * u64::from(n);
        let matter = buffer("light matter", area * 48);
        let emission = buffer("light emission", area * 16);
        let light = buffer("light", area * 16);
        let table: Vec<u8> = light::tables(n, outside).iter().flatten().flat_map(|v| v.to_le_bytes()).collect();
        let tables = buffer("light tables", table.len() as u64);
        queue.write_buffer(&tables, 0, &table);
        let rays: Vec<_> = light::levels(n).map(|l| buffer("light rays", u64::from(light::rays(n, l)) * light::RAY_BYTES)).collect();
        let widest = light::rays(n, 1).max(light::rays(n, n / 2));
        let adjoints = [0; 2].map(|_| buffer("light adjoints", u64::from(widest) * light::ADJOINT_BYTES));
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("light picture"),
            size: wgpu::Extent3d { width: n, height: n, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let step = |pipeline: usize, size: [u32; 2], entries: &[(u32, wgpu::BindingResource)]| {
            Step { pipeline, group: group(device, &pipelines[pipeline], entries), size }
        };
        let mut solve = Vec::new();
        for orientation in 0..2 {
            for (i, length) in light::levels(n).enumerate() {
                let uniform = level(length, orientation);
                let size = [light::rays(n, length).div_ceil(64), 1];
                if i == 0 {
                    solve.push(step(0, size, &[(0, uniform.as_entire_binding()), (1, matter.as_entire_binding()),
                        (2, emission.as_entire_binding()), (4, rays[0].as_entire_binding())]));
                } else {
                    solve.push(step(1, size, &[(0, uniform.as_entire_binding()),
                        (3, rays[i - 1].as_entire_binding()), (4, rays[i].as_entire_binding())]));
                }
            }
            // The adjoints of each length are only needed for the next shorter one.
            for (i, length) in light::levels(n).enumerate().rev() {
                solve.push(step(2, [light::rays(n, length).div_ceil(64), 1], &[
                    (0, level(length, orientation).as_entire_binding()), (3, rays[i].as_entire_binding()),
                    (5, adjoints[(i + 1) % 2].as_entire_binding()), (6, adjoints[i % 2].as_entire_binding()),
                    (7, tables.as_entire_binding()),
                ]));
            }
            solve.push(step(3, [n.div_ceil(8); 2], &[
                (0, level(1, orientation).as_entire_binding()), (1, matter.as_entire_binding()),
                (2, emission.as_entire_binding()), (5, adjoints[0].as_entire_binding()),
                (7, tables.as_entire_binding()), (8, light.as_entire_binding()),
            ]));
        }
        let scatter = step(4, [(n * n).div_ceil(64), 1], &[
            (1, matter.as_entire_binding()), (8, light.as_entire_binding()), (9, emission.as_entire_binding()),
        ]);
        let first = level(1, 0);
        let storage = texture.create_view(&Default::default());
        let publish = step(5, [n.div_ceil(8); 2], &[
            (0, first.as_entire_binding()), (8, light.as_entire_binding()),
            (10, wgpu::BindingResource::TextureView(&storage)),
        ]);
        let picture = texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default()
        });
        Self { cells: n, pipelines, first, matter, emission, light, solve, scatter, publish, picture }
    }

    fn run(&self, pass: &mut wgpu::ComputePass, bounces: u8) {
        let mut one = |step: &Step| {
            pass.set_pipeline(&self.pipelines[step.pipeline]);
            pass.set_bind_group(0, &step.group, &[]);
            pass.dispatch_workgroups(step.size[0], step.size[1], 1);
        };
        for bounce in 0..bounces {
            if bounce > 0 { one(&self.scatter); }
            self.solve.iter().for_each(&mut one);
        }
        one(&self.publish);
    }
}

pub(super) struct Stage {
    solver: Solver,
    prepare: wgpu::ComputePipeline,
    show: wgpu::RenderPipeline,
    bounces: u8,
    /// One per tick of the graph's period: lamps and bodies to read, then what to show.
    inputs: Vec<wgpu::BindGroup>,
    pub(super) groups: Vec<wgpu::BindGroup>,
}

impl Stage {
    pub(super) fn new(
        rs: &egui_wgpu::RenderState, layout: &wgpu::PipelineLayout, format: wgpu::TextureFormat, params: Params,
        plan: &Plan, views: &[Vec<wgpu::TextureView>], sampler: &wgpu::Sampler, bus: usize,
    ) -> Result<Self, String> {
        if !supported(rs) { return Err("Light needs compute shaders on this adapter".into()); }
        let show = GpuPingPong::compile_pipeline(rs, layout, format, &params.picture_shader())?;
        let device = &rs.device;
        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let solver = Solver::new(device, &rs.queue, params.detail.cells(), &params.outside());
        let prepare = compute(device, &module(device, format!("{}{SHARED}{PREPARE}", params.constants())), "prepare");
        let inputs = (0..plan.period()).map(|tick| {
            let (lamps, slot, _) = plan.reads(bus, tick);
            let (bodies, tap) = plan.second_read(bus, tick);
            group(device, &prepare, &[
                (0, solver.first.as_entire_binding()), (1, solver.matter.as_entire_binding()),
                (9, solver.emission.as_entire_binding()),
                (11, wgpu::BindingResource::TextureView(&views[lamps][slot])),
                (12, wgpu::BindingResource::TextureView(&views[bodies][tap])),
                (13, wgpu::BindingResource::Sampler(sampler)),
            ])
        }).collect();
        if let Some(error) = block_on_wgpu_error(device, device.pop_error_scope()) { return Err(format!("Light: {error}")); }
        Ok(Self { solver, prepare, show, bounces: params.bounces, inputs, groups: Vec::new() })
    }

    pub(super) fn picture(&self) -> &wgpu::TextureView { &self.solver.picture }

    pub(super) fn encode(&self, encoder: &mut wgpu::CommandEncoder, view: &wgpu::TextureView, tick: usize, audio: &wgpu::BindGroup) {
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("light"), timestamp_writes: None });
            pass.set_pipeline(&self.prepare);
            pass.set_bind_group(0, &self.inputs[tick], &[]);
            let groups = self.solver.cells.div_ceil(8);
            pass.dispatch_workgroups(groups, groups, 1);
            self.solver.run(&mut pass, self.bounces);
        }
        draw(encoder, view, &self.show, &self.groups[tick], audio, 3);
    }
}

/// A: lamps. B: glassy scales. C: B lit by A.
pub(super) fn lamps_example(cfg: &mut Settings) {
    while cfg.passes.len() < 3 {
        cfg.add_bus();
    }
    for (bus, kind) in [(0, source::Kind::Lamps), (1, source::Kind::Scales)] {
        cfg.passes[bus] = Pass { effect: Effect::Source(kind), source: 0, delay: 1 };
        cfg.generators[bus] = source::Params::of(kind);
    }
    cfg.passes[2] = Pass { effect: Effect::Light, source: 0, delay: 0 };
    cfg.lights[2] = Params { bodies: 1, bodies_delay: 0, density: 40, stain_pct: 85, haze_pct: 90, detail: Detail::High, ..Default::default() };
    cfg.output = 2;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn light_settings_validate_and_round_trip() {
        let mut cfg = Settings::default();
        assert!(!serde_json::to_string(&cfg).unwrap().contains("lights"));
        cfg.passes[2] = Pass { effect: Effect::Light, source: 1, delay: 0 };
        cfg.lights[2] = Params { bodies: 3, bodies_delay: 5, ground: true, ground_bus: 0, ground_delay: 0, sun_pct: 80, ..Default::default() };
        let plan = cfg.plan().unwrap();
        assert_eq!(plan.ring(3), 6);
        let without = { let mut c = cfg.clone(); c.passes[2].effect = Effect::Copy; c.plan().unwrap().target_bytes };
        assert!(plan.target_bytes >= without + light::storage(256));
        let saved = serde_json::to_string(&cfg).unwrap();
        assert_eq!(serde_json::from_str::<Settings>(&saved).unwrap(), cfg);
        lamps_example(&mut cfg);
        assert!(cfg.plan().is_ok());
        assert!(serde_json::from_str::<Params>(r#"{"shader":"x"}"#).is_err());
        for bad in [
            Params { bodies: MAX_BUSES as u8, ..Default::default() },
            Params { bodies: 2, bodies_delay: 0, ..Default::default() },
            Params { ground_delay: MAX_DELAY + 1, ..Default::default() },
            Params { bounces: 0, ..Default::default() },
            Params { scatter_pct: 101, ..Default::default() },
            Params { sun_size_deg: 1, ..Default::default() },
        ] {
            assert!(bad.validate(2).is_err(), "{bad:?}");
        }
        let shader = Params { ground: true, relief_pct: 100, ..Default::default() }.picture_shader();
        validate_wgsl_contract(&shader).unwrap();
    }

    const N: u32 = 128;
    type Rgb = [f32; 3];
    /// Lamp, extinction and share passed on, for each cell.
    type Cell = (Rgb, Rgb, Rgb);

    /// Mean radiance in every cell.
    fn solve(rs: &egui_wgpu::RenderState, outside: &Outside, bounces: u8, scene: impl Fn(usize, usize) -> Cell) -> Vec<[f64; 3]> {
        let (device, queue) = (&rs.device, &rs.queue);
        let solver = Solver::new(device, queue, N, outside);
        let cells: Vec<Cell> = (0..N as usize).flat_map(|y| (0..N as usize).map(move |x| (x, y))).map(|(x, y)| scene(x, y)).collect();
        let bytes = |values: Vec<Rgb>| -> Vec<u8> {
            values.iter().flat_map(|v| [v[0], v[1], v[2], 0.0]).flat_map(f32::to_le_bytes).collect()
        };
        queue.write_buffer(&solver.matter, 0, &bytes(cells.iter().flat_map(|c| [c.0, c.1, c.2]).collect()));
        queue.write_buffer(&solver.emission, 0, &bytes(cells.iter().map(|c| c.0).collect()));
        let read = device.create_buffer(&wgpu::BufferDescriptor {
            label: None, size: solver.light.size(), usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        solver.run(&mut encoder.begin_compute_pass(&Default::default()), bounces);
        encoder.copy_buffer_to_buffer(&solver.light, 0, &read, 0, read.size());
        queue.submit([encoder.finish()]);
        read.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
        let _ = device.poll(wgpu::Maintain::Wait);
        let data = read.slice(..).get_mapped_range();
        data.chunks_exact(16).map(|c| std::array::from_fn(|i| {
            f64::from(f32::from_le_bytes(c[i * 4..i * 4 + 4].try_into().unwrap())) / std::f64::consts::TAU
        })).collect()
    }

    fn at(x: usize, y: usize) -> usize { y * N as usize + x }
    fn worst(light: &[[f64; 3]], expected: f64) -> f64 {
        light.iter().flatten().map(|v| (v - expected).abs()).fold(0.0, f64::max)
    }
    const NOTHING: Cell = ([0.0; 3], [0.0; 3], [0.0; 3]);

    #[test]
    #[ignore = "requires a wgpu adapter"]
    fn an_even_sky_stays_even_and_matter_that_absorbs_nothing_is_invisible_in_it() {
        let rs = crate::gpu_view::tests::headless_render_state();
        let sky = Outside { sky: [[1.0; 3]; 2], ..Default::default() };
        let error = worst(&solve(&rs, &sky, 1, |_, _| NOTHING), 1.0);
        assert!(error < 0.004, "empty: {error}");
        let blob = |x: usize, y: usize| {
            if x.abs_diff(70).pow(2) + y.abs_diff(50).pow(2) < 400 { ([0.0; 3], [0.05; 3], [1.0; 3]) } else { NOTHING }
        };
        let error = worst(&solve(&rs, &sky, 24, blob), 1.0);
        assert!(error < 0.01, "a white body in white light: {error}");
    }

    #[test]
    #[ignore = "requires a wgpu adapter"]
    fn light_there_equals_light_back() {
        let rs = crate::gpu_view::tests::headless_render_state();
        let wall = |x: usize, y: usize| if (60..64).contains(&x) && y > 58 { [0.4, 0.05, 3.0] } else { [0.01, 0.0, 0.02] };
        let dark = Outside::default();
        let lit = |lamp: (usize, usize)| solve(&rs, &dark, 1, |x, y| {
            (if (x, y) == lamp { [10.0; 3] } else { [0.0; 3] }, wall(x, y), [0.0; 3])
        });
        for (a, b) in [((20, 40), (100, 70)), ((31, 90), (77, 101)), ((64, 3), (59, 120))] {
            let (there, back) = (lit(a)[at(b.0, b.1)], lit(b)[at(a.0, a.1)]);
            for c in 0..3 {
                assert!((there[c] - back[c]).abs() <= 0.01 * there[c].max(back[c]) + 1e-6, "{a:?} to {b:?}: {there:?} {back:?}");
            }
        }
    }

    /// Follow rays by brute force from the middle of a cell, averaging over its area.
    fn traced(scene: &impl Fn(usize, usize) -> Cell, x: usize, y: usize) -> [f64; 3] {
        const ANGLES: usize = 480;
        const STEP: f64 = 0.125;
        let mut sum = [0.0; 3];
        for (sx, sy) in [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)] {
            for i in 0..ANGLES {
                let (dy, dx) = ((i as f64 + 0.5) / ANGLES as f64 * std::f64::consts::TAU).sin_cos();
                let (mut px, mut py) = (x as f64 + sx + dx * STEP * 0.5, y as f64 + sy + dy * STEP * 0.5);
                let mut through = [1.0; 3];
                while px >= 0.0 && py >= 0.0 && px < f64::from(N) && py < f64::from(N) {
                    let (lamp, sigma, _) = scene(px as usize, py as usize);
                    for c in 0..3 {
                        let pass = (-f64::from(sigma[c]) * STEP).exp();
                        sum[c] += through[c] * f64::from(lamp[c]) * STEP * (1.0 + pass) * 0.5;
                        through[c] *= pass;
                    }
                    (px, py) = (px + dx * STEP, py + dy * STEP);
                }
            }
        }
        sum.map(|v| v / (4 * ANGLES) as f64)
    }

    #[test]
    #[ignore = "requires a wgpu adapter"]
    fn shadows_agree_with_rays_followed_one_by_one() {
        let rs = crate::gpu_view::tests::headless_render_state();
        // Two coloured lamps, a wall and a pane of red glass.
        let scene = |x: usize, y: usize| {
            let disc = |cx: usize, cy: usize, r: usize| x.abs_diff(cx).pow(2) + y.abs_diff(cy).pow(2) < r * r;
            if disc(30, 40, 6) { ([1.0, 0.6, 0.2], [0.0; 3], [0.0; 3]) }
            else if disc(95, 85, 5) { ([0.1, 0.4, 1.0], [0.0; 3], [0.0; 3]) }
            else if (55..60).contains(&x) && (20..70).contains(&y) { ([0.0; 3], [4.0; 3], [0.0; 3]) }
            else if (75..80).contains(&x) && (60..120).contains(&y) { ([0.0; 3], [0.02, 0.4, 0.4], [0.0; 3]) }
            else { NOTHING }
        };
        let light = solve(&rs, &Outside::default(), 1, scene);
        let (mut error, mut total) = (0.0, 0.0);
        for y in (4..124).step_by(9) {
            for x in (4..124).step_by(9) {
                let expected = traced(&scene, x, y);
                for c in 0..3 {
                    error += (light[at(x, y)][c] - expected[c]).abs();
                    total += expected[c];
                }
            }
        }
        println!("mean error {:.2}%", 100.0 * error / total);
        assert!(error < 0.05 * total, "mean error {:.1}%", 100.0 * error / total);
    }

    #[test]
    #[ignore = "requires a wgpu adapter"]
    fn a_lamp_on_one_bus_is_shaded_by_a_body_on_another() {
        let rs = crate::gpu_view::tests::headless_render_state();
        let (width, height) = (320, 180);
        let mut gpu = GpuPingPong::new(&rs, width, height);
        // A white lamp left of the middle, and a bar on its right, on the Scene shader.
        let scene = r#"
struct V { a: vec4f, b: vec4f, c: vec4f, d: vec4f }
@group(0) @binding(0) var<uniform> u: V;
@vertex fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    return vec4f(vec2f(f32((i << 1u) & 2u), f32(i & 2u)) * 2.0 - 1.0, 0.0, 1.0);
}
@fragment fn fs_main(@builtin(position) p: vec4f) -> @location(0) vec4f {
    let lamp = f32(distance(p.xy, vec2f(100.0, 90.0)) < 10.0);
    let bar = f32(abs(p.x - 160.0) < 6.0 && abs(p.y - 90.0) < 30.0);
    return vec4f(lamp, bar, 0.0, 1.0);
}"#;
        for detail in [Detail::Low, Detail::Medium, Detail::High] {
            let mut cfg = Settings { width, height, output: 3, ..Default::default() };
            cfg.passes = vec![
                Pass { effect: Effect::Scene, source: 0, delay: 1 },
                Pass { effect: Effect::Process, source: 0, delay: 0 },
                Pass { effect: Effect::Process, source: 0, delay: 0 },
                Pass { effect: Effect::Light, source: 0, delay: 0 },
            ];
            // The lamp alone is red here, and the bar green, so read them as they are:
            // red light cannot pass a green bar.
            cfg.lights[3] = Params { detail, bodies: 0, bodies_delay: 0, haze_pct: 0, bounces: 1, density: 300, power_pct: 400, exposure_pct: 200, view: View::Light, ..Default::default() };
            gpu.graph = Some(Graph::new(&gpu, cfg, scene).unwrap());
            gpu.step(
                &VisualUniforms { width: width as f32, height: height as f32, ..Default::default() },
                &Default::default(), &Default::default(), None, Some(Default::default()),
            );
            let _ = rs.device.poll(wgpu::Maintain::Wait);
            let read = gpu.optical_readback.as_mut().unwrap();
            read.pending.take().unwrap().1.recv().unwrap().unwrap();
            let pixels = read.buffer.slice(..).get_mapped_range().to_vec();
            read.buffer.unmap();
            let red = |x: u32, y: u32| i32::from(pixels[((y * width + x) * 4) as usize]);
            let (open, shade) = (red(40, 90), red(190, 90));
            assert!(open > 20 && shade * 5 < open, "{detail:?}: open {open}, shade {shade}");
            // The lamp lights both sides of itself alike, and up as well as across.
            assert!((red(100, 40) - red(100, 140)).abs() <= 2 && (red(50, 90) - red(100, 40)).abs() <= open / 6);
        }
    }
}
