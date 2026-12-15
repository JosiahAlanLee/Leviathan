//! Rest-pose preview with private textures, clock and buffers. No optical
//! scan, shader return, audio input or references to the performance graph.
use super::*;

const WIDTH: u32 = 480;
const HEIGHT: u32 = 320;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Camera {
    yaw: f32,
    tilt: f32,
    zoom: f32,
}
impl Default for Camera {
    fn default() -> Self {
        Self {
            yaw: -24.,
            tilt: 12.,
            zoom: 1.,
        }
    }
}
impl Camera {
    fn orbit(&mut self, d: egui::Vec2) {
        self.yaw = (self.yaw + d.x * 0.6 + 180.).rem_euclid(360.) - 180.;
        self.tilt = (self.tilt - d.y * 0.6).clamp(-90., 90.);
    }
    fn uniforms(self) -> VisualUniforms {
        VisualUniforms {
            width: WIDTH as f32,
            height: HEIGHT as f32,
            z_norm: 0.08 / 0.38,
            pitch_norm: [self.yaw / 36., self.tilt / 18., 0., 0.],
            gate_energy: [(self.zoom - 1.) / 0.75, 0., 0., 0.],
            ..Default::default()
        }
    }
}

pub(super) struct Preview {
    gpu: Box<GpuPingPong>,
    camera: Option<Camera>,
    revision: u64,
    scope: Box<AudioScopeSnapshot>,
}
impl Preview {
    pub(super) fn new(
        rs: &egui_wgpu::RenderState,
        asset: &Recipe,
        revision: u64,
    ) -> Result<Self, String> {
        let device = &rs.device;
        device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let result = Self::build(rs, asset, revision);
        let validation = block_on_wgpu_error(device, device.pop_error_scope());
        let allocation = block_on_wgpu_error(device, device.pop_error_scope());
        if let Some(e) = allocation.or(validation) {
            return Err(e.to_string());
        }
        result
    }

    fn build(rs: &egui_wgpu::RenderState, asset: &Recipe, revision: u64) -> Result<Self, String> {
        let mut gpu = Box::new(GpuPingPong::new(rs, WIDTH, HEIGHT));
        let mut cfg = Settings {
            width: WIDTH,
            height: HEIGHT,
            half_float: false,
            output: 0,
            ..Default::default()
        };
        cfg.passes[0].effect = Effect::Mesh;
        for pass in &mut cfg.passes[1..] {
            *pass = Pass {
                effect: Effect::Copy,
                source: 0,
                delay: 0,
            };
        }
        cfg.meshes[0] = Params {
            model: Model::Recipe,
            recipe: Some(asset.clone()),
            yaw: 0,
            tilt: 0,
            orbit: 0,
            intensity: 145,
            light: -26,
            routes: modulation::preview_routes(),
            ..Default::default()
        };
        let mut graph = Graph::new(&gpu, cfg, FEEDBACK_SHADER_WGSL)?;
        graph.clear(rs);
        gpu.graph = Some(graph);
        Ok(Self {
            gpu,
            camera: None,
            revision,
            scope: Default::default(),
        })
    }

    // Grow on topology changes. Moving points usually needs no new buffers.
    fn upload(
        rs: &egui_wgpu::RenderState,
        buf: &mut wgpu::Buffer,
        bytes: &[u8],
        usage: wgpu::BufferUsages,
    ) {
        if buf.size() < bytes.len() as u64 || !buf.usage().contains(wgpu::BufferUsages::COPY_DST) {
            *buf = rs.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Model studio draft"),
                size: bytes.len().next_power_of_two() as u64,
                usage: usage | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        rs.queue.write_buffer(buf, 0, bytes);
    }

    pub(super) fn update(
        &mut self,
        asset: &Recipe,
        revision: u64,
        camera: Camera,
    ) -> egui::TextureId {
        if revision != self.revision {
            let stage = self.gpu.graph.as_mut().unwrap().meshes[0].as_mut().unwrap();
            let (v, i) = asset.buffers();
            Self::upload(
                &self.gpu.render_state,
                &mut stage.vertices,
                v,
                wgpu::BufferUsages::VERTEX,
            );
            Self::upload(
                &self.gpu.render_state,
                &mut stage.indices,
                i,
                wgpu::BufferUsages::INDEX,
            );
            stage.count = (i.len() / 4) as u32;
            self.revision = revision;
            self.camera = None;
        }
        if self.camera != Some(camera) {
            self.gpu.step(
                &camera.uniforms(),
                &Default::default(),
                &self.scope,
                None,
                None,
            );
            self.camera = Some(camera);
        }
        self.gpu.texture_ids[self.gpu.front_idx]
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui, doc: &Document, camera: &mut Camera) {
        let w = ui.available_width().min(560.);
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(w, w * 2. / 3.), egui::Sense::click_and_drag());
        if response.dragged() {
            camera.orbit(response.drag_delta());
        }
        if response.double_clicked() {
            *camera = Camera::default();
        }
        let id = self.update(&doc.asset, doc.revision, *camera);
        ui.painter().image(
            id,
            rect,
            egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
            egui::Color32::WHITE,
        );
        ui.painter().text(
            rect.left_top() + egui::vec2(10., 10.),
            egui::Align2::LEFT_TOP,
            "REST POSE",
            egui::FontId::monospace(11.),
            egui::Color32::from_rgb(126, 212, 205),
        );
        response.on_hover_cursor(egui::CursorIcon::Grab);
        ui.horizontal_wrapped(|ui| {
            if ui.button("Reset view").clicked() {
                *camera = Camera::default();
            }
            if ui.button("Front").clicked() {
                camera.yaw = 0.;
                camera.tilt = 0.;
            }
            if ui.button("Side").clicked() {
                camera.yaw = 90.;
                camera.tilt = 0.;
            }
            if ui.button("Top").clicked() {
                camera.yaw = 0.;
                camera.tilt = 90.;
            }
            ui.add(egui::Slider::new(&mut camera.zoom, 0.3..=1.75).text("Zoom"));
        });
        if self.camera != Some(*camera) {
            ui.ctx().request_repaint();
        }
        ui.small("Drag to orbit. This view leaves the performance camera alone.");
    }
}

#[test]
#[ignore = "requires a wgpu adapter"]
fn preview_edits_and_camera_leave_live_state_untouched() {
    let rs = crate::gpu_view::tests::headless_render_state();
    let mut viewport = FeedbackViewport::from_backend(
        Backend::Hardware(Box::new(GpuPingPong::new(&rs, 320, 180))),
        String::new(),
    );
    let draft = viewport.graph_draft.clone();
    viewport.modeler.launch(0);
    let ctx = egui::Context::default();
    let frame = |v: &mut FeedbackViewport| {
        let _ = ctx.run(Default::default(), |ctx| v.model_window(ctx));
    };
    frame(&mut viewport);
    let modeler = &mut viewport.modeler;
    let view = modeler.preview.as_mut().unwrap();
    let doc = modeler.document.as_mut().unwrap();
    let id = view.update(&doc.asset, doc.revision, modeler.camera);
    assert_eq!(id, view.update(&doc.asset, doc.revision, modeler.camera));
    modeler.camera.orbit(egui::vec2(16., 32.));
    assert_ne!(id, view.update(&doc.asset, doc.revision, modeler.camera));
    for source in [recipe::FAN, recipe::SWITCH] {
        doc.load(Ok(source.into()));
        view.update(&doc.asset, doc.revision, modeler.camera);
        assert_eq!(
            view.gpu.graph.as_ref().unwrap().meshes[0]
                .as_ref()
                .unwrap()
                .count as usize,
            doc.asset.buffers().1.len() / 4
        );
    }
    viewport.modeler.open = false;
    frame(&mut viewport);
    assert!(viewport.modeler.preview.is_none());
    assert_eq!(viewport.graph_draft, draft);
    assert!(!viewport.graph_dirty);
    assert_eq!(viewport.frame_index, 0);
    viewport.restore_graph(None);
    assert!(viewport.modeler.document.is_none());
}
