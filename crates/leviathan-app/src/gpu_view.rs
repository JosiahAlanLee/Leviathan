use std::fs;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};
use std::task::{Context, Poll, Wake, Waker};
use std::time::{Duration, SystemTime};

use eframe::{egui, egui_wgpu, wgpu};
use leviathan_core::{CvFrame, NUM_LANES};
use leviathan_gpu::{
    is_wgsl_filename,
    optical::{extract_optical_scan, OpticalScanConfig, OpticalScanResult},
    validate_wgsl_contract, AudioScopeSnapshot, AudioUniforms, FeedbackSurface, VisualUniforms,
    AQUIFER_SWARM_SHADER_WGSL, AUDIO_TEX_BYTES, AUDIO_TEX_HEIGHT, AUDIO_TEX_WIDTH,
    CHLADNI_FEEDBACK_SHADER_WGSL, FEEDBACK_SHADER_WGSL, MAX_CUSTOM_WGSL_BYTES,
    STARTER_SHADER_TEMPLATE_WGSL,
};

use crate::project::CustomShader;

const GPU_WIDTH: u32 = 640;
const GPU_HEIGHT: u32 = 360;
const CPU_FALLBACK_WIDTH: usize = 160;
const CPU_FALLBACK_HEIGHT: usize = 90;
const HOT_RELOAD_POLL_SECS: f64 = 0.5;
const FRAME_PERIOD: f64 = 1.0 / 60.0;
const DEFAULT_STARTER_PATH: &str = "custom_feedback.wgsl";

fn is_wgsl_drop(name: &str, path: Option<&Path>) -> bool {
    is_wgsl_filename(name)
        || path
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .is_some_and(is_wgsl_filename)
}

struct NoopWake;

impl Wake for NoopWake {
    fn wake(self: Arc<Self>) {}
    fn wake_by_ref(self: &Arc<Self>) {}
}

fn block_on_wgpu_error(
    device: &wgpu::Device,
    fut: impl Future<Output = Option<wgpu::Error>>,
) -> Option<wgpu::Error> {
    let waker = Waker::from(Arc::new(NoopWake));
    let mut cx = Context::from_waker(&waker);
    let mut fut = std::pin::pin!(fut);
    loop {
        if let Poll::Ready(err) = fut.as_mut().poll(&mut cx) {
            return err;
        }
        let _ = device.poll(wgpu::Maintain::Wait);
    }
}

/// Each probe texel gets its own row at the copy row alignment. Packing eight
/// 1x1 copies at 4-byte offsets into one buffer read back wrong on Metal
/// (Apple M4 Max: one copy landed on another's slot, one slot stayed unwritten).
const PROBE_STRIDE: u32 = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
const PROBE_COUNT: usize = 8;

struct ProbeReadback {
    buffer: wgpu::Buffer,
    pending: Option<(
        crate::shader_bus::Probe,
        mpsc::Receiver<Result<(), wgpu::BufferAsyncError>>,
    )>,
}

impl ProbeReadback {
    fn new(device: &wgpu::Device) -> Self {
        Self {
            buffer: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("shader bus probes"),
                size: u64::from(PROBE_STRIDE) * PROBE_COUNT as u64,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            }),
            pending: None,
        }
    }

    fn copy(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        texture: &wgpu::Texture,
        probe: crate::shader_bus::Probe,
    ) {
        for (bit, (x, y)) in probe
            .positions(texture.width(), texture.height())
            .into_iter()
            .enumerate()
        {
            encoder.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    origin: wgpu::Origin3d { x, y, z: 0 },
                    ..texture.as_image_copy()
                },
                wgpu::TexelCopyBufferInfo {
                    buffer: &self.buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: u64::from(PROBE_STRIDE) * bit as u64,
                        bytes_per_row: Some(PROBE_STRIDE),
                        rows_per_image: None,
                    },
                },
                wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
            );
        }
    }

    fn map(&mut self, probe: crate::shader_bus::Probe) {
        let (send, receive) = mpsc::channel();
        self.buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = send.send(result);
            });
        self.pending = Some((probe, receive));
    }

    fn poll(&mut self, device: &wgpu::Device) -> Option<crate::shader_bus::Reply> {
        let (probe, receive) = self.pending.as_ref()?;
        let _ = device.poll(wgpu::Maintain::Poll);
        let result = receive.try_recv();
        if matches!(result, Err(mpsc::TryRecvError::Empty)) {
            return None;
        }
        let probe = *probe;
        self.pending = None;
        result.ok()?.ok()?;
        let mapped = self.buffer.slice(..).get_mapped_range();
        let texels: [[u8; 4]; PROBE_COUNT] = core::array::from_fn(|bit| {
            let start = PROBE_STRIDE as usize * bit;
            mapped[start..start + 4].try_into().unwrap()
        });
        let reply = probe.reply(&texels);
        drop(mapped);
        self.buffer.unmap();
        Some(reply)
    }
}

/// Non-blocking staging buffer for async full-frame RGBA8 optical slit / contour X/Y readback.
struct OpticalReadback {
    buffer: wgpu::Buffer,
    width: u32,
    height: u32,
    bytes_per_row: u32,
    pending: Option<(
        OpticalScanConfig,
        mpsc::Receiver<Result<(), wgpu::BufferAsyncError>>,
    )>,
}

impl OpticalReadback {
    fn new(device: &wgpu::Device, width: u32, height: u32) -> Self {
        let unaligned = width * 4;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let bytes_per_row = unaligned.div_ceil(align) * align;
        Self {
            buffer: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("optical visual-to-audio readback"),
                size: u64::from(bytes_per_row) * u64::from(height),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            }),
            width,
            height,
            bytes_per_row,
            pending: None,
        }
    }

    fn copy(&self, encoder: &mut wgpu::CommandEncoder, texture: &wgpu::Texture) {
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &self.buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.bytes_per_row),
                    rows_per_image: Some(self.height),
                },
            },
            wgpu::Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
        );
    }

    fn map(&mut self, config: OpticalScanConfig) {
        let (send, receive) = mpsc::channel();
        self.buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = send.send(result);
            });
        self.pending = Some((config, receive));
    }

    fn poll(&mut self, device: &wgpu::Device) -> Option<OpticalScanResult> {
        let (config, receive) = self.pending.as_ref()?;
        let _ = device.poll(wgpu::Maintain::Poll);
        let result = receive.try_recv();
        if matches!(result, Err(mpsc::TryRecvError::Empty)) {
            return None;
        }
        let config = *config;
        self.pending = None;
        result.ok()?.ok()?;
        let mapped = self.buffer.slice(..).get_mapped_range();
        let w = self.width as usize;
        let h = self.height as usize;
        let row_bytes = w * 4;
        let stride = self.bytes_per_row as usize;
        let scan = if stride == row_bytes {
            extract_optical_scan(&mapped[..row_bytes * h], w, h, config)
        } else {
            let mut packed = Vec::with_capacity(row_bytes * h);
            for y in 0..h {
                let start = y * stride;
                packed.extend_from_slice(&mapped[start..start + row_bytes]);
            }
            extract_optical_scan(&packed, w, h, config)
        };
        drop(mapped);
        self.buffer.unmap();
        Some(scan)
    }
}

struct GpuPingPong {
    render_state: egui_wgpu::RenderState,
    pipeline_layout: wgpu::PipelineLayout,
    tex_format: wgpu::TextureFormat,
    pipeline: wgpu::RenderPipeline,
    uniform_buf: wgpu::Buffer,
    textures: [wgpu::Texture; 2],
    views: [wgpu::TextureView; 2],
    bind_groups: [wgpu::BindGroup; 2],
    audio_tex: wgpu::Texture,
    audio_uniform_buf: wgpu::Buffer,
    audio_bind_group: wgpu::BindGroup,
    audio_rgba: Box<[u8; AUDIO_TEX_BYTES]>,
    texture_ids: [egui::TextureId; 2],
    front_idx: usize,
    width: u32,
    height: u32,
    readback: Option<ProbeReadback>,
    optical_readback: Option<OpticalReadback>,
}

impl GpuPingPong {
    fn compile_pipeline(
        rs: &egui_wgpu::RenderState,
        pipeline_layout: &wgpu::PipelineLayout,
        tex_format: wgpu::TextureFormat,
        wgsl_source: &str,
    ) -> Result<wgpu::RenderPipeline, String> {
        validate_wgsl_contract(wgsl_source)?;

        rs.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let shader = rs.device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("leviathan_feedback_wgsl"),
            source: wgpu::ShaderSource::Wgsl(wgsl_source.into()),
        });

        let pipeline = rs
            .device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("leviathan_feedback_pipeline"),
                layout: Some(pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &[],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_main"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: tex_format,
                        blend: Some(wgpu::BlendState::REPLACE),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                multiview: None,
                cache: None,
            });

        let err_fut = rs.device.pop_error_scope();
        if let Some(err) = block_on_wgpu_error(&rs.device, err_fut) {
            return Err(format!("WGSL validation error: {err}"));
        }

        Ok(pipeline)
    }

    fn new(rs: &egui_wgpu::RenderState, width: u32, height: u32) -> Self {
        let tex_format = wgpu::TextureFormat::Rgba8Unorm;

        let uniform_buf = rs.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("leviathan_visual_uniforms"),
            size: std::mem::size_of::<VisualUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let make_target = |label: &'static str| -> (wgpu::Texture, wgpu::TextureView) {
            let tex = rs.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: tex_format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
            (tex, view)
        };

        let (tex_a, view_a) = make_target("leviathan_feedback_ping");
        let (tex_b, view_b) = make_target("leviathan_feedback_pong");

        clear_feedback(rs, [&view_a, &view_b]);

        let sampler = rs.device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("leviathan_feedback_sampler"),
            address_mode_u: wgpu::AddressMode::MirrorRepeat,
            address_mode_v: wgpu::AddressMode::MirrorRepeat,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let bind_group_layout =
            rs.device
                .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: Some("leviathan_feedback_bgl"),
                    entries: &[
                        wgpu::BindGroupLayoutEntry {
                            binding: 0,
                            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                            ty: wgpu::BindingType::Buffer {
                                ty: wgpu::BufferBindingType::Uniform,
                                has_dynamic_offset: false,
                                min_binding_size: None,
                            },
                            count: None,
                        },
                        wgpu::BindGroupLayoutEntry {
                            binding: 1,
                            visibility: wgpu::ShaderStages::FRAGMENT,
                            ty: wgpu::BindingType::Texture {
                                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                                view_dimension: wgpu::TextureViewDimension::D2,
                                multisampled: false,
                            },
                            count: None,
                        },
                        wgpu::BindGroupLayoutEntry {
                            binding: 2,
                            visibility: wgpu::ShaderStages::FRAGMENT,
                            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                            count: None,
                        },
                    ],
                });

        let bg_a = rs.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("leviathan_bg_ping"),
            layout: &bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&view_b),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });

        let bg_b = rs.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("leviathan_bg_pong"),
            layout: &bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&view_a),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });

        let audio_tex = rs.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("leviathan_audio_scope_tex"),
            size: wgpu::Extent3d {
                width: AUDIO_TEX_WIDTH,
                height: AUDIO_TEX_HEIGHT,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let audio_tex_view = audio_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let mut audio_rgba = Box::new([0u8; AUDIO_TEX_BYTES]);
        AudioScopeSnapshot::default().pack_rgba8(&mut audio_rgba);
        rs.queue.write_texture(
            audio_tex.as_image_copy(),
            &*audio_rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4 * AUDIO_TEX_WIDTH),
                rows_per_image: Some(AUDIO_TEX_HEIGHT),
            },
            wgpu::Extent3d {
                width: AUDIO_TEX_WIDTH,
                height: AUDIO_TEX_HEIGHT,
                depth_or_array_layers: 1,
            },
        );

        let audio_uniform_buf = rs.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("leviathan_audio_uniforms"),
            size: std::mem::size_of::<AudioUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        rs.queue.write_buffer(
            &audio_uniform_buf,
            0,
            AudioUniforms::default().as_bytes(),
        );

        let audio_bind_group_layout =
            rs.device
                .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: Some("leviathan_audio_tex_bgl"),
                    entries: &[
                        wgpu::BindGroupLayoutEntry {
                            binding: 0,
                            visibility: wgpu::ShaderStages::FRAGMENT,
                            ty: wgpu::BindingType::Texture {
                                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                                view_dimension: wgpu::TextureViewDimension::D2,
                                multisampled: false,
                            },
                            count: None,
                        },
                        wgpu::BindGroupLayoutEntry {
                            binding: 1,
                            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                            ty: wgpu::BindingType::Buffer {
                                ty: wgpu::BufferBindingType::Uniform,
                                has_dynamic_offset: false,
                                min_binding_size: None,
                            },
                            count: None,
                        },
                    ],
                });

        let audio_bind_group = rs.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("leviathan_audio_tex_bg"),
            layout: &audio_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&audio_tex_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: audio_uniform_buf.as_entire_binding(),
                },
            ],
        });

        let pipeline_layout = rs
            .device
            .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("leviathan_feedback_pl"),
                bind_group_layouts: &[&bind_group_layout, &audio_bind_group_layout],
                push_constant_ranges: &[],
            });

        let pipeline =
            Self::compile_pipeline(rs, &pipeline_layout, tex_format, FEEDBACK_SHADER_WGSL)
                .expect("built-in FEEDBACK_SHADER_WGSL must compile cleanly");

        // Each feedback target keeps its own egui binding for the viewport's
        // lifetime. Stepping only selects which completed target to display.
        let texture_ids = {
            let mut renderer = rs.renderer.write();
            [&view_a, &view_b].map(|view| {
                renderer.register_native_texture(&rs.device, view, wgpu::FilterMode::Linear)
            })
        };

        Self {
            render_state: rs.clone(),
            pipeline_layout,
            tex_format,
            pipeline,
            uniform_buf,
            textures: [tex_a, tex_b],
            views: [view_a, view_b],
            bind_groups: [bg_a, bg_b],
            audio_tex,
            audio_uniform_buf,
            audio_bind_group,
            audio_rgba,
            texture_ids,
            front_idx: 0,
            width,
            height,
            readback: None,
            optical_readback: None,
        }
    }

    fn replace_shader(&mut self, wgsl_source: &str) -> Result<(), String> {
        let next = Self::compile_pipeline(
            &self.render_state,
            &self.pipeline_layout,
            self.tex_format,
            wgsl_source,
        )?;
        self.pipeline = next;
        Ok(())
    }

    fn step(
        &mut self,
        uniforms: &VisualUniforms,
        audio_uniforms: &AudioUniforms,
        scope: &AudioScopeSnapshot,
        probe: Option<crate::shader_bus::Probe>,
        optical: Option<OpticalScanConfig>,
    ) -> egui::TextureId {
        self.render_state
            .queue
            .write_buffer(&self.uniform_buf, 0, uniforms.as_bytes());
        self.render_state.queue.write_buffer(
            &self.audio_uniform_buf,
            0,
            audio_uniforms.as_bytes(),
        );

        scope.pack_rgba8(&mut self.audio_rgba);
        self.render_state.queue.write_texture(
            self.audio_tex.as_image_copy(),
            &*self.audio_rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4 * AUDIO_TEX_WIDTH),
                rows_per_image: Some(AUDIO_TEX_HEIGHT),
            },
            wgpu::Extent3d {
                width: AUDIO_TEX_WIDTH,
                height: AUDIO_TEX_HEIGHT,
                depth_or_array_layers: 1,
            },
        );

        let src = self.front_idx;
        let dst = 1 - src;

        let mut encoder =
            self.render_state
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("leviathan_feedback_step"),
                });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("leviathan_feedback_pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.views[dst],
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.pipeline);
            // bind_groups[i] samples views[1 - i], so the group that reads the
        // front texture (views[src]) while we render into views[dst] is [dst].
        pass.set_bind_group(0, &self.bind_groups[dst], &[]);
            pass.set_bind_group(1, &self.audio_bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        if let Some(probe) = probe {
            self.readback
                .get_or_insert_with(|| ProbeReadback::new(&self.render_state.device))
                .copy(&mut encoder, &self.textures[dst], probe);
        }
        let optical_ready = optical.filter(|_| {
            self.optical_readback
                .as_ref()
                .is_none_or(|rb| rb.pending.is_none())
        });
        if optical_ready.is_some() {
            let width = self.width;
            let height = self.height;
            self.optical_readback
                .get_or_insert_with(|| OpticalReadback::new(&self.render_state.device, width, height))
                .copy(&mut encoder, &self.textures[dst]);
        }
        self.render_state
            .queue
            .submit(std::iter::once(encoder.finish()));
        if let Some(probe) = probe {
            self.readback.as_mut().unwrap().map(probe);
        }
        if let Some(config) = optical_ready {
            self.optical_readback.as_mut().unwrap().map(config);
        }

        self.front_idx = dst;
        self.texture_ids[dst]
    }
}

impl Drop for GpuPingPong {
    fn drop(&mut self) {
        // Native registrations own bind groups in the shared egui renderer.
        // Release both before dropping the views and textures they reference.
        let mut renderer = self.render_state.renderer.write();
        for id in &self.texture_ids {
            renderer.free_texture(id);
        }
    }
}

fn clear_feedback(rs: &egui_wgpu::RenderState, views: [&wgpu::TextureView; 2]) {
    let mut encoder = rs
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("leviathan_feedback_clear"),
        });
    for view in views {
        let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
    }
    rs.queue.submit(std::iter::once(encoder.finish()));
}

enum Backend {
    Hardware(Box<GpuPingPong>),
    Software {
        surface: FeedbackSurface,
        preview_tex: Option<egui::TextureHandle>,
    },
}

pub struct FeedbackViewport {
    backend: Backend,
    frame_index: u32,
    preview: Option<(f64, egui::TextureId)>,
    pending_gates: [f32; NUM_LANES],
    status_label: String,
    active_shader: Option<CustomShader>,
    watched_path: Option<PathBuf>,
    watched_mtime: Option<SystemTime>,
    last_watch_poll_secs: f64,
    shader_path_input: String,
    shader_status: String,
    shader_error: Option<String>,
    latest_scope: AudioScopeSnapshot,
    show_audio_scope: bool,
    sampled: Option<crate::shader_bus::Request>,
    probe_epoch: Option<u64>,
    probe_result: Option<crate::shader_bus::Reply>,
    optical_config: Option<OpticalScanConfig>,
    optical_result: Option<OpticalScanResult>,
    latest_optical: Option<OpticalScanResult>,
    morph_bank: Box<leviathan_core::morph::MorphBank>,
    morph_value: f32,
    audio_uniforms: AudioUniforms,
}

impl FeedbackViewport {
    fn from_backend(backend: Backend, status_label: String) -> Self {
        Self {
            backend,
            frame_index: 0,
            preview: None,
            pending_gates: [0.0; NUM_LANES],
            status_label,
            active_shader: None,
            watched_path: None,
            watched_mtime: None,
            last_watch_poll_secs: 0.0,
            shader_path_input: DEFAULT_STARTER_PATH.to_string(),
            shader_status: "Shader: Built-in Möbius/PDE + audio_tex".to_string(),
            shader_error: None,
            latest_scope: AudioScopeSnapshot::default(),
            show_audio_scope: true,
            sampled: None,
            probe_epoch: None,
            probe_result: None,
            optical_config: None,
            optical_result: None,
            latest_optical: None,
            morph_bank: Box::new(leviathan_core::morph::MorphBank {
                active_a: 0,
                active_b: 1,
                ..Default::default()
            }),
            morph_value: 0.0,
            audio_uniforms: AudioUniforms::default(),
        }
    }

    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        if let Some(rs) = cc.wgpu_render_state.as_ref() {
            let gpu = GpuPingPong::new(rs, GPU_WIDTH, GPU_HEIGHT);
            Self::from_backend(
                Backend::Hardware(Box::new(gpu)),
                format!("wgpu ping-pong {GPU_WIDTH}x{GPU_HEIGHT}"),
            )
        } else {
            Self::new_software()
        }
    }

    pub fn new_software() -> Self {
        Self::from_backend(
            Backend::Software {
                surface: FeedbackSurface::new(CPU_FALLBACK_WIDTH, CPU_FALLBACK_HEIGHT),
                preview_tex: None,
            },
            format!("CPU fallback {CPU_FALLBACK_WIDTH}x{CPU_FALLBACK_HEIGHT}"),
        )
    }

    pub fn status_label(&self) -> &str {
        &self.status_label
    }

    pub fn custom_shader(&self) -> Option<&CustomShader> {
        self.active_shader.as_ref()
    }

    pub fn restore_custom_shader(&mut self, shader: Option<CustomShader>) {
        match shader {
            Some(cs) => {
                let _ = self.apply_custom_shader_source(cs.name, cs.wgsl, None);
            }
            None => self.reset_builtin_shader(),
        }
    }

    fn apply_custom_shader_source(
        &mut self,
        name: String,
        wgsl: String,
        watch_path: Option<PathBuf>,
    ) -> Result<(), String> {
        let mtime = watch_path
            .as_deref()
            .and_then(|p| fs::metadata(p).ok()?.modified().ok());

        let compile_res = match &mut self.backend {
            Backend::Hardware(gpu) => gpu.replace_shader(&wgsl),
            Backend::Software { .. } => validate_wgsl_contract(&wgsl),
        };

        match compile_res {
            Ok(()) => {
                self.watched_path = watch_path;
                self.watched_mtime = mtime;
                let hot = if self.watched_path.is_some() {
                    " (live hot-reload)"
                } else {
                    ""
                };
                self.shader_status = format!("Shader: {name}{hot}");
                self.shader_error = None;
                self.active_shader = Some(CustomShader { name, wgsl });
                Ok(())
            }
            Err(err) => {
                if let Some(path) = watch_path {
                    self.watched_path = Some(path);
                    self.watched_mtime = mtime;
                }
                self.shader_error = Some(err.clone());
                Err(err)
            }
        }
    }

    fn load_shader_path(&mut self, path: &Path) -> Result<(), String> {
        let read_res: Result<(String, String), String> = (|| {
            let meta = fs::metadata(path)
                .map_err(|e| format!("Cannot read `{}`: {e}", path.display()))?;
            if meta.len() > MAX_CUSTOM_WGSL_BYTES as u64 {
                return Err(format!(
                    "Shader `{}` exceeds {} bytes",
                    path.display(),
                    MAX_CUSTOM_WGSL_BYTES
                ));
            }
            let bytes = fs::read(path)
                .map_err(|e| format!("Failed reading `{}`: {e}", path.display()))?;
            let wgsl = String::from_utf8(bytes)
                .map_err(|_| format!("Shader `{}` is not valid UTF-8", path.display()))?;
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("custom.wgsl")
                .to_string();
            Ok((name, wgsl))
        })();

        match read_res {
            Ok((name, wgsl)) => {
                self.shader_path_input = path.display().to_string();
                self.apply_custom_shader_source(name, wgsl, Some(path.to_path_buf()))
            }
            Err(err) => {
                self.shader_error = Some(err.clone());
                Err(err)
            }
        }
    }

    fn reset_builtin_shader(&mut self) {
        if let Backend::Hardware(gpu) = &mut self.backend {
            let _ = gpu.replace_shader(FEEDBACK_SHADER_WGSL);
        }
        self.active_shader = None;
        self.watched_path = None;
        self.watched_mtime = None;
        self.shader_error = None;
        self.shader_status = "Shader: Built-in Möbius/PDE + audio_tex".to_string();
    }

    pub fn is_chladni_shader(&self) -> bool {
        self.active_shader
            .as_ref()
            .is_some_and(|s| s.name == "chladni_av_feedback.wgsl")
    }

    pub fn toggle_chladni_shader(&mut self) {
        if self.is_chladni_shader() {
            self.reset_builtin_shader();
        } else {
            let _ = self.apply_custom_shader_source(
                "chladni_av_feedback.wgsl".to_string(),
                CHLADNI_FEEDBACK_SHADER_WGSL.to_string(),
                None,
            );
        }
    }

    pub fn is_aquifer_swarm_shader(&self) -> bool {
        self.active_shader
            .as_ref()
            .is_some_and(|s| s.name == "aquifer_swarm_3d.wgsl")
    }

    pub fn toggle_aquifer_swarm_shader(&mut self) {
        if self.is_aquifer_swarm_shader() {
            self.reset_builtin_shader();
        } else {
            let _ = self.apply_custom_shader_source(
                "aquifer_swarm_3d.wgsl".to_string(),
                AQUIFER_SWARM_SHADER_WGSL.to_string(),
                None,
            );
        }
    }

    fn export_starter_template(path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("Failed creating `{}`: {e}", parent.display()))?;
            }
        }
        fs::write(path, STARTER_SHADER_TEMPLATE_WGSL.as_bytes())
            .map_err(|e| format!("Failed writing `{}`: {e}", path.display()))
    }

    fn resolved_input_path(&mut self) -> PathBuf {
        let trimmed = self.shader_path_input.trim();
        if trimmed.is_empty() {
            self.shader_path_input = DEFAULT_STARTER_PATH.to_string();
            PathBuf::from(DEFAULT_STARTER_PATH)
        } else {
            PathBuf::from(trimmed)
        }
    }

    pub fn poll_shader_drop(&mut self, ctx: &egui::Context) -> bool {
        let hovering_wgsl = ctx.input(|i| {
            i.raw
                .hovered_files
                .iter()
                .any(|f| is_wgsl_drop("", f.path.as_deref()))
        });
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());

        for df in &dropped {
            if !is_wgsl_drop(&df.name, df.path.as_deref()) {
                continue;
            }
            if let Some(path) = df.path.as_deref() {
                let _ = self.load_shader_path(path);
            } else if let Some(bytes) = df.bytes.as_deref() {
                let label = if df.name.trim().is_empty() {
                    "dropped.wgsl".to_string()
                } else {
                    df.name.clone()
                };
                match std::str::from_utf8(bytes) {
                    Ok(src) => {
                        let _ = self.apply_custom_shader_source(label, src.to_string(), None);
                    }
                    Err(_) => {
                        self.shader_error =
                            Some(format!("Dropped shader `{label}` is not valid UTF-8"));
                    }
                }
            } else {
                self.shader_error = Some("Dropped .wgsl file had no path or bytes".to_string());
            }
        }

        hovering_wgsl
    }

    pub fn poll_hot_reload(&mut self, now_secs: f64) {
        let Some(path) = self.watched_path.clone() else {
            return;
        };
        if now_secs - self.last_watch_poll_secs < HOT_RELOAD_POLL_SECS {
            return;
        }
        self.last_watch_poll_secs = now_secs;

        if let Ok(modified) = fs::metadata(&path).and_then(|m| m.modified()) {
            if self.watched_mtime != Some(modified) {
                self.watched_mtime = Some(modified);
                let _ = self.load_shader_path(&path);
            }
        }
    }

    fn draw_audio_scope_canvas(&self, ui: &mut egui::Ui) {
        egui::Frame::canvas(ui.style()).show(ui, |ui| {
            let (resp, painter) =
                ui.allocate_painter(egui::vec2(ui.available_width(), 42.0), egui::Sense::hover());
            let rect = resp.rect;
            let band_w = rect.width() * 0.25;
            for (b_idx, &lvl) in self.latest_scope.bands.iter().enumerate() {
                let clamped = if lvl.is_finite() {
                    lvl.clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let bar_h = clamped * (rect.height() - 4.0);
                if bar_h > 0.5 {
                    let x0 = rect.left() + b_idx as f32 * band_w + 2.0;
                    let x1 = x0 + band_w - 4.0;
                    let bar_rect = egui::Rect::from_min_max(
                        egui::pos2(x0, rect.bottom() - 2.0 - bar_h),
                        egui::pos2(x1, rect.bottom() - 2.0),
                    );
                    painter.rect_filled(
                        bar_rect,
                        2.0,
                        egui::Color32::from_rgba_unmultiplied(45, 115, 135, 90),
                    );
                }
            }

            let mid_y = rect.center().y;
            painter.line_segment(
                [
                    egui::pos2(rect.left(), mid_y),
                    egui::pos2(rect.right(), mid_y),
                ],
                egui::Stroke::new(0.75_f32, egui::Color32::from_gray(55)),
            );

            let half_h = rect.height() * 0.44;
            let stroke_l = egui::Stroke::new(1.25_f32, egui::Color32::from_rgb(95, 225, 250));
            let stroke_r = egui::Stroke::new(1.10_f32, egui::Color32::from_rgb(235, 130, 215));
            let step = 2usize;
            let count = 256 / step;
            for i in 0..(count - 1) {
                let s0 = i * step;
                let s1 = (i + 1) * step;
                let x0 = rect.left() + (s0 as f32 / 255.0) * rect.width();
                let x1 = rect.left() + (s1 as f32 / 255.0) * rect.width();

                let yl0 = mid_y - ((self.latest_scope.wave_l[s0] as f32 / 255.0) * 2.0 - 1.0) * half_h;
                let yl1 = mid_y - ((self.latest_scope.wave_l[s1] as f32 / 255.0) * 2.0 - 1.0) * half_h;
                painter.line_segment([egui::pos2(x0, yl0), egui::pos2(x1, yl1)], stroke_l);

                let yr0 = mid_y - ((self.latest_scope.wave_r[s0] as f32 / 255.0) * 2.0 - 1.0) * half_h;
                let yr1 = mid_y - ((self.latest_scope.wave_r[s1] as f32 / 255.0) * 2.0 - 1.0) * half_h;
                painter.line_segment([egui::pos2(x0, yr0), egui::pos2(x1, yr1)], stroke_r);
            }
        });
    }

    pub fn draw_shader_controls(&mut self, ui: &mut egui::Ui, hovering_wgsl: bool) {
        ui.label(egui::RichText::new("Custom WGSL Shader & Audio Scope").strong());
        if hovering_wgsl {
            ui.colored_label(
                egui::Color32::from_rgb(130, 235, 175),
                ">> Release to load .wgsl into Feedback Pipeline <<",
            );
        }

        ui.horizontal_wrapped(|ui| {
            let path_width = (ui.available_width() - 80.0).max(120.0);
            ui.add(
                egui::TextEdit::singleline(&mut self.shader_path_input)
                    .desired_width(path_width)
                    .hint_text(DEFAULT_STARTER_PATH),
            );
            if ui.button("Load .wgsl").clicked() {
                let target = self.resolved_input_path();
                let _ = self.load_shader_path(&target);
            }
        });

        ui.horizontal_wrapped(|ui| {
            if ui.button("Export Starter .wgsl").clicked() {
                let target = self.resolved_input_path();
                match Self::export_starter_template(&target) {
                    Ok(()) => {
                        self.shader_error = None;
                        self.shader_status =
                            format!("Exported starter WGSL -> {}", target.display());
                    }
                    Err(err) => {
                        self.shader_error = Some(err);
                    }
                }
            }

            let chladni_on = self.is_chladni_shader();
            if ui
                .selectable_label(chladni_on, "Chladni A/V Shader")
                .on_hover_text("Load built-in Chladni standing-wave + Hydra optical feedback WGSL shader")
                .clicked()
            {
                self.toggle_chladni_shader();
            }

            let swarm_on = self.is_aquifer_swarm_shader();
            if ui
                .selectable_label(swarm_on, "Aquifer Swarm 3D")
                .on_hover_text("Load built-in 3D Subterranean Aquifer + Pulsar Bee-Swarm & Binaural Probes WGSL shader")
                .clicked()
            {
                self.toggle_aquifer_swarm_shader();
            }

            let can_reset = self.active_shader.is_some()
                || self.watched_path.is_some()
                || self.shader_error.is_some();
            if ui
                .add_enabled(can_reset, egui::Button::new("Reset Built-In Shader"))
                .clicked()
            {
                self.reset_builtin_shader();
            }

            ui.toggle_value(&mut self.show_audio_scope, "Audio Scope")
                .on_hover_text("Toggle live 256x2 @group(1) audio_tex waveform & 4-band scope");
        });

        ui.small(&self.shader_status);
        if self.show_audio_scope {
            self.draw_audio_scope_canvas(ui);
        }
        if let Some(err) = &self.shader_error {
            ui.colored_label(
                egui::Color32::from_rgb(255, 115, 115),
                format!("WGSL error (keeping last valid shader): {err}"),
            );
        }
    }

    pub fn render_frame(
        &mut self,
        ctx: &egui::Context,
        now: f64,
        cv: &CvFrame,
        scope: &AudioScopeSnapshot,
        probe: Option<crate::shader_bus::Probe>,
    ) -> egui::TextureId {
        if let Some(probe) = probe {
            if self.probe_epoch != Some(probe.request.epoch) {
                self.clear_feedback();
                self.probe_epoch = Some(probe.request.epoch);
            }
        }
        if let Backend::Hardware(gpu) = &mut self.backend {
            self.probe_result = gpu
                .readback
                .as_mut()
                .and_then(|readback| readback.poll(&gpu.render_state.device));
            if let Some(scan) = gpu
                .optical_readback
                .as_mut()
                .and_then(|readback| readback.poll(&gpu.render_state.device))
            {
                if self.optical_config.is_some() {
                    self.latest_optical = Some(scan);
                    self.optical_result = Some(scan);
                }
            }
        }
        self.latest_scope = *scope;
        if self.watched_path.is_some() {
            ctx.request_repaint_after(Duration::from_secs_f64(HOT_RELOAD_POLL_SECS));
        }
        for (pending, gate) in self.pending_gates.iter_mut().zip(cv.gate_v) {
            *pending = pending.max(gate);
        }
        let mut next = now + FRAME_PERIOD;
        if let Some((deadline, id)) = self.preview {
            let elapsed = now - deadline;
            if elapsed < -1e-9 {
                return id;
            }
            // Skip missed slots while retaining phase. A slow repaint gets one feedback pass.
            next = deadline + ((elapsed.max(0.0) / FRAME_PERIOD).floor() + 1.0) * FRAME_PERIOD;
            if next - now < 1e-9 {
                next += FRAME_PERIOD;
            }
        }
        let mut cv = *cv;
        cv.gate_v = std::mem::take(&mut self.pending_gates);
        let frame = self.frame_index;
        self.frame_index = self.frame_index.wrapping_add(1);
        let word = probe.map(|probe| probe.request.word);
        let probe = probe.filter(|probe| self.sampled != Some(probe.request));

        let id = match &mut self.backend {
            Backend::Hardware(gpu) => {
                let mut uniforms = VisualUniforms::from_cv(&cv, frame, gpu.width, gpu.height);
                if self.morph_bank.has_active_targets() {
                    leviathan_gpu::visual_control::apply_morph(
                        &mut uniforms,
                        &self.morph_bank,
                        self.morph_value,
                    );
                }
                if let Some(word) = word {
                    uniforms.byte_mask = leviathan_gpu::visual_control::byte_mask(&cv.controls, u32::from(word));
                }
                let probe = probe.filter(|_| {
                    gpu.readback
                        .as_ref()
                        .is_none_or(|readback| readback.pending.is_none())
                });
                if let Some(probe) = probe {
                    self.sampled = Some(probe.request);
                }
                gpu.step(&uniforms, &self.audio_uniforms, scope, probe, self.optical_config)
            }
            Backend::Software {
                surface,
                preview_tex,
            } => {
                let surf_w = surface.width;
                let surf_h = surface.height;
                let mut uniforms = VisualUniforms::from_cv(&cv, frame, surf_w as u32, surf_h as u32);
                if self.morph_bank.has_active_targets() {
                    leviathan_gpu::visual_control::apply_morph(
                        &mut uniforms,
                        &self.morph_bank,
                        self.morph_value,
                    );
                }
                let word = word.map(|word| leviathan_gpu::visual_control::byte_mask(&cv.controls, u32::from(word)) as u8)
                    .or_else(|| leviathan_gpu::visual_control::has_byte_overlay(&cv.controls).then_some(uniforms.byte_mask as u8));
                let rgba = surface.step_with_bus(&uniforms, word);
                if let Some(probe) = probe {
                    let pixels = probe.positions(surf_w as u32, surf_h as u32).map(|(x, y)| {
                        let offset = (y as usize * surf_w + x as usize) * 4;
                        rgba[offset..offset + 4].try_into().unwrap()
                    });
                    self.sampled = Some(probe.request);
                    self.probe_result = Some(probe.reply(&pixels));
                }
                if let Some(config) = self.optical_config {
                    let scan = extract_optical_scan(rgba, surf_w, surf_h, config);
                    self.latest_optical = Some(scan);
                    self.optical_result = Some(scan);
                }
                let color_img = egui::ColorImage::from_rgba_unmultiplied([surf_w, surf_h], rgba);
                let tex = preview_tex.get_or_insert_with(|| {
                    ctx.load_texture(
                        "feedback_surface_cpu",
                        color_img.clone(),
                        egui::TextureOptions::LINEAR,
                    )
                });
                tex.set(color_img, egui::TextureOptions::LINEAR);
                tex.id()
            }
        };
        self.preview = Some((next, id));
        id
    }

    pub fn take_probe_result(&mut self) -> Option<crate::shader_bus::Reply> {
        self.probe_result.take()
    }

    pub fn set_optical_scan(&mut self, config: Option<OpticalScanConfig>) {
        if config.is_none() {
            self.optical_result = None;
            self.latest_optical = None;
        }
        self.optical_config = config;
    }

    pub fn set_visual_morph(&mut self, bank: &leviathan_core::morph::MorphBank, m: f32) {
        *self.morph_bank = *bank;
        self.morph_value = if m.is_finite() { m.clamp(0.0, 1.0) } else { 0.0 };
    }

    pub fn set_audio_uniforms(&mut self, uniforms: AudioUniforms) {
        self.audio_uniforms = uniforms;
    }

    pub fn take_optical_scan(&mut self) -> Option<OpticalScanResult> {
        self.optical_result.take()
    }

    pub fn latest_optical_scan(&self) -> Option<&OpticalScanResult> {
        self.latest_optical.as_ref()
    }

    pub fn clear_feedback(&mut self) {
        match &mut self.backend {
            Backend::Hardware(gpu) => {
                clear_feedback(&gpu.render_state, [&gpu.views[0], &gpu.views[1]])
            }
            Backend::Software { surface, .. } => surface.clear(),
        }
        self.preview = None;
        self.frame_index = 0;
        self.sampled = None;
        self.pending_gates = [0.0; NUM_LANES];
        self.probe_result = None;
        self.optical_result = None;
        self.latest_optical = None;
    }

    pub fn request_next_frame(&self, ctx: &egui::Context, now: f64) {
        if let Some((deadline, _)) = self.preview {
            ctx.request_repaint_after(Duration::from_secs_f64((deadline - now).max(0.0)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn software_viewport_steps_headlessly_and_updates_audio_scope() {
        let mut vp = FeedbackViewport::new_software();
        assert!(vp.status_label().contains("CPU fallback"));
        assert!(vp.show_audio_scope);

        let ctx = egui::Context::default();
        let mut cv = CvFrame::default();
        cv.gate_v[0] = 10.0;
        cv.feedback_v = 5.0;

        let mut scope = AudioScopeSnapshot::default();
        scope.wave_l[0] = 240;
        scope.bands = [0.85, 0.4, 0.2, 0.1];

        let id0 = vp.render_frame(&ctx, 0.0, &cv, &scope, None);
        let id1 = vp.render_frame(&ctx, FRAME_PERIOD, &cv, &scope, None);
        assert_eq!(id0, id1);
        assert_eq!(vp.latest_scope, scope);

        // Verify both T10 @group(0)-only shaders and T13 @group(1) shaders load cleanly.
        let t10_only = r#"
            struct VisualUniforms { beat: f32, z_norm: f32, roll_rad: f32, feedback_norm: f32,
                gate_energy: vec4<f32>, pitch_norm: vec4<f32>, byte_mask: u32, frame_index: u32,
                width: f32, height: f32 };
            @group(0) @binding(0) var<uniform> u: VisualUniforms;
            @vertex fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
                return vec4<f32>(0.0, 0.0, 0.0, 1.0);
            }
            @fragment fn fs_main() -> @location(0) vec4<f32> {
                return vec4<f32>(u.beat, 0.0, 0.0, 1.0);
            }
        "#;
        vp.apply_custom_shader_source("t10_compat.wgsl".to_string(), t10_only.to_string(), None)
            .expect("T10 @group(0)-only shader must remain compatible");
        vp.apply_custom_shader_source(
            "t13_audio.wgsl".to_string(),
            STARTER_SHADER_TEMPLATE_WGSL.to_string(),
            None,
        )
        .expect("T13 @group(0)+@group(1) shader must load");
    }

    #[test]
    fn feedback_steps_at_most_once_per_slot_and_retains_short_gates() {
        let ctx = egui::Context::default();
        let mut vp = FeedbackViewport::new_software();
        let scope = AudioScopeSnapshot::default();
        let silent = CvFrame::default();
        let mut hit = silent;
        hit.gate_v[0] = 10.0;
        let first = vp.render_frame(&ctx, 0.0, &silent, &scope, None);
        assert_eq!(
            vp.render_frame(&ctx, FRAME_PERIOD / 2.0, &hit, &scope, None),
            first
        );
        assert_eq!(vp.frame_index, 1);
        assert_eq!(vp.pending_gates[0], 10.0);
        vp.render_frame(&ctx, FRAME_PERIOD, &silent, &scope, None);
        assert_eq!(vp.frame_index, 2);
        assert_eq!(vp.pending_gates[0], 0.0);

        vp.render_frame(&ctx, 12.0, &silent, &scope, None);
        vp.render_frame(&ctx, 12.0, &silent, &scope, None);
        assert_eq!(vp.frame_index, 3);
        assert!((vp.preview.unwrap().0 - 12.0 - FRAME_PERIOD).abs() < 1e-9);
    }

    #[test]
    fn probes_sample_the_feedback_field_once_per_clock_request() {
        use crate::shader_bus::{Probe, Request};

        let ctx = egui::Context::default();
        let mut viewport = FeedbackViewport::new_software();
        let cv = CvFrame::default();
        let scope = AudioScopeSnapshot::default();
        let probe = |epoch, word| Probe {
            request: Request {
                epoch,
                pulse: 0,
                word,
            },
            rotation: 0,
            threshold: 96,
        };
        let dark = probe(1, 0);
        viewport.render_frame(&ctx, 0.0, &cv, &scope, Some(dark));
        let sampled = viewport.take_probe_result().unwrap();
        assert_eq!(sampled.request, dark.request);
        viewport.render_frame(&ctx, FRAME_PERIOD, &cv, &scope, Some(dark));
        assert!(viewport.take_probe_result().is_none());

        let bright = probe(2, 255);
        viewport.render_frame(&ctx, 2.0 * FRAME_PERIOD, &cv, &scope, Some(bright));
        let with_input = viewport.take_probe_result().unwrap();
        assert_eq!(with_input.request, bright.request);
        assert_ne!(sampled.word, with_input.word);

        viewport.render_frame(&ctx, 3.0 * FRAME_PERIOD, &cv, &scope, Some(probe(3, 0)));
        assert_eq!(viewport.take_probe_result().unwrap().word, sampled.word);
    }

    fn software_byte_pixels(cv: &CvFrame, word: Option<u8>) -> Vec<u8> {
        use crate::shader_bus::{Probe, Request};

        let mut viewport = FeedbackViewport::new_software();
        let probe = word.map(|word| Probe {
            request: Request { epoch: 1, pulse: 0, word },
            rotation: 0,
            threshold: 96,
        });
        viewport.render_frame(
            &egui::Context::default(), 0.0, cv, &AudioScopeSnapshot::default(), probe,
        );
        match &viewport.backend {
            Backend::Software { surface, .. } => surface.pixels().to_vec(),
            Backend::Hardware(_) => unreachable!(),
        }
    }

    #[test]
    fn software_byte_pattern_controls_render_without_shader_bus() {
        use leviathan_core::control::{ControlTarget, ControlValue};

        let base = CvFrame::default();
        let dark = software_byte_pixels(&base, None);
        let bright = software_byte_pixels(&base, Some(255));
        assert!(dark != bright, "the byte input must change the rendered image");
        let mut cv = base;
        // Preserve the legacy no-probe image even when ByteBus CV is high.
        cv.bytebus_v[..8].fill(10.0);
        assert!(software_byte_pixels(&cv, None) == dark, "unlocked no-probe rendering must retain its legacy image");
        cv.controls.values[0] = ControlValue {
            target: ControlTarget::Visual { parameter: 10 },
            base_mix: 0.0,
            offset: 255.0,
            ..ControlValue::default()
        };
        assert!(software_byte_pixels(&cv, None) == bright, "Set must render even without a shader-bus probe");
        cv.controls.values[0].offset = 0.0;
        assert!(software_byte_pixels(&cv, None) == dark, "an explicit zero must clear the byte overlay");
        cv.controls.values[0].base_mix = 1.0;
        assert!(software_byte_pixels(&cv, None) == dark, "Return must restore the legacy no-probe image");
    }

    #[test]
    fn software_byte_pattern_controls_override_and_return_to_probe_word() {
        use leviathan_core::control::{ControlTarget, ControlValue};

        let base = CvFrame::default();
        let dark = software_byte_pixels(&base, Some(0));
        let bright = software_byte_pixels(&base, Some(255));
        let mut cv = base;
        cv.controls.values[0] = ControlValue {
            target: ControlTarget::Visual { parameter: 10 },
            base_mix: 0.0,
            offset: 255.0,
            ..ControlValue::default()
        };
        assert!(software_byte_pixels(&cv, Some(0)) == bright, "Set must override a zero probe word");
        cv.controls.values[0].offset = 0.0;
        assert!(software_byte_pixels(&cv, Some(255)) == dark, "Set zero must override a nonzero probe word");
        cv.controls.values[0].base_mix = 1.0;
        assert!(software_byte_pixels(&cv, Some(255)) == bright, "Return must restore the probe word");
        cv.controls.values[0].base_mix = 0.5;
        cv.controls.values[0].offset = 10.0;
        assert!(
            software_byte_pixels(&cv, Some(200)) == software_byte_pixels(&base, Some(110)),
            "a ramp must use the current probe word as its base",
        );
    }

    #[test]
    #[ignore = "requires a wgpu adapter"]
    fn wgpu_shader_probe_reads_rendered_texels_in_bit_order() {
        use crate::shader_bus::{Probe, Request};

        fn wait<F: Future>(future: F) -> F::Output {
            let mut future = std::pin::pin!(future);
            let waker = Waker::from(Arc::new(NoopWake));
            let mut context = Context::from_waker(&waker);
            for _ in 0..500 {
                if let Poll::Ready(output) = future.as_mut().poll(&mut context) {
                    return output;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("wgpu setup timed out");
        }

        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::from_env_or_default());
        let adapter = wait(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
            .expect("wgpu adapter");
        let (device, queue) =
            wait(adapter.request_device(&wgpu::DeviceDescriptor::default(), None)).unwrap();
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let renderer = egui_wgpu::Renderer::new(&device, format, None, 1, false);
        let rs = egui_wgpu::RenderState {
            adapter,
            available_adapters: Vec::new(),
            device,
            queue,
            target_format: format,
            renderer: Arc::new(egui::mutex::RwLock::new(renderer)),
        };
        let mut gpu = GpuPingPong::new(&rs, 64, 36);
        let ids = gpu.texture_ids;
        assert_ne!(ids[0], ids[1]);
        for id in &ids { assert!(rs.renderer.read().texture(id).is_some()); }
        gpu.replace_shader(r#"
            struct VisualUniforms { beat: f32, z_norm: f32, roll_rad: f32, feedback_norm: f32,
                gate_energy: vec4<f32>, pitch_norm: vec4<f32>, byte_mask: u32, frame_index: u32,
                width: f32, height: f32 };
            @group(0) @binding(0) var<uniform> u: VisualUniforms;
            @vertex fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
                let corners = array<vec2<f32>, 3>(vec2(-1.0, -1.0), vec2(3.0, -1.0), vec2(-1.0, 3.0));
                return vec4<f32>(corners[i], 0.0, 1.0);
            }
            @fragment fn fs_main(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
                let bright = select(0.0, 1.0, p.x >= u.width * 0.5 && (u.byte_mask & 1u) == 1u);
                return vec4<f32>(bright, bright, bright, 1.0);
            }
        "#).unwrap();
        let probe = Probe {
            request: Request {
                epoch: 2,
                pulse: 8,
                word: 1,
            },
            rotation: 13,
            threshold: 128,
        };
        let uniforms = VisualUniforms {
            width: 64.0,
            height: 36.0,
            byte_mask: 1,
            ..Default::default()
        };
        assert_eq!(
            gpu.step(
                &uniforms,
                &AudioUniforms::default(),
                &AudioScopeSnapshot::default(),
                Some(probe),
                None
            ),
            ids[1]
        );
        let _ = rs.device.poll(wgpu::Maintain::Wait);
        let first = gpu.readback.as_mut().unwrap().poll(&rs.device).unwrap();
        assert_eq!(first.request, probe.request);
        assert_eq!(first.word, 0xc3);

        let dark = Probe {
            request: Request {
                pulse: 9,
                word: 0,
                ..probe.request
            },
            ..probe
        };
        let second_id = gpu.step(
            &VisualUniforms {
                byte_mask: 0,
                ..uniforms
            },
            &AudioUniforms::default(),
            &AudioScopeSnapshot::default(),
            Some(dark),
            None,
        );
        assert_eq!(second_id, ids[0]);
        let _ = rs.device.poll(wgpu::Maintain::Wait);
        let second = gpu.readback.as_mut().unwrap().poll(&rs.device).unwrap();
        assert_eq!(second.request, dark.request);
        assert_eq!(second.word, 0);

        // Read the previous completed target on successive frames. Replacing
        // a shader keeps both bindings and the accumulated feedback field.
        let accumulation_shader = r#"
            struct VisualUniforms { beat: f32, z_norm: f32, roll_rad: f32, feedback_norm: f32,
                gate_energy: vec4<f32>, pitch_norm: vec4<f32>, byte_mask: u32, frame_index: u32,
                width: f32, height: f32 };
            @group(0) @binding(0) var<uniform> u: VisualUniforms;
            @group(0) @binding(1) var previous: texture_2d<f32>;
            @group(0) @binding(2) var feedback_sampler: sampler;
            @vertex fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
                let corners = array<vec2<f32>, 3>(vec2(-1.0, -1.0), vec2(3.0, -1.0), vec2(-1.0, 3.0));
                return vec4<f32>(corners[i], 0.0, 1.0);
            }
            @fragment fn fs_main(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
                let value = textureSample(previous, feedback_sampler, p.xy / vec2(u.width, u.height)).r + 0.25;
                return vec4<f32>(value, value, value, 1.0);
            }
        "#;
        gpu.replace_shader(accumulation_shader).unwrap();
        for (index, (id, word)) in [(ids[1], 0), (ids[0], 0), (ids[1], 255)].into_iter().enumerate() {
            if index == 2 { gpu.replace_shader(accumulation_shader).unwrap(); }
            let next = Probe {
                request: Request { pulse: 10 + index as u64, ..probe.request },
                threshold: 160,
                ..probe
            };
            assert_eq!(
                gpu.step(
                    &uniforms,
                    &AudioUniforms::default(),
                    &AudioScopeSnapshot::default(),
                    Some(next),
                    None
                ),
                id
            );
            let _ = rs.device.poll(wgpu::Maintain::Wait);
            assert_eq!(gpu.readback.as_mut().unwrap().poll(&rs.device).unwrap().word, word);
            assert_eq!(gpu.texture_ids, ids);
            for id in &ids { assert!(rs.renderer.read().texture(id).is_some()); }
        }
        clear_feedback(&rs, [&gpu.views[0], &gpu.views[1]]);
        assert_eq!(
            gpu.step(
                &uniforms,
                &AudioUniforms::default(),
                &AudioScopeSnapshot::default(),
                Some(dark),
                None
            ),
            ids[0]
        );
        let _ = rs.device.poll(wgpu::Maintain::Wait);
        assert_eq!(gpu.readback.as_mut().unwrap().poll(&rs.device).unwrap().word, 0);
        drop(gpu);
        for id in &ids { assert!(rs.renderer.read().texture(id).is_none(), "native binding leaked after drop"); }
    }

    #[test]
    fn wgsl_drop_loads_custom_shader_and_ignores_wav_files() {
        assert!(is_wgsl_drop("feedback.wgsl", None));
        assert!(is_wgsl_drop("FEEDBACK.WGSL", None));
        assert!(is_wgsl_drop("", Some(Path::new("/tmp/custom.wgsl"))));
        assert!(!is_wgsl_drop("drum.wav", Some(Path::new("/tmp/drum.wav"))));

        let mut vp = FeedbackViewport::new_software();
        let ctx = egui::Context::default();

        let mut wav_raw = egui::RawInput::default();
        wav_raw.dropped_files.push(egui::DroppedFile {
            name: "snare.wav".to_string(),
            bytes: Some(Arc::from([0u8, 1, 2, 3].as_slice())),
            ..Default::default()
        });
        let _ = ctx.run(wav_raw, |ctx| {
            assert!(!vp.poll_shader_drop(ctx));
        });
        assert!(vp.custom_shader().is_none());
        assert!(vp.shader_error.is_none());

        let mut wgsl_raw = egui::RawInput::default();
        wgsl_raw.hovered_files.push(egui::HoveredFile {
            path: Some(PathBuf::from("dropped_fx.wgsl")),
            ..Default::default()
        });
        wgsl_raw.dropped_files.push(egui::DroppedFile {
            name: "dropped_fx.wgsl".to_string(),
            bytes: Some(Arc::from(STARTER_SHADER_TEMPLATE_WGSL.as_bytes())),
            ..Default::default()
        });
        let mut hov = false;
        let _ = ctx.run(wgsl_raw, |ctx| {
            hov = vp.poll_shader_drop(ctx);
        });
        assert!(hov);
        assert_eq!(
            vp.custom_shader().map(|s| s.name.as_str()),
            Some("dropped_fx.wgsl")
        );
        assert!(vp.shader_error.is_none());
    }

    #[test]
    fn invalid_shader_retains_previous_valid_shader_and_hot_reloads_on_mtime_change() {
        let path = std::env::temp_dir().join(format!(
            "leviathan-hot-reload-{}.wgsl",
            std::process::id()
        ));
        FeedbackViewport::export_starter_template(&path).expect("export starter wgsl");

        let mut vp = FeedbackViewport::new_software();
        vp.load_shader_path(&path).expect("load exported starter");
        assert_eq!(
            vp.custom_shader().map(|s| s.wgsl.as_str()),
            Some(STARTER_SHADER_TEMPLATE_WGSL)
        );
        assert!(vp.shader_error.is_none());

        let base_mtime = fs::metadata(&path).unwrap().modified().unwrap();

        fs::write(&path, "// broken live edit\nfn fs_main() {").unwrap();
        fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(base_mtime + std::time::Duration::from_secs(2))
            .unwrap();
        vp.poll_hot_reload(1.0);
        assert!(vp.shader_error.is_some());
        assert_eq!(
            vp.custom_shader().map(|s| s.wgsl.as_str()),
            Some(STARTER_SHADER_TEMPLATE_WGSL),
            "previous valid shader must remain active when hot-reload fails"
        );

        let updated_wgsl = STARTER_SHADER_TEMPLATE_WGSL.replace("12.0 * length", "20.0 * length");
        fs::write(&path, &updated_wgsl).unwrap();
        fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(base_mtime + std::time::Duration::from_secs(4))
            .unwrap();
        vp.poll_hot_reload(2.0);
        assert!(vp.shader_error.is_none());
        assert_eq!(
            vp.custom_shader().map(|s| s.wgsl.as_str()),
            Some(updated_wgsl.as_str())
        );

        vp.reset_builtin_shader();
        assert!(vp.custom_shader().is_none());
        assert!(vp.watched_path.is_none());

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn optical_scan_extracts_slit_and_contour_from_feedback_viewport() {
        use leviathan_gpu::optical::{OpticalScanConfig, OpticalScanMode};

        let ctx = egui::Context::default();
        let mut vp = FeedbackViewport::new_software();
        let scope = AudioScopeSnapshot::default();
        let mut cv = CvFrame::default();
        cv.gate_v[0] = 10.0;
        cv.gate_v[1] = 10.0;
        cv.gate_v[3] = 10.0;
        cv.feedback_v = 7.5;
        cv.z_v = 6.0;

        // Disabled by default: emits no optical frames.
        vp.render_frame(&ctx, 0.0, &cv, &scope, None);
        assert!(vp.take_optical_scan().is_none());

        // Enable Hybrid mode and step several feedback frames.
        vp.set_optical_scan(Some(OpticalScanConfig {
            mode: OpticalScanMode::Hybrid,
            slit_x: 0.5,
            slit_spread: 0.12,
            threshold: 0.25,
        }));
        let mut last = None;
        for step in 1..=6 {
            cv.beat = step as f64 * 0.25;
            vp.render_frame(&ctx, step as f64 * FRAME_PERIOD, &cv, &scope, None);
            if let Some(scan) = vp.take_optical_scan() {
                last = Some(scan);
            }
        }
        let scan = last.expect("software viewport should produce optical scan frames");
        assert!(scan.energy > 0.05, "energy={}", scan.energy);
        assert!(scan.left.iter().all(|v| v.is_finite()));
        assert!(scan.right.iter().all(|v| v.is_finite()));
        assert!(vp.latest_optical_scan().is_some());

        vp.set_optical_scan(None);
        assert!(vp.latest_optical_scan().is_none());
    }
                             }
