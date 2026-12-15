//! Geometry comes from baked buffers or a validated recipe. Only graph
//! installation uploads geometry. Live and movie frames share this pass.
mod modulation;
mod recipe;
mod rig;
use super::*;
use wgpu::util::DeviceExt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Model {
    Wing,
    Rose,
    Lamp,
    Recipe,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Finish {
    Original,
    Bronze,
    Porcelain,
    Normals,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Params {
    model: Model,
    #[serde(skip_serializing_if = "Option::is_none")]
    recipe: Option<recipe::Recipe>,
    #[serde(skip_serializing_if = "Option::is_none")]
    playback: Option<Box<rig::Playback>>,
    finish: Finish,
    yaw: i16,
    tilt: i16,
    orbit: i16,
    scale: u16,
    light: i16,
    intensity: u16,
    #[serde(skip_serializing_if = "modulation::defaults")]
    routes: modulation::Routes,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            model: Model::Wing,
            recipe: None,
            playback: None,
            finish: Finish::Original,
            yaw: -18,
            tilt: 8,
            orbit: 12,
            scale: 100,
            light: -40,
            intensity: 110,
            routes: Default::default(),
        }
    }
}

pub(super) fn defaults(v: &[Params; BUSES]) -> bool {
    v.iter().all(|p| p == &Params::default())
}

impl Params {
    fn buffers(&self) -> (&[u8], &[u8]) {
        if self.model == Model::Recipe {
            return self.recipe.as_ref().expect("validated recipe").buffers();
        }
        match self.model {
            Model::Lamp => (
                include_bytes!("mesh/lamp.vertices"),
                include_bytes!("mesh/lamp.indices"),
            ),
            _ => (
                include_bytes!("mesh/wing.vertices"),
                include_bytes!("mesh/wing.indices"),
            ),
        }
    }
    fn active_clip(&self) -> Option<(&rig::Rig, &rig::Playback)> {
        if self.model != Model::Recipe {
            return None;
        }
        Some((
            self.recipe.as_ref()?.rig().ok()??,
            self.playback.as_deref()?,
        ))
    }
    pub(super) fn storage(&self, w: u32, h: u32) -> u64 {
        let (v, i) = self.buffers();
        (v.len() + i.len()) as u64
            + u64::from(w) * u64::from(h) * 4
            + self.active_clip().map_or(0, |(r, _)| r.bytes())
    }
    pub(super) fn validate(&self) -> Result<(), String> {
        modulation::validate(&self.routes)?;
        rig::validate(self.recipe.as_ref(), self.playback.as_deref())?;
        if self.model == Model::Recipe && self.recipe.is_none() {
            return Err("Load a recipe first".into());
        }
        if !(-180..=180).contains(&self.yaw)
            || !(-90..=90).contains(&self.tilt)
            || !(-180..=180).contains(&self.orbit)
            || !(10..=250).contains(&self.scale)
            || !(-180..=180).contains(&self.light)
            || self.intensity > 300
        {
            return Err("Mesh camera or lighting out of range".into());
        }
        Ok(())
    }
    pub(super) fn edit(&mut self, ui: &mut egui::Ui, mut lock: Option<&mut u16>) {
        ui.horizontal_wrapped(|ui| {
            ui.label("Model");
            ui.selectable_value(&mut self.model, Model::Wing, "Leaded wing");
            ui.selectable_value(&mut self.model, Model::Rose, "Rose window");
            ui.selectable_value(&mut self.model, Model::Lamp, "Cage lamp");
            ui.selectable_value(&mut self.model, Model::Recipe, "Recipe");
        });
        if self.model == Model::Recipe {
            recipe::edit(ui, &mut self.recipe, &mut self.playback);
            if let Some(recipe) = &self.recipe {
                ui.push_id("rig", |ui| {
                    rig::edit(ui, recipe, &mut self.playback, lock.as_deref_mut())
                });
            }
        }
        ui.horizontal_wrapped(|ui| {
            ui.label("Surface");
            for finish in [
                Finish::Original,
                Finish::Bronze,
                Finish::Porcelain,
                Finish::Normals,
            ] {
                ui.selectable_value(&mut self.finish, finish, format!("{finish:?}"));
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::DragValue::new(&mut self.yaw)
                    .range(-180..=180)
                    .prefix("Yaw ")
                    .suffix("°"),
            );
            ui.add(
                egui::DragValue::new(&mut self.tilt)
                    .range(-90..=90)
                    .prefix("Tilt ")
                    .suffix("°"),
            );
            ui.add(
                egui::DragValue::new(&mut self.orbit)
                    .range(-180..=180)
                    .prefix("Orbit ")
                    .suffix("°/s"),
            );
            ui.add(
                egui::DragValue::new(&mut self.scale)
                    .range(10..=250)
                    .prefix("Size ")
                    .suffix("%"),
            );
        });
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::DragValue::new(&mut self.light)
                    .range(-180..=180)
                    .prefix("Light ")
                    .suffix("°"),
            );
            ui.add(
                egui::DragValue::new(&mut self.intensity)
                    .range(0..=300)
                    .prefix("Power ")
                    .suffix("%"),
            );
        });
        ui.small("Orbit 0 stops automatic rotation. Zoom and Roll still follow their lanes.");
        modulation::edit(ui, &mut self.routes, lock);
    }
    fn shader(&self) -> String {
        let finish = match self.finish {
            Finish::Original => 0,
            Finish::Bronze => 1,
            Finish::Porcelain => 2,
            Finish::Normals => 3,
        };
        format!(
            "const rose = {}; const finish = {}u;
            const yaw = {}.0; const tilt = {}.0; const orbit = {}.0;
            const size_pct = {}.0; const light = {}.0; const power = {}.0;\n{}\n{}",
            self.model == Model::Rose,
            finish,
            self.yaw,
            self.tilt,
            self.orbit,
            self.scale,
            self.light,
            self.intensity,
            modulation::shader(&self.routes),
            include_str!("mesh/scene.wgsl")
        )
    }
}

pub(super) struct Stage {
    pipeline: wgpu::RenderPipeline,
    depth: wgpu::TextureView,
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    count: u32,
    instances: u32,
    player: Option<rig::Player>,
}

impl Stage {
    pub(super) fn new(
        rs: &egui_wgpu::RenderState,
        layout: &wgpu::PipelineLayout,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
        params: &Params,
    ) -> Result<Self, String> {
        let device = &rs.device;
        let (v, i) = params.buffers();
        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Mesh source"),
            source: wgpu::ShaderSource::Wgsl(params.shader().into()),
        });
        let depth_format = wgpu::TextureFormat::Depth32Float;
        let player = rig::Player::new(device, params);
        let layouts = [
            wgpu::VertexBufferLayout {
                array_stride: 32,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0=>Float32x3,1=>Float32x3,2=>Float32x2],
            },
            wgpu::VertexBufferLayout {
                array_stride: 48,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &wgpu::vertex_attr_array![3=>Float32x4,4=>Float32x4,5=>Float32x4],
            },
        ];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Mesh source"),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some(if player.is_some() {
                    "vs_rig"
                } else {
                    "vs_main"
                }),
                compilation_options: Default::default(),
                buffers: &layouts[..if player.is_some() { 2 } else { 1 }],
            },
            primitive: Default::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: depth_format,
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::Less,
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(format.into())],
            }),
            multiview: None,
            cache: None,
        });
        let depth = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("Mesh depth"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: depth_format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            })
            .create_view(&Default::default());
        let upload = |contents, usage| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("Mesh geometry"),
                contents,
                usage,
            })
        };
        let vertices = upload(v, wgpu::BufferUsages::VERTEX);
        let indices = upload(i, wgpu::BufferUsages::INDEX);
        if let Some(e) = block_on_wgpu_error(device, device.pop_error_scope()) {
            return Err(format!("Mesh pipeline: {e}"));
        }
        Ok(Self {
            pipeline,
            depth,
            vertices,
            indices,
            count: i.len() as u32 / 4,
            player,
            instances: if params.model == Model::Rose { 8 } else { 1 },
        })
    }
    pub(super) fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        input: &wgpu::BindGroup,
        audio: &wgpu::BindGroup,
        queue: &wgpu::Queue,
        uniforms: &VisualUniforms,
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Mesh source"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, input, &[]);
        pass.set_bind_group(1, audio, &[]);
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
        if let Some(player) = &self.player {
            player.draw(&mut pass, queue, uniforms);
        } else {
            pass.draw_indexed(0..self.count, 0, 0..self.instances);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mesh_settings_and_budget() {
        let mut cfg = Settings::default();
        let legacy = serde_json::to_string(&cfg).unwrap();
        assert!(!legacy.contains("meshes"));
        assert_eq!(serde_json::from_str::<Settings>(&legacy).unwrap(), cfg);
        let before = cfg.plan().unwrap().target_bytes;
        cfg.passes[0].effect = Effect::Mesh;
        cfg.meshes[0].model = Model::Rose;
        assert_eq!(
            cfg.plan().unwrap().target_bytes,
            before + cfg.meshes[0].storage(cfg.width, cfg.height)
        );
        assert_eq!(
            serde_json::from_str::<Settings>(&serde_json::to_string(&cfg).unwrap()).unwrap(),
            cfg
        );
        cfg.meshes[0].orbit = 181;
        assert!(cfg.plan().is_err());
    }

    #[test]
    fn baked_triangles_are_complete_and_in_bounds() {
        for model in [Model::Wing, Model::Lamp] {
            let params = Params {
                model,
                ..Default::default()
            };
            let (v, i) = params.buffers();
            assert!(!v.is_empty() && v.len() % 32 == 0);
            assert!(!i.is_empty() && i.len() % 12 == 0);
            assert!(v
                .chunks_exact(4)
                .all(|b| f32::from_le_bytes(b.try_into().unwrap()).is_finite()));
            assert!(i
                .chunks_exact(4)
                .all(|b| (u32::from_le_bytes(b.try_into().unwrap()) as usize) < v.len() / 32));
        }
    }
    fn configure(gpu: &mut GpuPingPong, cfg: Settings) {
        let mut graph = Graph::new(gpu, cfg.clone(), FEEDBACK_SHADER_WGSL)
            .unwrap_or_else(|err| panic!("{:?} {err}", cfg.passes[1]));
        graph.clear(&gpu.render_state);
        gpu.graph = Some(graph);
    }
    fn frame(gpu: &mut GpuPingPong, tick: u32) -> Vec<u8> {
        let u = VisualUniforms {
            width: gpu.width as f32,
            height: gpu.height as f32,
            frame_index: tick,
            ..Default::default()
        };
        render(gpu, &u, &AudioUniforms::default())
    }
    fn render(gpu: &mut GpuPingPong, u: &VisualUniforms, audio: &AudioUniforms) -> Vec<u8> {
        gpu.step(
            u,
            audio,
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
    fn indexed_mesh_renders_through_bus_and_replays() {
        let rs = crate::gpu_view::tests::headless_render_state();
        let mut gpu = GpuPingPong::new(&rs, 320, 180);
        let mut cfg = Settings {
            width: 320,
            height: 180,
            output: 1,
            ..Default::default()
        };
        cfg.passes[0].effect = Effect::Mesh;
        cfg.passes[1] = Pass {
            effect: Effect::Copy,
            source: 0,
            delay: 0,
        };
        for fp in [false, true] {
            cfg.half_float = fp;
            for (model, finish) in [
                (Model::Wing, Finish::Original),
                (Model::Recipe, Finish::Original),
                (Model::Rose, Finish::Bronze),
                (Model::Lamp, Finish::Porcelain),
                (Model::Lamp, Finish::Normals),
            ] {
                cfg.meshes[0] = Params {
                    model,
                    finish,
                    recipe: (model == Model::Recipe).then(|| {
                        recipe::Recipe::parse(include_str!("mesh/recipe/lever_switch.json").into())
                            .unwrap()
                    }),
                    ..Default::default()
                };
                configure(&mut gpu, cfg.clone());
                let first = frame(&mut gpu, 0);
                assert!(first.chunks_exact(4).any(|p| p != &first[..4]));
                assert!(first != frame(&mut gpu, 60));
                gpu.graph.as_mut().unwrap().clear(&rs);
                assert!(first == frame(&mut gpu, 0));
            }
        }
        cfg.meshes[0].orbit = 0;
        configure(&mut gpu, cfg.clone());
        assert!(frame(&mut gpu, 0) == frame(&mut gpu, 60));
    }

    fn routed() -> Settings {
        let mut cfg = Settings {
            width: 320,
            height: 180,
            output: 0,
            ..Default::default()
        };
        cfg.passes[0].effect = Effect::Mesh;
        cfg.meshes[0] = serde_json::from_value(serde_json::json!({
            "model":"Rose","orbit":0,"routes":[
                {"target":"Twist","source":{"Lane":6},"depth":85},
                {"target":"Bend","source":{"Lane":10},"depth":-85},
                {"target":"Stretch","source":"Low","depth":-50},
                {"target":"Light","source":{"Lane":8},"depth":100}
            ]
        }))
        .unwrap();
        cfg
    }

    #[test]
    fn routes_validate_round_trip_and_leave_buffer_budget_unchanged() {
        let cfg = routed();
        let encoded = serde_json::to_value(&cfg).unwrap();
        assert_eq!(
            serde_json::from_value::<Settings>(encoded.clone()).unwrap(),
            cfg
        );
        let mut plain = cfg.clone();
        plain.meshes[0].routes = Default::default();
        assert!(!serde_json::to_string(&plain).unwrap().contains("routes"));
        assert_eq!(
            cfg.plan().unwrap().target_bytes,
            plain.plan().unwrap().target_bytes
        );
        for (key, value) in [
            ("depth", serde_json::json!(101)),
            ("depth", serde_json::json!(-101)),
            ("source", serde_json::json!({"Lane":0})),
            ("source", serde_json::json!({"Lane":11})),
        ] {
            let mut bad = encoded.clone();
            bad["meshes"][0]["routes"][0][key] = value;
            assert!(serde_json::from_value::<Settings>(bad)
                .unwrap()
                .plan()
                .is_err());
        }
    }

    #[test]
    #[ignore = "requires a wgpu adapter"]
    fn mesh_responds_to_score_held_byte_morph_and_audio_without_reinstall() {
        use leviathan_core::{
            control::{ControlTarget, ControlValue},
            morph::{MorphBank, MorphEntry},
            CvFrame,
        };
        use leviathan_gpu::visual_control::VisualMorphState;
        let rs = crate::gpu_view::tests::headless_render_state();
        let mut gpu = GpuPingPong::new(&rs, 320, 180);
        let mut cfg = routed();
        let target = ControlTarget::Visual { parameter: 6 };
        let mut cv = CvFrame::default();
        cv.controls.values[0] = ControlValue {
            target,
            base_mix: 0.,
            offset: 0.75,
            ..Default::default()
        };
        let mut bank = MorphBank {
            active_a: 0,
            active_b: 1,
            ..Default::default()
        };
        bank.snapshots[1].entries[0] = MorphEntry {
            target,
            value: 0.75,
            depth: 1.,
        };
        let base = CvFrame::default();
        let neutral = VisualMorphState::default();
        let morph = VisualMorphState::capture(&bank, 1.);
        let silence = AudioUniforms::default();
        for fp in [false, true] {
            cfg.half_float = fp;
            configure(&mut gpu, cfg.clone());
            let u = neutral.uniforms_from_cv(&base, 0, 320, 180, None);
            let rest = render(&mut gpu, &u, &silence);
            let lock = render(
                &mut gpu,
                &neutral.uniforms_from_cv(&cv, 0, 320, 180, None),
                &silence,
            );
            assert!(lock != rest);
            assert!(
                lock == render(
                    &mut gpu,
                    &morph.uniforms_from_cv(&base, 0, 320, 180, None),
                    &silence
                )
            );
            assert!(
                rest != render(
                    &mut gpu,
                    &neutral.uniforms_from_cv(&base, 0, 320, 180, Some(255)),
                    &silence
                )
            );
            let low = |enabled| AudioUniforms::from_analysis(0., 1., 0., 0., 0., enabled);
            assert!(rest == render(&mut gpu, &u, &low(false)));
            assert!(rest != render(&mut gpu, &u, &low(true)));
            let mut pitch = u;
            pitch.pitch_norm[0] = -4.;
            assert!(rest != render(&mut gpu, &pitch, &silence));
            assert!(rest == render(&mut gpu, &u, &silence));
        }
    }

    #[test]
    #[ignore = "requires a wgpu adapter"]
    fn byte_scrub_moves_the_lever_and_returns_to_rest() {
        let rs = crate::gpu_view::tests::headless_render_state();
        let mut gpu = GpuPingPong::new(&rs, 320, 180);
        let mut cfg = Settings {
            width: 320,
            height: 180,
            output: 0,
            ..Default::default()
        };
        cfg.passes[0].effect = Effect::Mesh;
        cfg.meshes[0] = Params {
            model: Model::Recipe,
            recipe: Some(
                recipe::Recipe::parse(include_str!("mesh/recipe/lever_switch.json").into())
                    .unwrap(),
            ),
            orbit: 0,
            yaw: 48,
            ..Default::default()
        };

        assert!(!serde_json::to_string(&cfg).unwrap().contains("playback"));
        for fp in [false, true] {
            cfg.half_float = fp;
            cfg.meshes[0].playback = None;
            let base = cfg.plan().unwrap().target_bytes;
            configure(&mut gpu, cfg.clone());
            let rest = frame(&mut gpu, 0);
            cfg.meshes[0].playback = Some(
                serde_json::from_value(serde_json::json!({
                    "clip":"THROW_ON","mode":"Lane","lane":10,"speed":100,"position":0
                }))
                .unwrap(),
            );
            assert_eq!(cfg.plan().unwrap().target_bytes, base + 96);
            let saved = serde_json::to_vec(&cfg).unwrap();
            let restored: Settings = serde_json::from_slice(&saved).unwrap();
            assert_eq!(restored, cfg);
            configure(&mut gpu, restored);
            assert!(rest == frame(&mut gpu, 0));
            let u = VisualUniforms {
                width: 320.,
                height: 180.,
                byte_mask: 255,
                ..Default::default()
            };
            let end = render(&mut gpu, &u, &Default::default());
            assert!(rest != end);
            assert!(rest == frame(&mut gpu, 70));
            gpu.graph.as_mut().unwrap().clear(&rs);
            assert!(end == render(&mut gpu, &u, &Default::default()));
        }
    }
}
