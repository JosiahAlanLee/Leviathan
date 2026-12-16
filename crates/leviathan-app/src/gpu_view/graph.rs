use super::*;
mod audio;
mod chladni;
mod field;
mod flow;
mod lookup;
mod matte;
mod mesh;
pub(crate) use mesh::modeler::Modeler;
mod process;
mod source;
pub(crate) mod studio;
mod texture;
use leviathan_gpu::render_graph::{Plan, BUSES, MAX_DELAY};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Effect {
    Scene,
    Mesh,
    Mobius,
    Chladni,
    Aquifer,
    Copy,
    Echo,
    Process,
    Matte,
    Lookup,
    Remap,
    Flow,
    Smear,
    Source(source::Kind),
    Texture(texture::Kind),
    Field(field::Kind),
    Audio(audio::Kind),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Pass {
    effect: Effect,
    source: usize,
    delay: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Settings {
    width: u32,
    height: u32,
    half_float: bool,
    passes: [Pass; BUSES],
    #[serde(default, skip_serializing_if = "source::defaults")]
    generators: [source::Params; BUSES],
    #[serde(default, skip_serializing_if = "process::defaults")]
    processors: [process::Params; BUSES],
    #[serde(default, skip_serializing_if = "texture::defaults")]
    textures: [texture::Params; BUSES],
    #[serde(default, skip_serializing_if = "field::defaults")]
    fields: [field::Params; BUSES],
    #[serde(default, skip_serializing_if = "mesh::defaults")]
    meshes: [mesh::Params; BUSES],
    #[serde(default, skip_serializing_if = "chladni::defaults")]
    chladni: [chladni::Params; BUSES],
    #[serde(default, skip_serializing_if = "matte::defaults")]
    mattes: [matte::Params; BUSES],
    #[serde(default, skip_serializing_if = "audio::defaults")]
    audio: [audio::Params; BUSES],
    #[serde(default, skip_serializing_if = "flow::defaults")]
    flows: [flow::Params; BUSES],
    #[serde(default, skip_serializing_if = "flow::defaults")]
    smears: [flow::Smear; BUSES],
    #[serde(default, skip_serializing_if = "lookup::defaults")]
    lookups: [lookup::Lookup; BUSES],
    #[serde(default, skip_serializing_if = "lookup::defaults")]
    remaps: [lookup::Remap; BUSES],
    #[serde(default, skip_serializing_if = "studio::Transition::is_default")]
    transition: studio::Transition,
    output: usize,
}

impl Default for Settings {
    fn default() -> Self {
        use Effect::*;
        Self {
            width: GPU_WIDTH,
            height: GPU_HEIGHT,
            half_float: true,
            fields: Default::default(),
            meshes: Default::default(),
            chladni: Default::default(),
            mattes: Default::default(),
            audio: Default::default(),
            flows: Default::default(),
            smears: Default::default(),
            lookups: Default::default(),
            remaps: Default::default(),
            textures: Default::default(),
            generators: Default::default(),
            processors: Default::default(),
            passes: [
                Pass {
                    effect: Scene,
                    source: 0,
                    delay: 1,
                },
                Pass {
                    effect: Echo,
                    source: 0,
                    delay: 0,
                },
                Pass {
                    effect: Chladni,
                    source: 1,
                    delay: 0,
                },
                Pass {
                    effect: Echo,
                    source: 2,
                    delay: 2,
                },
            ],
            transition: Default::default(),
            output: 3,
        }
    }
}

fn uses_input(effect: Effect, settings: texture::Params, field: field::Params, mesh: &mesh::Params) -> bool {
    match effect {
        Effect::Source(_) | Effect::Audio(_) => false,
        Effect::Mesh => mesh.uses_input(),
        Effect::Field(k) => field.uses_input(k),
        Effect::Texture(kind) => settings.uses_input(kind),
        _ => true,
    }
}

impl Settings {
    pub(crate) fn plan(&self) -> Result<Plan, String> {
        self.transition.validate()?;
        for params in self.textures {
            params.validate()?;
        }
        for params in self.generators {
            params.validate()?;
        }
        for params in self.audio {
            params.validate()?;
        }
        for (i, p) in self.passes.iter().enumerate() {
            if !uses_input(p.effect, self.textures[i], self.fields[i], &self.meshes[i])
                && (p.source >= BUSES || p.delay > MAX_DELAY || (p.delay == 0 && p.source >= i))
            {
                return Err("Invalid stored route for procedural source".into());
            }
        }
        let mut secondary = [None; BUSES];
        let mut tertiary = [None; BUSES];
        for (i, settings) in self.processors.iter().enumerate() {
            settings.validate(i)?;
            if self.passes[i].effect == Effect::Process {
                secondary[i] = settings.route();
            }
        }
        for (i, settings) in self.mattes.iter().enumerate() {
            settings.validate(i)?;
            if self.passes[i].effect == Effect::Matte {
                (secondary[i], tertiary[i]) = settings.routes();
            }
        }
        for (i, (flow, smear)) in self.flows.iter().zip(&self.smears).enumerate() {
            flow.validate()?;
            smear.validate(i)?;
            match self.passes[i].effect {
                // Flow also reads the frame before its input's.
                Effect::Flow if self.passes[i].delay >= MAX_DELAY => {
                    return Err(format!("Flow on bus {} needs a delay below {MAX_DELAY}", LABELS[i]));
                }
                Effect::Flow => secondary[i] = flow::Params::route(self.passes[i]),
                Effect::Smear => secondary[i] = smear.route(),
                _ => {}
            }
        }
        for (i, (lookup, remap)) in self.lookups.iter().zip(&self.remaps).enumerate() {
            lookup.validate(i)?;
            remap.validate(i)?;
            match self.passes[i].effect {
                Effect::Lookup => secondary[i] = lookup.route(),
                Effect::Remap => secondary[i] = remap.route(),
                _ => {}
            }
        }
        let plan = Plan::with_routes(
            self.width,
            self.height,
            self.half_float,
            std::array::from_fn(|i| {
                let p = self.passes[i];
                if uses_input(p.effect, self.textures[i], self.fields[i], &self.meshes[i]) {
                    (p.source, p.delay)
                } else {
                    (0, 1)
                }
            }),
            secondary,
            tertiary,
            self.output,
        )?;
        let mut storage = 0;
        for (i, params) in self.fields.iter().enumerate() {
            params.validate()?;
            if self.passes[i].effect == Effect::Field(field::Kind::Physarum) {
                storage += params.storage(self.width, self.height);
            }
        }
        for params in self.chladni {
            params.validate()?;
        }
        for (i, params) in self.meshes.iter().enumerate() {
            params.validate()?;
            if self.passes[i].effect == Effect::Mesh {
                storage += params.storage(self.width, self.height);
            }
        }
        plan.reserve(storage)
    }
}

const LABELS: [&str; 4] = ["A", "B", "C", "D"];

impl FeedbackViewport {
    pub(crate) fn graph_controls(&mut self, ui: &mut egui::Ui, saved: &mut Option<Box<Settings>>) {
        ui.collapsing("Multipass feedback", |ui| self.edit_graph(ui, saved, false));
        if let Some(error) = &self.graph_error {
            ui.colored_label(egui::Color32::LIGHT_RED, error);
        }
    }

    fn edit_graph(&mut self, ui: &mut egui::Ui, saved: &mut Option<Box<Settings>>, studio: bool) {
        if matches!(self.backend, Backend::Software { .. }) {
            ui.label("Multipass requires wgpu. Saved routing is retained.");
            return;
        }
        let draft = &mut self.graph_draft;
        ui.checkbox(&mut draft.0, "Enable four buses");
        let cfg = &mut draft.1;
        if draft.0 {
            ui.horizontal_wrapped(|ui| {
                for (w, h) in [(640, 360), (960, 540), (1280, 720), (1920, 1080)] {
                    if ui
                        .selectable_label((cfg.width, cfg.height) == (w, h), format!("{w}×{h}"))
                        .clicked()
                    {
                        (cfg.width, cfg.height) = (w, h);
                    }
                }
                ui.checkbox(&mut cfg.half_float, "RGBA16F");
                ui.menu_button("Examples", |ui| {
                    if ui
                        .button("Optical-flow smear")
                        .on_hover_text("B measures how A moves; C drags A's past along that motion. Shows C.")
                        .clicked()
                    {
                        flow::smear_example(cfg);
                        ui.close_menu();
                    }
                });
            });
            ui.small(
                "Delay in ticks. Zero reads an earlier bus this tick. Scene uses the active WGSL.",
            );
            if studio {
                self.studio.diagram(ui, cfg);
            }
            for (i, p) in cfg.passes.iter_mut().enumerate() {
                if studio && self.studio.selected != i {
                    continue;
                }
                ui.horizontal_wrapped(|ui| {
                    ui.strong(LABELS[i]);
                    egui::ComboBox::from_id_salt(("effect", i))
                        .width(116.0)
                        .selected_text(p.effect.label())
                        .show_ui(ui, |ui| {
                            use Effect::*;
                            for e in [Scene, Mobius, Chladni, Aquifer, Copy, Echo, Process, Matte, Lookup, Remap] {
                                ui.selectable_value(&mut p.effect, e, e.label());
                            }
                            ui.separator();
                            ui.strong("Motion");
                            for e in [Flow, Smear] {
                                ui.selectable_value(&mut p.effect, e, e.label());
                            }
                            ui.separator();
                            ui.strong("Fields and 3D");
                            ui.selectable_value(&mut p.effect, Mesh, "Mesh");
                            for k in field::ALL {
                                ui.selectable_value(&mut p.effect, Field(k), k.label());
                            }
                            ui.separator();
                            ui.strong("Texture and simulation");
                            for kind in texture::ALL {
                                ui.selectable_value(&mut p.effect, Texture(kind), kind.label());
                            }
                            ui.separator();
                            ui.strong("Audio");
                            for kind in audio::ALL {
                                ui.selectable_value(&mut p.effect, Audio(kind), kind.label());
                            }
                            ui.separator();
                            ui.strong("Sources");
                            for kind in source::ALL {
                                ui.selectable_value(
                                    &mut p.effect,
                                    Source(kind),
                                    Source(kind).label(),
                                );
                            }
                        });
                    if !uses_input(p.effect, cfg.textures[i], cfg.fields[i], &cfg.meshes[i]) {
                        return;
                    }
                    ui.label(if p.effect == Effect::Mesh { "Texture from" } else { "from" });
                    for (j, label) in LABELS.iter().enumerate() {
                        ui.selectable_value(&mut p.source, j, *label);
                    }
                    let min = u8::from(p.source >= i);
                    p.delay = p.delay.max(min);
                    ui.add(
                        egui::DragValue::new(&mut p.delay)
                            .range(min..=MAX_DELAY)
                            .prefix("Delay "),
                    );
                });
                if p.effect == Effect::Mesh {
                    if !studio && ui.button(format!("Model studio · {}", LABELS[i])).clicked() {
                        self.modeler.launch(i);
                    }
                    let lock = studio.then_some(&mut self.studio.parameter);
                    ui.push_id(("mesh", i), |ui| cfg.meshes[i].edit(ui, lock));
                }
                if p.effect == Effect::Chladni {
                    ui.push_id(("chladni", i), |ui| cfg.chladni[i].edit(ui));
                }
                if let Effect::Field(kind) = p.effect {
                    ui.push_id(("field", i), |ui| cfg.fields[i].edit(ui, kind));
                }
                if let Effect::Texture(kind) = p.effect {
                    ui.push_id(("texture", i), |ui| cfg.textures[i].edit(ui, kind));
                }
                if p.effect == Effect::Process {
                    ui.push_id(("process", i), |ui| cfg.processors[i].edit(ui, i));
                }
                if p.effect == Effect::Matte {
                    ui.push_id(("matte", i), |ui| cfg.mattes[i].edit(ui, i));
                }
                if p.effect == Effect::Lookup {
                    ui.push_id(("lookup", i), |ui| cfg.lookups[i].edit(ui, i));
                }
                if p.effect == Effect::Remap {
                    ui.push_id(("remap", i), |ui| cfg.remaps[i].edit(ui, i));
                }
                if p.effect == Effect::Flow {
                    ui.push_id(("flow", i), |ui| cfg.flows[i].edit(ui));
                }
                if p.effect == Effect::Smear {
                    ui.push_id(("smear", i), |ui| cfg.smears[i].edit(ui, i));
                }
                if let Effect::Source(kind) = p.effect {
                    ui.push_id(("generator", i), |ui| cfg.generators[i].edit(ui, kind));
                }
                if let Effect::Audio(kind) = p.effect {
                    ui.push_id(("audio", i), |ui| cfg.audio[i].edit(ui, kind));
                }
            }
            ui.horizontal(|ui| {
                ui.label("Display and scan");
                for (i, label) in LABELS.iter().enumerate() {
                    ui.selectable_value(&mut cfg.output, i, *label);
                }
            });
            cfg.transition.edit(ui, cfg.output);
            match cfg.plan() {
                Ok(p) => {
                    ui.small(format!(
                        "Targets and state {:.1} MiB",
                        p.target_bytes as f64 / 1048576.0
                    ));
                }
                Err(e) => {
                    ui.colored_label(egui::Color32::LIGHT_RED, e);
                    return;
                }
            }
        }
        if ui.button("Apply and clear history").clicked() {
            *saved = draft.0.then(|| Box::new(cfg.clone()));
            self.graph_dirty = true;
        }
    }

    pub(crate) fn restore_graph(&mut self, settings: Option<Settings>) {
        self.modeler = Default::default();
        self.graph_draft = (settings.is_some(), settings.unwrap_or_default());
        self.graph_dirty = true;
    }

    // Swap before preparing the preview so egui never draws a retired texture ID.
    pub(crate) fn sync_graph(&mut self, saved: &mut Option<Box<Settings>>) {
        if !std::mem::take(&mut self.graph_dirty) {
            return;
        }
        self.graph_error = None;
        let Backend::Hardware(gpu) = &mut self.backend else {
            return;
        };
        let (w, h) = saved.as_deref().map_or((GPU_WIDTH, GPU_HEIGHT), |cfg| (cfg.width, cfg.height));
        if saved.is_none() && gpu.graph.is_none() {
            self.clear_feedback();
            return;
        }
        let device = &gpu.render_state.device;
        device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mut next = GpuPingPong::new(&gpu.render_state, w, h);
        let shader = self
            .active_shader
            .as_ref()
            .map_or(FEEDBACK_SHADER_WGSL, |s| s.wgsl.as_str());
        let result = if let Some(cfg) = saved.as_deref().cloned() {
            Graph::new(&next, cfg, shader).map(|graph| next.graph = Some(graph))
        } else {
            next.replace_shader(shader)
        };
        let validation = block_on_wgpu_error(device, device.pop_error_scope());
        let allocation = block_on_wgpu_error(device, device.pop_error_scope());
        if let Some(error) = result
            .err()
            .or_else(|| allocation.or(validation).map(|e| e.to_string()))
        {
            self.graph_error = Some(error);
            *saved = gpu.graph.as_ref().map(|g| Box::new(g.cfg.clone()));
            return;
        }
        self.status_label = format!(
            "wgpu {} {w}×{h}",
            if saved.is_some() {
                "multipass"
            } else {
                "ping-pong"
            }
        );
        **gpu = next;
        self.clear_feedback();
    }
}

// Exact texel copies keep the presentation conversion independent of UV conventions.
const TRANSFER: &str = r#"
@group(0) @binding(0) var<uniform> controls: vec4<f32>;
@group(0) @binding(1) var routed: texture_2d<f32>;
@group(0) @binding(3) var history: texture_2d<f32>;
@vertex fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((i<<1u)&2u), f32(i&2u));
    return vec4<f32>(p*2.0-1.0,0.0,1.0);
}
@fragment fn fs_main(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(p.xy);
    let value = textureLoad(routed,pixel,0);
    return value;
}
"#;

pub(super) struct Graph {
    pub(super) kinetic: wgpu::Buffer,
    pub(super) helix: wgpu::Buffer,
    cfg: Settings,
    layout: wgpu::PipelineLayout,
    format: wgpu::TextureFormat,
    scene: wgpu::RenderPipeline,
    stages: [Option<wgpu::RenderPipeline>; BUSES],
    colonies: [Option<Box<field::Colony>>; BUSES],
    meshes: [Option<Box<mesh::Stage>>; BUSES],
    present: wgpu::RenderPipeline,
    views: [Vec<wgpu::TextureView>; BUSES],
    inputs: [Vec<wgpu::BindGroup>; BUSES],
    outputs: Vec<wgpu::BindGroup>,
    write: usize,
}

impl Graph {
    pub(super) fn new(gpu: &GpuPingPong, cfg: Settings, shader: &str) -> Result<Self, String> {
        let plan = cfg.plan()?;
        if (gpu.width, gpu.height) != (cfg.width, cfg.height) {
            return Err("Graph and presentation dimensions differ".into());
        }
        let rs = &gpu.render_state;
        let device = &rs.device;
        let format = if cfg.half_float {
            wgpu::TextureFormat::Rgba16Float
        } else {
            gpu.tex_format
        };
        let [uniform, input, sampling] = feedback_entries();
        let history = wgpu::BindGroupLayoutEntry {
            binding: 3,
            ..input
        };
        let secondary = wgpu::BindGroupLayoutEntry {
            binding: 4,
            ..input
        };
        let third = wgpu::BindGroupLayoutEntry {
            binding: 7,
            ..input
        };
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("feedback bus layout"),
            entries: &[uniform, input, sampling, history, secondary,
                wgpu::BindGroupLayoutEntry { binding: 5, ..uniform },
                wgpu::BindGroupLayoutEntry { binding: 6, ..uniform }, third],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("feedback graph"),
            bind_group_layouts: &[&bgl, &gpu.pipeline.get_bind_group_layout(1)],
            push_constant_ranges: &[],
        });
        let compile = |src: &str| GpuPingPong::compile_pipeline(rs, &layout, format, src);
        let scene = compile(shader)?;
        let present =
            GpuPingPong::compile_pipeline(rs, &layout, gpu.tex_format, &cfg.transition.shader())?;
        let mut meshes = std::array::from_fn(|_| None);
        let mut stages = std::array::from_fn(|_| None);
        for (i, p) in cfg.passes.iter().enumerate() {
            stages[i] = Some(match p.effect {
                Effect::Mesh => {
                    meshes[i] = Some(Box::new(mesh::Stage::new(rs, &layout, format, cfg.width, cfg.height, &cfg.meshes[i])?));
                    continue;
                }
                Effect::Scene | Effect::Field(field::Kind::Physarum) => continue,
                Effect::Field(kind) => compile(&cfg.fields[i].shader(kind))?,
                Effect::Texture(kind) => compile(&cfg.textures[i].shader(kind))?,
                Effect::Source(kind) => compile(&cfg.generators[i].shader(kind))?,
                Effect::Audio(kind) => compile(&cfg.audio[i].shader(kind))?,
                Effect::Mobius => compile(FEEDBACK_SHADER_WGSL)?,
                Effect::Chladni => compile(&cfg.chladni[i].shader())?,
                Effect::Aquifer => compile(AQUIFER_SWARM_SHADER_WGSL)?,
                Effect::Copy => compile(TRANSFER)?,
                Effect::Process => compile(&cfg.processors[i].shader())?,
                Effect::Matte => compile(&cfg.mattes[i].shader())?,
                Effect::Lookup => compile(&cfg.lookups[i].shader())?,
                Effect::Remap => compile(&cfg.remaps[i].shader())?,
                Effect::Flow => compile(&cfg.flows[i].shader())?,
                Effect::Smear => compile(&cfg.smears[i].shader())?,
                Effect::Echo => compile(&TRANSFER.replace(
                    "return value;",
                    "return mix(value,textureLoad(history,pixel,0),clamp(controls.w,0.0,1.0));",
                ))?,
            });
        }
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::MirrorRepeat,
            address_mode_v: wgpu::AddressMode::MirrorRepeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let views: [Vec<_>; BUSES] = std::array::from_fn(|_| {
            (0..plan.slots())
                .map(|_| {
                    device
                        .create_texture(&wgpu::TextureDescriptor {
                            label: Some("visual bus history"),
                            size: wgpu::Extent3d {
                                width: cfg.width,
                                height: cfg.height,
                                depth_or_array_layers: 1,
                            },
                            mip_level_count: 1,
                            sample_count: 1,
                            dimension: wgpu::TextureDimension::D2,
                            format,
                            usage: wgpu::TextureUsages::TEXTURE_BINDING
                                | wgpu::TextureUsages::RENDER_ATTACHMENT,
                            view_formats: &[],
                        })
                        .create_view(&Default::default())
                })
                .collect()
        });
        let mut colonies = std::array::from_fn(|_| None);
        for (i, pass) in cfg.passes.iter().enumerate() {
            if pass.effect == Effect::Field(field::Kind::Physarum) {
                colonies[i] = Some(Box::new(field::Colony::new(
                    gpu,
                    format,
                    &plan,
                    &views,
                    i,
                    cfg.fields[i],
                )?));
            }
        }
        let kinetic = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Kinetic Sculpture"),
            size: 17 * 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let helix = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Double Helix pickup"),
            size: 64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind = |source: &wgpu::TextureView,
                    previous: &wgpu::TextureView,
                    auxiliary: &wgpu::TextureView,
                    third: &wgpu::TextureView| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("visual bus inputs"),
                layout: &bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: gpu.uniform_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(source),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(&sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(previous),
                    },
                    wgpu::BindGroupEntry {
                        binding: 6,
                        resource: kinetic.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: helix.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::TextureView(auxiliary),
                    },
                    wgpu::BindGroupEntry {
                        binding: 7,
                        resource: wgpu::BindingResource::TextureView(third),
                    },
                ],
            })
        };
        let inputs = std::array::from_fn(|bus| {
            (0..plan.slots())
                .map(|w| {
                    let (source, slot, previous) = plan.reads(bus, w);
                    let (aux, tap) = plan.second_read(bus, w);
                    let (matte, matte_tap) = plan.third_read(bus, w);
                    bind(
                        &views[source][slot],
                        &views[bus][previous],
                        &views[aux][tap],
                        &views[matte][matte_tap],
                    )
                })
                .collect()
        });
        let outputs = views[cfg.output]
            .iter()
            .enumerate()
            .map(|(w, v)| bind(v, v, &views[cfg.transition.target(cfg.output)][w], v))
            .collect();
        Ok(Self {
            kinetic,
            helix,
            cfg,
            layout,
            format,
            scene,
            stages,
            colonies,
            meshes,
            present,
            views,
            inputs,
            outputs,
            write: 0,
        })
    }

    pub(super) fn replace(&mut self, rs: &egui_wgpu::RenderState, src: &str) -> Result<(), String> {
        self.scene = GpuPingPong::compile_pipeline(rs, &self.layout, self.format, src)?;
        Ok(())
    }

    pub(super) fn clear(&mut self, rs: &egui_wgpu::RenderState) {
        for colony in self.colonies.iter_mut().flatten() {
            colony.clear();
        }
        // A cleared simulation has alpha zero. Its first step seeds even
        // when a score reset occurs at a nonzero transport tick.
        clear_targets(
            rs,
            self.views.iter().enumerate().flat_map(|(i, ring)| {
                let seed =
                    matches!(self.cfg.passes[i].effect,Effect::Texture(kind) if kind.simulation()) || self.cfg.passes[i].effect==Effect::Field(field::Kind::Marble);
                let colour = if seed {
                    wgpu::Color::TRANSPARENT
                } else {
                    wgpu::Color::BLACK
                };
                ring.iter().map(move |view| (view, colour))
            }),
        );
        self.write = 0;
    }

    pub(super) fn encode(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        audio: &wgpu::BindGroup,
        dst: &wgpu::TextureView,
        queue: &wgpu::Queue,
        uniforms: &VisualUniforms,
    ) {
        let w = self.write;
        for i in 0..BUSES {
            if let Some(mesh) = &self.meshes[i] {
                mesh.encode(encoder, &self.views[i][w], &self.inputs[i][w], audio, queue, uniforms);
                continue;
            }
            if let Some(colony) = &mut self.colonies[i] {
                colony.encode(encoder, w, &self.views[i][w], audio);
                continue;
            }
            draw(
                encoder,
                &self.views[i][w],
                self.stages[i].as_ref().unwrap_or(&self.scene),
                &self.inputs[i][w],
                audio,
                self.cfg.passes[i].effect.vertices(),
            );
        }
        draw(encoder, dst, &self.present, &self.outputs[w], audio, 3);
        self.write = (w + 1) % self.outputs.len();
    }
}

#[test]
#[ignore = "requires a wgpu adapter"]
fn graph_reads_current_then_delayed_frames_and_resets() {
    let rs = super::tests::headless_render_state();
    let mut gpu = GpuPingPong::new(&rs, 64, 36);
    let mut cfg = Settings {
        width: 64,
        height: 36,
        ..Default::default()
    };
    gpu.graph = Some(Graph::new(&gpu, cfg.clone(), FEEDBACK_SHADER_WGSL).unwrap());
    gpu.replace_shader(AQUIFER_SWARM_SHADER_WGSL).unwrap();
    gpu.step_composition(
        &Default::default(),
        &Default::default(),
        &Default::default(),
        None,
        None,
    );
    // A writes white, B reads A immediately, C taps B two ticks back,
    // D mixes C with its own previous output.
    cfg.passes[1].effect = Effect::Copy;
    cfg.passes[2] = Pass {
        effect: Effect::Copy,
        source: 1,
        delay: 2,
    };
    cfg.passes[3].delay = 0;
    let white = TRANSFER.replace("return value;", "return vec4<f32>(1.0);");
    for fp in [false, true] {
        cfg.half_float = fp;
        gpu.graph = Some(Graph::new(&gpu, cfg.clone(), &white).unwrap());
        for _ in 0..2 {
            gpu.graph.as_mut().unwrap().clear(&rs);
            for expected in [0, 0, 128, 191, 223] {
                gpu.step(
                    &VisualUniforms {
                        feedback_norm: 0.5,
                        ..Default::default()
                    },
                    &Default::default(),
                    &Default::default(),
                    None,
                    Some(Default::default()),
                );
                let _ = rs.device.poll(wgpu::Maintain::Wait);
                let read = gpu.optical_readback.as_mut().unwrap();
                let (_, rx) = read.pending.take().unwrap();
                rx.recv().unwrap().unwrap();
                let pixel = read.buffer.slice(..).get_mapped_range()[0];
                read.buffer.unmap();
                assert!(
                    (i32::from(pixel) - expected).abs() <= 1,
                    "got {pixel}, expected {expected}"
                );
            }
        }
    }
}
