use super::*;
use leviathan_gpu::fields as wgsl;
use process::Control;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Kind {
    Physarum,
    Marble,
    Quasicrystal,
    Hyperbolic,
    Newton,
    Interference,
    Links,
    Gyroid,
    Sponge,
    Blobs,
}
use Kind::*;

pub(super) const ALL: [Kind; 10] = [
    Physarum,
    Marble,
    Quasicrystal,
    Hyperbolic,
    Newton,
    Interference,
    Links,
    Gyroid,
    Sponge,
    Blobs,
];
impl Kind {
    pub(super) fn label(self) -> &'static str {
        match self {
            Physarum => "Physarum",
            Marble => "Marbling",
            Quasicrystal => "Quasicrystal",
            Hyperbolic => "Hyperbolic disc",
            Newton => "Newton basins",
            Interference => "Interference",
            Links => "Linked rings",
            Gyroid => "Gyroid",
            Sponge => "Menger sponge",
            Blobs => "Metaballs 3D",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Params {
    seed: u16,
    speed: u16,
    order: u8,
    interval: u8,
    guidance: u8,
    control: Control,
    population: u8,
    sensor: u8,
    angle: u8,
    turn: u8,
    decay: u8,
}
impl Default for Params {
    fn default() -> Self {
        Self {
            seed: 57,
            speed: 100,
            order: 7,
            interval: 12,
            guidance: 0,
            control: Control::Constant,
            population: 16,
            sensor: 9,
            angle: 33,
            turn: 28,
            decay: 8,
        }
    }
}
impl Params {
    pub(super) fn validate(self) -> Result<(), String> {
        if self.speed > 400
            || !(7..=16).contains(&self.order)
            || !(1..=120).contains(&self.interval)
            || self.guidance > 100
            || !(1..=128).contains(&self.population)
            || !(1..=48).contains(&self.sensor)
            || !(1..=90).contains(&self.angle)
            || !(1..=90).contains(&self.turn)
            || !(1..=60).contains(&self.decay)
        {
            return Err("Field settings outside supported range".into());
        }
        Ok(())
    }

    pub(super) fn uses_input(self, kind: Kind) -> bool {
        matches!(kind, Marble | Physarum) && self.guidance > 0
    }

    pub(super) fn edit(&mut self, ui: &mut egui::Ui, kind: Kind) {
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::DragValue::new(&mut self.speed)
                    .range(0..=400)
                    .prefix("Speed ")
                    .suffix("%"),
            );
            if matches!(kind, Marble | Physarum | Quasicrystal) {
                ui.add(egui::DragValue::new(&mut self.seed).prefix("Seed "));
            }
            if matches!(kind, Quasicrystal | Hyperbolic | Interference | Marble) {
                ui.add(
                    egui::DragValue::new(&mut self.order)
                        .range(7..=16)
                        .prefix("Order "),
                );
            }
            if kind == Marble {
                ui.add(
                    egui::DragValue::new(&mut self.interval)
                        .range(1..=120)
                        .prefix("Drop every ")
                        .suffix(" ticks"),
                );
            }
            if kind == Physarum {
                ui.add(
                    egui::DragValue::new(&mut self.population)
                        .range(1..=128)
                        .prefix("Agents ×1024 "),
                );
                ui.add(
                    egui::DragValue::new(&mut self.sensor)
                        .range(1..=48)
                        .prefix("Sensor ")
                        .suffix(" px"),
                );
                ui.add(
                    egui::DragValue::new(&mut self.angle)
                        .range(1..=90)
                        .prefix("Spread ")
                        .suffix("°"),
                );
                ui.add(
                    egui::DragValue::new(&mut self.turn)
                        .range(1..=90)
                        .prefix("Turn ")
                        .suffix("°"),
                );
                ui.add(
                    egui::DragValue::new(&mut self.decay)
                        .range(1..=60)
                        .prefix("Decay ")
                        .suffix("%"),
                );
            }
            if matches!(kind, Marble | Physarum) {
                let label = if kind == Marble {
                    "Pigment "
                } else {
                    "Attraction "
                };
                ui.add(
                    egui::DragValue::new(&mut self.guidance)
                        .range(0..=100)
                        .prefix(label)
                        .suffix("%"),
                );
                if self.guidance > 0 {
                    self.control.edit(ui, "Input lane");
                }
            }
        });
    }

    fn header(self) -> String {
        format!(
            r#"{header}
const seed = {seed}u;
const speed = {speed}.0/100.0;
const order = {order}i;
const interval = {interval}u;
const guidance = {guidance}.0/100.0;
fn drive()->f32 {{return clamp({lane},0.0,1.0);}}
"#,
            header = wgsl::HEADER,
            seed = self.seed,
            speed = self.speed,
            order = self.order,
            interval = self.interval,
            guidance = self.guidance,
            lane = self.control.expr()
        )
    }

    pub(super) fn shader(self, kind: Kind) -> String {
        let mut s = self.header();
        match kind {
            Physarum => {
                s.push_str(&format!(
                    "const decay = {}.0/100.0;\n{}",
                    self.decay,
                    wgsl::TRAILS
                ));
                return s;
            }
            Marble => {
                s.push_str(wgsl::MARBLE);
                return s;
            }
            _ => {}
        }
        let func = match kind {
            Hyperbolic => "hyperbolic",
            Newton => "newton",
            Quasicrystal => "wave_field",
            Interference => "interference",
            _ => "solid",
        };
        if func == "solid" {
            let model = match kind {
                Links => "links",
                Gyroid => "gyroid",
                Sponge => "sponge",
                Blobs => "blobs",
                _ => unreachable!(),
            };
            s.push_str(&wgsl::SOLIDS.replace("MODEL", model));
        } else {
            s.push_str(wgsl::MATH);
        }
        s.push_str(&format!(
            r#"
@fragment fn fs_main(@builtin(position) pos:vec4f)->@location(0) vec4f {{
    let dims=max(vec2f(u.width,u.height),vec2f(1.0));
    let p=rot((2.0*pos.xy-dims)/dims.y,-u.roll)*exp2(-u.zoom);
    let t=f32(u.frame)*speed/60.0+0.3*clamp(u.pitch.x,-5.0,5.0);
    return vec4f({func}(p,t)*(1.0+0.45*u.gates.xyw),1.0);
}}
"#
        ));
        s
    }

    pub(super) fn storage(self, w: u32, h: u32) -> u64 {
        u64::from(self.population) * 1024 * 16 + u64::from(w) * u64::from(h) * 4
    }
}

// Per-bus agent state stays on the GPU. History rotates independently of the
// agent buffer. Each tick reads old trails, moves, then diffuses and deposits.
pub(super) struct Colony {
    agents: wgpu::Buffer,
    deposits: wgpu::Buffer,
    groups: u32,
    compute: wgpu::ComputePipeline,
    render: wgpu::RenderPipeline,
    inputs: Vec<(wgpu::BindGroup, wgpu::BindGroup)>,
    reset: bool,
}
impl Colony {
    pub(super) fn new(
        gpu: &GpuPingPong,
        format: wgpu::TextureFormat,
        plan: &Plan,
        views: &[Vec<wgpu::TextureView>],
        bus: usize,
        params: Params,
    ) -> Result<Self, String> {
        let rs = &gpu.render_state;
        let device = &rs.device;
        let limits = device.limits();
        let flags = rs.adapter.get_downlevel_capabilities().flags;
        if limits.max_storage_buffers_per_shader_stage < 2
            || limits.max_compute_invocations_per_workgroup < 64
            || !flags.contains(
                wgpu::DownlevelFlags::COMPUTE_SHADERS | wgpu::DownlevelFlags::FRAGMENT_STORAGE,
            )
        {
            return Err(
                "Physarum needs compute shaders and fragment storage buffers on this adapter"
                    .into(),
            );
        }
        let count = u32::from(params.population) * 1024;
        let buffer = |label, size| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let agents = buffer("Physarum agents", u64::from(count) * 16);
        let deposits = buffer(
            "Physarum deposit counts",
            u64::from(gpu.width) * u64::from(gpu.height) * 4,
        );
        let storage = |binding, visibility, read_only| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let [uniform, input, _] = feedback_entries();
        let history = wgpu::BindGroupLayoutEntry {
            binding: 3,
            ..input
        };
        let compute = wgpu::ShaderStages::COMPUTE;
        let update = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("agent update"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    visibility: compute,
                    ..uniform
                },
                wgpu::BindGroupLayoutEntry {
                    visibility: compute,
                    ..input
                },
                wgpu::BindGroupLayoutEntry {
                    visibility: compute,
                    ..history
                },
                storage(5, compute, false),
                storage(6, compute, false),
            ],
        });
        let resolve = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("trail diffusion"),
            entries: &[
                uniform,
                history,
                storage(6, wgpu::ShaderStages::FRAGMENT, true),
            ],
        });
        let render_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("trail diffusion"),
            bind_group_layouts: &[&resolve, &gpu.pipeline.get_bind_group_layout(1)],
            push_constant_ranges: &[],
        });
        let render =
            GpuPingPong::compile_pipeline(rs, &render_layout, format, &params.shader(Physarum))?;
        let compute_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("agent update"),
            bind_group_layouts: &[&update],
            push_constant_ranges: &[],
        });
        let code = format!(
            r#"{header}
const sensor = {sensor}.0;
const angle = PI*{angle}.0/180.0;
const turn = PI*{turn}.0/180.0;
{agents}"#,
            header = params.header(),
            sensor = params.sensor,
            angle = params.angle,
            turn = params.turn,
            agents = wgsl::AGENTS
        );
        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("agent steering"),
            source: wgpu::ShaderSource::Wgsl(code.into()),
        });
        let compute = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("agent steering"),
            layout: Some(&compute_layout),
            module: &module,
            entry_point: Some("move_agents"),
            compilation_options: Default::default(),
            cache: None,
        });
        if let Some(err) = block_on_wgpu_error(device, device.pop_error_scope()) {
            return Err(format!("Physarum: {err}"));
        }
        let inputs = (0..plan.period())
            .map(|w| {
                let (source, slot, previous) = plan.reads(bus, w);
                let config = wgpu::BindGroupEntry {
                    binding: 0,
                    resource: gpu.uniform_buf.as_entire_binding(),
                };
                let trail = wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&views[bus][previous]),
                };
                let hits = wgpu::BindGroupEntry {
                    binding: 6,
                    resource: deposits.as_entire_binding(),
                };
                let step = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("agent steering"),
                    layout: &update,
                    entries: &[
                        config.clone(),
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(&views[source][slot]),
                        },
                        trail.clone(),
                        wgpu::BindGroupEntry {
                            binding: 5,
                            resource: agents.as_entire_binding(),
                        },
                        hits.clone(),
                    ],
                });
                let display = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("trail diffusion"),
                    layout: &resolve,
                    entries: &[config, trail, hits],
                });
                (step, display)
            })
            .collect();
        Ok(Self {
            agents,
            deposits,
            groups: count / 64,
            compute,
            render,
            inputs,
            reset: true,
        })
    }
    pub(super) fn clear(&mut self) {
        self.reset = true;
    }
    pub(super) fn encode(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        slot: usize,
        view: &wgpu::TextureView,
        audio: &wgpu::BindGroup,
    ) {
        if std::mem::take(&mut self.reset) {
            encoder.clear_buffer(&self.agents, 0, None);
        }
        encoder.clear_buffer(&self.deposits, 0, None);
        let (update, resolve) = &self.inputs[slot];
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("Physarum"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.compute);
            pass.set_bind_group(0, update, &[]);
            pass.dispatch_workgroups(self.groups, 1, 1);
        }
        draw(encoder, view, &self.render, resolve, audio, 3);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn field_settings_budget_and_round_trip() {
        let mut cfg = Settings::default();
        let legacy = serde_json::to_string(&cfg).unwrap();
        assert!(!legacy.contains("fields"));
        assert_eq!(serde_json::from_str::<Settings>(&legacy).unwrap(), cfg);
        cfg.fields[1].seed = 92;
        for kind in ALL {
            cfg.passes[1].effect = Effect::Field(kind);
            cfg.plan().unwrap();
            assert_eq!(
                serde_json::from_slice::<Settings>(&serde_json::to_vec(&cfg).unwrap()).unwrap(),
                cfg
            );
        }
        let without = cfg.plan().unwrap().target_bytes;
        cfg.passes[1].effect = Effect::Field(Physarum);
        assert_eq!(
            cfg.plan().unwrap().target_bytes - without,
            640 * 360 * 4 + 16384 * 16
        );
        cfg.fields[1].population = 0;
        assert!(cfg.plan().is_err());
        cfg.fields[1].population = 128;
        cfg.width = u32::MAX;
        cfg.height = u32::MAX;
        assert!(cfg.plan().is_err());
        cfg.width = 1850;
        cfg.height = 1000;
        for p in &mut cfg.passes[..3] {
            p.effect = Effect::Field(Physarum);
        }
        cfg.fields.fill(Params {
            population: 128,
            ..Default::default()
        });
        // Room for 15 history textures. Only C, which D taps, keeps the deeper ring:
        // 6 + delay + 1 textures, where four shared rings needed 4 × (delay + 1).
        cfg.passes[3].delay = 8;
        assert!(cfg.plan().is_ok());
        cfg.passes[3].delay = 9;
        assert!(cfg.plan().is_err());
        // The same history fits after removing two colonies.
        cfg.passes[0].effect = Effect::Scene;
        cfg.passes[2].effect = Effect::Copy;
        assert!(cfg.plan().is_ok());
    }

    fn configure(gpu: &mut GpuPingPong, cfg: Settings) {
        let mut graph = Graph::new(gpu, cfg.clone(), FEEDBACK_SHADER_WGSL)
            .unwrap_or_else(|err| panic!("{:?} {err}", cfg.passes[1]));
        graph.clear(&gpu.render_state);
        gpu.graph = Some(graph);
    }
    fn frame(gpu: &mut GpuPingPong, tick: u32) -> Vec<u8> {
        driven_frame(gpu, tick, 0.0)
    }
    fn driven_frame(gpu: &mut GpuPingPong, tick: u32, feedback: f32) -> Vec<u8> {
        gpu.step(
            &VisualUniforms {
                width: gpu.width as f32,
                height: gpu.height as f32,
                frame_index: tick,
                feedback_norm: feedback,
                ..Default::default()
            },
            &Default::default(),
            &Default::default(),
            None,
            Some(Default::default()),
        );
        let _ = gpu.render_state.device.poll(wgpu::Maintain::Wait);
        let read = gpu.optical_readback.as_mut().unwrap();
        let (_, rx) = read.pending.take().unwrap();
        rx.recv().unwrap().unwrap();
        let image = read.buffer.slice(..).get_mapped_range().to_vec();
        read.buffer.unmap();
        image
    }
    #[test]
    #[ignore = "requires a wgpu adapter"]
    fn fields_render_animate_and_replay() {
        let rs = crate::gpu_view::tests::headless_render_state();
        let mut gpu = GpuPingPong::new(&rs, 320, 180);
        let mut cfg = Settings {
            width: 320,
            height: 180,
            output: 1,
            ..Default::default()
        };
        cfg.passes[0].effect = Effect::Source(source::Kind::Rings);
        cfg.passes[2] = Pass {
            effect: Effect::Copy,
            source: 1,
            delay: 0,
        };
        cfg.passes[3] = cfg.passes[2];
        cfg.fields[1].population = 4;
        for fp in [false, true] {
            cfg.half_float = fp;
            for kind in ALL {
                cfg.passes[1].effect = Effect::Field(kind);
                configure(&mut gpu, cfg.clone());
                let first = frame(&mut gpu, 0);
                let next = frame(&mut gpu, 1);
                let later = frame(&mut gpu, 37);
                assert!(
                    first.chunks_exact(4).any(|v| v != &first[..4]),
                    "{kind:?} flat"
                );
                assert!(first != later, "{kind:?} static");
                gpu.graph.as_mut().unwrap().clear(&rs);
                assert!(first == frame(&mut gpu, 0), "{kind:?} reset");
                assert!(next == frame(&mut gpu, 1), "{kind:?} replay");
            }
        }
    }

    #[test]
    #[ignore = "requires a wgpu adapter"]
    fn routed_attraction_and_pigment_respond_to_lane_and_replay() {
        let rs = crate::gpu_view::tests::headless_render_state();
        let mut gpu = GpuPingPong::new(&rs, 128, 72);
        let mut cfg = Settings {
            width: 128,
            height: 72,
            output: 1,
            ..Default::default()
        };
        cfg.passes[0].effect = Effect::Source(source::Kind::Rings);
        cfg.fields[1] = Params {
            population: 1,
            guidance: 100,
            control: Control::Feedback,
            ..Default::default()
        };
        // A second colony sees a delayed image from bus B and owns its own state.
        cfg.passes[2] = Pass {
            effect: Effect::Field(Physarum),
            source: 1,
            delay: 2,
        };
        cfg.fields[2] = Params {
            population: 2,
            guidance: 75,
            seed: 23,
            ..Default::default()
        };
        for kind in [Physarum, Marble] {
            cfg.passes[1].effect = Effect::Field(kind);
            configure(&mut gpu, cfg.clone());
            let run = |gpu: &mut GpuPingPong, amount: f32| {
                gpu.graph.as_mut().unwrap().clear(&rs);
                let mut last = Vec::new();
                for tick in 0..=15 {
                    last = driven_frame(gpu, tick, amount);
                }
                last
            };
            let passive = run(&mut gpu, 0.0);
            let guided = run(&mut gpu, 0.95);
            assert!(passive != guided, "{kind:?} ignores the control lane");
            assert!(
                run(&mut gpu, 0.95) == guided,
                "{kind:?} history leaked after reset"
            );
        }
    }
}
