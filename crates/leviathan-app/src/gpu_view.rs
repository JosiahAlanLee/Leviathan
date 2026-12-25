use std::fs;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::task::{Context, Poll, Wake, Waker};
use std::time::{Duration, SystemTime};

use eframe::{egui, egui_wgpu, wgpu};
use leviathan_core::control::RunMode;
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
use crate::visual_timeline::{VisualConsumer, MAX_TICKS_PER_PRESENTATION, QUEUE_CAPACITY};
use leviathan_gpu::visual_control::VisualMorphState;

/// The geomantic chart drawn from `AudioScopeSnapshot::shield`.
pub(crate) const SHIELD_WGSL: &str = include_str!("gpu_view/shield.wgsl");
const GPU_WIDTH: u32 = 640;
const GPU_HEIGHT: u32 = 360;
const CPU_FALLBACK_WIDTH: usize = 160;
const CPU_FALLBACK_HEIGHT: usize = 90;
const HOT_RELOAD_POLL_SECS: f64 = 0.5;
const FRAME_PERIOD: f64 = 1.0 / 60.0;
const DEFAULT_STARTER_PATH: &str = "custom_feedback.wgsl";
const MAX_GPU_TICKS_IN_FLIGHT: usize = 16;
const LIVE_RETURN_NOTICE: &str = "Composition uses live GPU/optical feedback; audio still depends on readback arrival. The visual clock alone does not make this loop repeatable.";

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

/// Grid readback: reads a 32x18 luma grid from the GPU.
/// The grid texture is 32x18 R32Float, copied into a buffer with
/// bytes_per_row = COPY_BYTES_PER_ROW_ALIGNMENT (256) and rows_per_image = 18,
/// giving a 256 x 18 = 4608 byte buffer.
struct ProbeReadback {
    /// Buffer for reading back the 32x18 grid
    buffer: wgpu::Buffer,
    /// The luma grid pass (created lazily)
    grid_pass: Option<LumaGridPass>,
    /// Pending probe request with its texture dimensions
    pending: Option<(
        crate::shader_bus::Probe,
        u32, // texture width
        u32, // texture height
        mpsc::Receiver<Result<(), wgpu::BufferAsyncError>>,
    )>,
    /// Error from grid pass creation (if any)
    grid_pass_error: Option<String>,
}

impl ProbeReadback {
    fn new(device: &wgpu::Device) -> Self {
        // Buffer: 256 bytes per row * 18 rows = 4608 bytes
        let bytes_per_row = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let rows = 18u32;
        Self {
            buffer: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("luma grid readback"),
                size: u64::from(bytes_per_row) * u64::from(rows),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            }),
            grid_pass: None,
            pending: None,
            grid_pass_error: None,
        }
    }

    /// Encode the luma grid pass and copy.
    /// Creates the grid pass lazily on first use.
    /// Encodes the grid pass and its readback copy. Returns false when the grid
    /// pass is unavailable, so the caller must not map (no reply is sent).
    fn copy(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        texture: &wgpu::Texture,
    ) -> bool {
        // Try to create the grid pass if it doesn't exist
        let grid_pass = if self.grid_pass_error.is_some() {
            // Don't retry if we already failed
            return false;
        } else if let Some(gp) = &self.grid_pass {
            gp
        } else {
            match LumaGridPass::new(device) {
                Ok(gp) => {
                    self.grid_pass = Some(gp);
                    self.grid_pass.as_ref().unwrap()
                }
                Err(err) => {
                    // Log error once and skip
                    eprintln!("Luma grid pass creation failed: {}", err);
                    self.grid_pass_error = Some(err);
                    return false;
                }
            }
        };

        // Create bind group for this source texture
        let source_view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = grid_pass.create_bind_group(device, &source_view);

        // Encode the grid pass
        grid_pass.encode(encoder, &bind_group);

        // Copy the entire 32x18 grid into the readback buffer
        encoder.copy_texture_to_buffer(
            grid_pass.target.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &self.buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT),
                    rows_per_image: Some(18),
                },
            },
            wgpu::Extent3d {
                width: 32,
                height: 18,
                depth_or_array_layers: 1,
            },
        );
        true
    }

    fn map(&mut self, probe: crate::shader_bus::Probe, width: u32, height: u32) {
        let (send, receive) = mpsc::channel();
        self.buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = send.send(result);
            });
        self.pending = Some((probe, width, height, receive));
    }

    fn poll_grid(&mut self, device: &wgpu::Device) -> Option<(crate::shader_bus::Probe, u32, u32, crate::shader_bus::LumaGrid)> {
        let (probe, width, height, receive) = self.pending.as_ref()?;
        let _ = device.poll(wgpu::Maintain::Poll);
        let result = receive.try_recv();
        if matches!(result, Err(mpsc::TryRecvError::Empty)) {
            return None;
        }
        let probe = *probe;
        let width = *width;
        let height = *height;
        self.pending = None;
        result.ok()?.ok()?;

        // Read the buffer and build the luma grid
        let mapped = self.buffer.slice(..).get_mapped_range();
        let bytes_per_row = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize;

        use crate::shader_bus::{LUMA_GRID_H, LUMA_GRID_W, LumaGrid};
        let mut grid: LumaGrid = [0.0f32; LUMA_GRID_W * LUMA_GRID_H];

        for i in 0..LUMA_GRID_H {
            for j in 0..LUMA_GRID_W {
                let start = i * bytes_per_row + j * 4;
                grid[i * LUMA_GRID_W + j] =
                    f32::from_le_bytes(mapped[start..start + 4].try_into().unwrap());
            }
        }

        drop(mapped);
        self.buffer.unmap();

        Some((probe, width, height, grid))
    }

    fn poll(&mut self, device: &wgpu::Device) -> Option<crate::shader_bus::LumaReply> {
        let result = self.poll_grid(device)?;
        let (probe, width, height, grid) = result;
        Some(probe.luma_reply_from_grid(&grid, width, height))
    }
}

/// Luma grid render pass: reduces the source texture to a 32x18 grid of mean luma values.
struct LumaGridPass {
    /// 32x18 R32Float target texture for the grid
    target: wgpu::Texture,
    /// View of the target texture
    target_view: wgpu::TextureView,
    /// Pipeline for rendering the grid
    pipeline: wgpu::RenderPipeline,
    /// Bind group layout for the source texture
    bind_group_layout: wgpu::BindGroupLayout,
}

/// Module-level WGSL shader for the luma grid pass.
const LUMA_GRID_WGSL: &str = r#"
    @vertex
    fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
        let corners = array<vec2<f32>, 3>(
            vec2(-1.0, -1.0),
            vec2(3.0, -1.0),
            vec2(-1.0, 3.0)
        );
        return vec4<f32>(corners[i], 0.0, 1.0);
    }

    @group(0) @binding(0)
    var source_tex: texture_2d<f32>;

    @fragment
    fn fs_main(@builtin(position) in_position: vec4<f32>) -> @location(0) f32 {
        // These integer box bounds match shader_bus::luma_grid_from_rgba.
        let cell = vec2<u32>(in_position.xy);
        let grid_size = vec2<u32>(32u, 18u);
        let size = textureDimensions(source_tex);
        let start = cell * size / grid_size;
        let end = (cell + vec2<u32>(1u)) * size / grid_size;

        // Recover the RGBA8 channel values before summing to avoid rounding each pixel's luma.
        var sum_rgb = vec3<u32>(0u);
        for (var y = start.y; y < end.y; y += 1u) {
            for (var x = start.x; x < end.x; x += 1u) {
                let rgb = textureLoad(source_tex, vec2<u32>(x, y), 0).rgb;
                sum_rgb += vec3<u32>(round(rgb * 255.0));
            }
        }
        let count = (end.x - start.x) * (end.y - start.y);
        let sum_luma = dot(vec3<f32>(sum_rgb), vec3<f32>(54.0, 183.0, 19.0));
        return sum_luma / (f32(max(count, 1u)) * 256.0 * 255.0);
    }
"#;

impl LumaGridPass {
    fn new(device: &wgpu::Device) -> Result<Self, String> {
        let grid_w = 32u32;
        let grid_h = 18u32;

        // Target texture for the grid
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("luma grid target"),
            size: wgpu::Extent3d {
                width: grid_w,
                height: grid_h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let target_view = target.create_view(&wgpu::TextureViewDescriptor::default());

        let bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("luma grid bgl"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                }],
            });

        // Pipeline layout
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("luma grid pl"),
            bind_group_layouts: &[&bind_group_layout],
            push_constant_ranges: &[],
        });

        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("luma_grid_wgsl"),
            source: wgpu::ShaderSource::Wgsl(LUMA_GRID_WGSL.into()),
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("luma grid pipeline"),
            layout: Some(&pipeline_layout),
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
                    format: wgpu::TextureFormat::R32Float,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            multiview: None,
            cache: None,
        });

        let err_fut = device.pop_error_scope();
        if let Some(err) = block_on_wgpu_error(device, err_fut) {
            return Err(format!("Luma grid WGSL validation error: {err}"));
        }

        Ok(Self {
            target,
            target_view,
            pipeline,
            bind_group_layout,
        })
    }

    /// Create a bind group for the given source texture view.
    fn create_bind_group(
        &self,
        device: &wgpu::Device,
        source_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("luma grid bg"),
            layout: &self.bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(source_view),
            }],
        })
    }

    /// Encode the grid pass: render the source texture into the 32x18 grid.
    fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        bind_group: &wgpu::BindGroup,
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("luma grid pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.target_view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, bind_group, &[]);
        pass.draw(0..3, 0..1);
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

pub(crate) mod graph;
#[cfg(any(test, not(target_os="android")))]
pub(crate) mod movie;
#[cfg(not(target_os="android"))]
mod projector;

/// The live picture on black. Movie export keeps the RGB and drops alpha, so a
/// transparent output (a cutout mesh on display) must not show the panel behind it.
pub(crate) fn picture(id: egui::TextureId, size: egui::Vec2) -> egui::Image<'static> {
    egui::Image::new((id, size)).bg_fill(egui::Color32::BLACK)
}

fn feedback_entries() -> [wgpu::BindGroupLayoutEntry; 3] {
    [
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
    ]
}

fn draw(encoder: &mut wgpu::CommandEncoder, view: &wgpu::TextureView,
    pipeline: &wgpu::RenderPipeline, input: &wgpu::BindGroup, audio: &wgpu::BindGroup, vertices: u32) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("leviathan_feedback_pass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view, resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, input, &[]);
    pass.set_bind_group(1, audio, &[]);
    pass.draw(0..vertices, 0..1);
}

struct GpuPingPong {
    graph: Option<graph::Graph>,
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
    /// `@group(1) @binding(2)`: spectrum, triggered trace and spectrogram history.
    audio_spectra: wgpu::Texture,
    spectra: leviathan_gpu::SpectraImage,
    texture_ids: [egui::TextureId; 2],
    front_idx: usize,
    width: u32,
    height: u32,
    readback: Option<ProbeReadback>,
    optical_readback: Option<OpticalReadback>,
    composition_in_flight: Arc<AtomicUsize>,
    /// Decoded media, carried from graph to graph.
    media: graph::media::Library,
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
                    entries: &feedback_entries(),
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

        let audio_spectra = rs.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("leviathan_audio_spectra"),
            size: wgpu::Extent3d {
                width: leviathan_gpu::SPECTRA_WIDTH,
                height: leviathan_gpu::SPECTRA_HEIGHT,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let audio_spectra_view = audio_spectra.create_view(&wgpu::TextureViewDescriptor::default());
        let mut spectra = leviathan_gpu::SpectraImage::default();
        spectra.upload(|row, rows, bytes| write_spectra(&rs.queue, &audio_spectra, row, rows, bytes));

        let audio_uniform_buf = rs.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("leviathan_audio_uniforms"),
            // Existing shaders consume the unchanged 32-byte prefix.
            size: (std::mem::size_of::<AudioUniforms>() + std::mem::size_of::<[[f32; 4]; 7]>()
                + std::mem::size_of::<[u32; 4]>()) as u64,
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
                        // Vertex stages read it too, to draw traces as strokes.
                        wgpu::BindGroupLayoutEntry {
                            binding: 2,
                            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                            ty: wgpu::BindingType::Texture {
                                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                                view_dimension: wgpu::TextureViewDimension::D2,
                                multisampled: false,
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
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&audio_spectra_view),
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
            graph: None,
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
            audio_spectra,
            spectra,
            texture_ids,
            front_idx: 0,
            width,
            height,
            readback: None,
            optical_readback: None,
            composition_in_flight: Arc::new(AtomicUsize::new(0)),
            media: Default::default(),
        }
    }

    fn replace_shader(&mut self, wgsl_source: &str) -> Result<(), String> {
        if let Some(graph) = &mut self.graph {
            return graph.replace(&self.render_state, wgsl_source);
        }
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

        self.render_state.queue.write_buffer(
            &self.audio_uniform_buf,
            std::mem::size_of::<AudioUniforms>() as u64,
            scope.prism_bytes(),
        );
        self.render_state.queue.write_buffer(
            &self.audio_uniform_buf,
            (std::mem::size_of::<AudioUniforms>() + scope.prism_bytes().len()) as u64,
            scope.shield_bytes(),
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

        self.spectra.push(scope);
        let (queue, texture) = (&self.render_state.queue, &self.audio_spectra);
        self.spectra.upload(|row, rows, bytes| write_spectra(queue, texture, row, rows, bytes));

        let src = self.front_idx;
        let dst = 1 - src;

        let mut encoder =
            self.render_state
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("leviathan_feedback_step"),
                });
        if let Some(graph) = &mut self.graph {
            self.render_state.queue.write_buffer(&graph.kinetic, 0, scope.kinetic_bytes());
            self.render_state.queue.write_buffer(&graph.helix, 0, scope.helix_bytes());
            graph.encode(&mut encoder, &self.audio_bind_group, &self.views[dst], &self.render_state.queue, uniforms);
        } else {
            // Each legacy group reads the opposite view.
            draw(&mut encoder, &self.views[dst], &self.pipeline, &self.bind_groups[dst], &self.audio_bind_group, 3);
        }
        let probe_copied = probe.is_some()
            && self
                .readback
                .get_or_insert_with(|| ProbeReadback::new(&self.render_state.device))
                .copy(&self.render_state.device, &mut encoder, &self.textures[dst]);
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
        if let Some(probe) = probe.filter(|_| probe_copied) {
            self.readback.as_mut().unwrap().map(probe, self.width, self.height);
        }
        if let Some(config) = optical_ready {
            self.optical_readback.as_mut().unwrap().map(config);
        }

        self.front_idx = dst;
        self.texture_ids[dst]
    }

    fn step_composition(&mut self, uniforms: &VisualUniforms, audio_uniforms: &AudioUniforms,
        scope: &AudioScopeSnapshot, probe: Option<crate::shader_bus::Probe>,
        optical: Option<OpticalScanConfig>) -> egui::TextureId {
        self.composition_in_flight.fetch_add(1, Ordering::AcqRel);
        let id = self.step(uniforms, audio_uniforms, scope, probe, optical);
        let outstanding = Arc::clone(&self.composition_in_flight);
        self.render_state.queue.on_submitted_work_done(move || {
            outstanding.fetch_sub(1, Ordering::AcqRel);
        });
        id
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

/// Write `rows` rows of `audio_spectra` from `first`.
fn write_spectra(queue: &wgpu::Queue, texture: &wgpu::Texture, first: u32, rows: u32, bytes: &[u8]) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d { x: 0, y: first, z: 0 },
            aspect: wgpu::TextureAspect::All,
        },
        bytes,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(8 * leviathan_gpu::SPECTRA_WIDTH),
            rows_per_image: Some(rows),
        },
        wgpu::Extent3d { width: leviathan_gpu::SPECTRA_WIDTH, height: rows, depth_or_array_layers: 1 },
    );
}

fn clear_feedback<'a>(rs: &egui_wgpu::RenderState, views: impl IntoIterator<Item = &'a wgpu::TextureView>) {
    clear_targets(rs, views.into_iter().map(|view| (view, wgpu::Color::BLACK)));
}

fn clear_targets<'a>(rs: &egui_wgpu::RenderState,
    views: impl IntoIterator<Item = (&'a wgpu::TextureView, wgpu::Color)>) {
    let mut encoder = rs
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("leviathan_feedback_clear"),
        });
    for (view, colour) in views {
        let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(colour),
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
    #[cfg(not(target_os="android"))]
    pub(crate) projector: bool,
    pub(crate) scenes: crate::scenes::Curves,
    pub(crate) studio: graph::studio::Studio,
    pub(crate) modeler: Box<graph::Modeler>,
    graph_draft: (bool, graph::Settings),
    colony_notes: graph::colony::Request,
    pond_bytes: graph::pond::Request,
    pond_ear: graph::pond::Listening,
    graph_dirty: bool,
    graph_error: Option<String>,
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
    probe_result: Option<crate::shader_bus::LumaReply>,
    optical_config: Option<OpticalScanConfig>,
    optical_result: Option<OpticalScanResult>,
    latest_optical: Option<OpticalScanResult>,
    morph_bank: Box<leviathan_core::morph::MorphBank>,
    morph_value: f32,
    audio_uniforms: AudioUniforms,
    timeline_mode: RunMode,
    timeline_epoch: Option<u64>,
    timeline_next_tick: Option<u64>,
    timeline_error: Option<&'static str>,
    timeline_pending: usize,
    timeline_live_return: bool,
}

impl FeedbackViewport {
    fn from_backend(backend: Backend, status_label: String) -> Self {
        Self {
            backend,
            #[cfg(not(target_os="android"))]
            projector: false,
            scenes: Default::default(),
            studio: Default::default(),
            modeler: Default::default(),
            graph_draft: Default::default(),
            colony_notes: None,
            pond_bytes: None,
            pond_ear: None,
            graph_dirty: false,
            graph_error: None,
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
            timeline_mode: RunMode::Free,
            timeline_epoch: None,
            timeline_next_tick: None,
            timeline_error: None,
            timeline_pending: 0,
            timeline_live_return: false,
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

    pub fn timeline_status(&self) -> Option<&'static str> {
        self.timeline_error.or_else(|| (self.timeline_mode == RunMode::Composition && self.timeline_live_return).then_some(LIVE_RETURN_NOTICE))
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

    pub(crate) fn load_prism(&mut self) {
        let _ = self.apply_custom_shader_source(
            "prism_harp.wgsl".into(), include_str!("gpu_view/prism.wgsl").into(), None,
        );
    }

    pub(crate) fn load_shield(&mut self) {
        let _ = self.apply_custom_shader_source(
            "shield.wgsl".into(), SHIELD_WGSL.into(), None,
        );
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
        if self.timeline_mode == RunMode::Composition {
            if let Some(error) = self.timeline_error {
                ui.colored_label(egui::Color32::from_rgb(255, 115, 115), error);
            } else {
                ui.small(format!("Composition · audio-owned 60 Hz · {} queued ticks", self.timeline_pending));
            }
            if self.timeline_live_return { ui.small(LIVE_RETURN_NOTICE); }
        }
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

            if ui.selectable_label(self.active_shader.as_ref().is_some_and(|s| s.name == "prism_harp.wgsl"), "Prism Harp")
                .on_hover_text("Show seven resonating strings. Choose Prism Harp on a tracker lane to excite them.")
                .clicked() {
                self.load_prism();
            }
            if ui.selectable_label(self.active_shader.as_ref().is_some_and(|s| s.name == "shield.wgsl"), "Shield")
                .on_hover_text("Show a geomantic chart in sand. Add Shield in Patch Studio to cast one.")
                .clicked() {
                self.load_shield();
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

    /// Free preserves the original render cadence. Composition advances only
    /// from audio-owned snapshots and can catch up without dropping simulation
    /// ticks when presentation stalls. GPU work and CPU backlog are bounded.
    pub fn render_with_timeline(
        &mut self,
        ctx: &egui::Context,
        now: f64,
        cv: &CvFrame,
        scope: &AudioScopeSnapshot,
        probe: Option<crate::shader_bus::Probe>,
        mode: RunMode,
        stream: &mut VisualConsumer,
    ) -> egui::TextureId {
        if mode == RunMode::Free {
            if self.timeline_mode != mode {
                self.clear_feedback();
                self.timeline_epoch = None;
                self.timeline_next_tick = None;
                self.timeline_error = None;
            }
            self.timeline_mode = mode;
            self.timeline_live_return = false;
            let epoch = stream.epoch();
            let mut reset = false;
            for _ in 0..QUEUE_CAPACITY {
                let Some(snapshot) = stream.pop() else { break; };
                reset |= snapshot.epoch == epoch && snapshot.reset;
            }
            if reset { self.clear_feedback(); }
            self.timeline_pending = stream.pending();
            return self.render_frame(ctx, now, cv, scope, probe);
        }

        self.timeline_mode = mode;
        self.timeline_live_return = probe.is_some() || self.optical_config.is_some();
        self.begin_timeline_epoch(stream.epoch());
        if let Some(probe) = probe {
            if self.probe_epoch != Some(probe.request.epoch) {
                self.clear_feedback();
                self.probe_epoch = Some(probe.request.epoch);
            }
        }
        if let Backend::Hardware(gpu) = &mut self.backend {
            // Poll callbacks without waiting for a fence or blocking audio.
            let _ = gpu.render_state.device.poll(wgpu::Maintain::Poll);
            // Keep existing live GPU-to-audio routing. Arrival timing remains an
            // external input; only recorded replay can remove that dependency.
            if let Some(readback) = gpu.readback.as_mut() {
                self.probe_result = readback.poll(&gpu.render_state.device);
            }
            if let Some(scan) = gpu.optical_readback.as_mut()
                .and_then(|readback| readback.poll(&gpu.render_state.device))
            {
                if self.optical_config.is_some() {
                    self.latest_optical = Some(scan);
                    self.optical_result = Some(scan);
                }
            }
        }
        let mut processed = 0;
        for _ in 0..QUEUE_CAPACITY {
            let epoch = stream.epoch();
            self.begin_timeline_epoch(epoch);
            if stream.overflowed(epoch) {
                self.timeline_error = Some("Visual timeline overflow or missing audio input. Reset transport to restart Composition.");
            }
            if self.timeline_error.is_some() {
                // Make room for the next explicitly restarted epoch. No partial
                // catch-up is passed off as a complete composition after loss.
                let Some(_) = stream.pop() else { break; };
                continue;
            }
            if processed == MAX_TICKS_PER_PRESENTATION { break; }
            if let Backend::Hardware(gpu) = &self.backend {
                if gpu.composition_in_flight.load(Ordering::Acquire) >= MAX_GPU_TICKS_IN_FLIGHT { break; }
            }
            let Some(snapshot) = stream.pop() else { break; };
            let current_epoch = stream.epoch();
            self.begin_timeline_epoch(current_epoch);
            if snapshot.epoch != current_epoch { continue; }
            if self.timeline_next_tick.is_some_and(|expected| snapshot.tick != expected)
                || snapshot.sample_rate_hz == 0
                || snapshot.tick != snapshot.sample_position.saturating_mul(crate::visual_timeline::TICKS_PER_SECOND)
                    / u64::from(snapshot.sample_rate_hz.max(1))
            {
                self.timeline_error = Some("Visual timeline discontinuity. Reset transport to restart Composition.");
                continue;
            }
            if snapshot.reset { self.clear_feedback(); }
            self.latest_scope = snapshot.scope;
            self.audio_uniforms = snapshot.audio;
            self.set_optical_scan(snapshot.optical);
            self.timeline_live_return |= snapshot.optical.is_some();
            let id = self.step_frame(ctx, &snapshot.cv, &snapshot.scope, snapshot.tick as u32,
                probe, true, &snapshot.morph);
            self.frame_index = (snapshot.tick as u32).wrapping_add(1);
            self.timeline_next_tick = Some(snapshot.tick.wrapping_add(1));
            self.preview = Some((now + FRAME_PERIOD, id));
            processed += 1;
        }
        self.timeline_pending = stream.pending();
        if self.timeline_pending > 0 && self.timeline_error.is_none() && processed > 0 { ctx.request_repaint(); }
        if self.watched_path.is_some() { ctx.request_repaint_after(Duration::from_secs_f64(HOT_RELOAD_POLL_SECS)); }
        // Keep polling a playing stream without generating a feedback step. A
        // pause therefore preserves both the displayed image and frame_index.
        ctx.request_repaint_after(Duration::from_secs_f64(FRAME_PERIOD));
        let id = self.texture_without_step(ctx);
        // The next presentation deadline still advances during a pause. Leaving
        // a past deadline here would make request_next_frame spin on an idle
        // composition, and repeatedly upload an unchanged software image.
        self.preview = Some((now + FRAME_PERIOD, id));
        id
    }

    fn begin_timeline_epoch(&mut self, epoch: u64) {
        if self.timeline_epoch != Some(epoch) {
            self.clear_feedback();
            self.timeline_epoch = Some(epoch);
            self.timeline_next_tick = None;
            self.timeline_error = None;
        }
    }

    fn texture_without_step(&mut self, ctx: &egui::Context) -> egui::TextureId {
        if let Some((_, id)) = self.preview { return id; }
        match &mut self.backend {
            Backend::Hardware(gpu) => gpu.texture_ids[gpu.front_idx],
            Backend::Software { surface, preview_tex } => {
                let image = egui::ColorImage::from_rgba_unmultiplied([surface.width, surface.height], surface.pixels());
                let tex = preview_tex.get_or_insert_with(|| ctx.load_texture("feedback_surface_cpu", image.clone(), egui::TextureOptions::LINEAR));
                tex.set(image, egui::TextureOptions::LINEAR);
                tex.id()
            }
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
        let morph = VisualMorphState::capture(&*self.morph_bank, self.morph_value);
        let id = self.step_frame(ctx, &cv, scope, frame, probe, false, &morph);
        self.preview = Some((next, id));
        id
    }

    fn step_frame(
        &mut self,
        ctx: &egui::Context,
        cv: &CvFrame,
        scope: &AudioScopeSnapshot,
        frame: u32,
        probe: Option<crate::shader_bus::Probe>,
        composition: bool,
        morph: &VisualMorphState,
    ) -> egui::TextureId {
        let word = probe.map(|probe| probe.request.word);
        let probe = probe.filter(|probe| self.sampled != Some(probe.request));

        match &mut self.backend {
            Backend::Hardware(gpu) => {
                let uniforms = self.scenes.apply(cv, morph.uniforms_from_cv(cv, frame, gpu.width, gpu.height, word));
                let probe = probe.filter(|_| {
                    gpu.readback
                        .as_ref()
                        .is_none_or(|readback| readback.pending.is_none())
                });
                if let Some(probe) = probe {
                    self.sampled = Some(probe.request);
                }
                if composition {
                    gpu.step_composition(&uniforms, &self.audio_uniforms, scope, probe, self.optical_config)
                } else {
                    gpu.step(&uniforms, &self.audio_uniforms, scope, probe, self.optical_config)
                }
            }
            Backend::Software {
                surface,
                preview_tex,
            } => {
                let surf_w = surface.width;
                let surf_h = surface.height;
                let uniforms = self.scenes.apply(cv, morph.uniforms_from_cv(cv, frame, surf_w as u32, surf_h as u32, word));
                let word = (word.is_some() || leviathan_gpu::visual_control::has_byte_overlay(&cv.controls)
                    || morph.affects(10) || self.scenes.has_byte(cv)).then_some(uniforms.byte_mask as u8);
                let rgba = surface.step_with_bus(&uniforms, word);
                if let Some(probe) = probe {
                    let grid = crate::shader_bus::luma_grid_from_rgba(&rgba, surf_w, surf_h);
                    self.sampled = Some(probe.request);
                    self.probe_result = Some(probe.luma_reply_from_grid(&grid, surf_w as u32, surf_h as u32));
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
        }
    }

    pub fn take_probe_result(&mut self) -> Option<crate::shader_bus::LumaReply> {
        self.probe_result.take()
    }

    pub fn set_optical_scan(&mut self, config: Option<OpticalScanConfig>) {
        if config.is_none() {
            self.optical_result = None;
            self.latest_optical = None;
        }
        self.optical_config = config;
    }

    /// Settings used for the most recently presented scanner frame/guide.
    pub fn optical_scan_config(&self) -> Option<OpticalScanConfig> { self.optical_config }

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
                if let Some(graph) = &mut gpu.graph {
                    graph.clear(&gpu.render_state);
                }
                gpu.spectra.clear();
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
    fn luma_grid_wgsl_validates() {
        let module = wgpu::naga::front::wgsl::parse_str(LUMA_GRID_WGSL).expect("WGSL parse failed");
        let mut validator = wgpu::naga::valid::Validator::new(
            wgpu::naga::valid::ValidationFlags::all(),
            wgpu::naga::valid::Capabilities::empty(),
        );
        validator.validate(&module).expect("WGSL validation failed");
    }

    fn composition_viewport() -> FeedbackViewport {
        FeedbackViewport::from_backend(Backend::Software {
            surface: FeedbackSurface::new(32, 18), preview_tex: None,
        }, "CPU composition test".to_string())
    }

    fn pixels(viewport: &FeedbackViewport) -> Vec<u8> {
        match &viewport.backend {
            Backend::Software { surface, .. } => surface.pixels().to_vec(),
            Backend::Hardware(_) => unreachable!(),
        }
    }

    fn composition_input(position: u64) -> CvFrame {
        use leviathan_core::control::{ControlAction, ControlTarget, ControlValue};
        let mut cv = CvFrame {
            sample_position: position, run_v: 10.0, beat: position as f64 / 24_000.0,
            feedback_v: 8.9, z_v: 2.0, roll_v: 0.3, ..CvFrame::default()
        };
        cv.gate_v[0] = if position % 10_000 < 20 { 10.0 } else { 0.0 };
        cv.controls.values[0] = ControlValue {
            target: ControlTarget::Visual { parameter: 1 }, base_mix: 0.25,
            offset: position as f32 / 192_000.0,
            action: if position == 12_345 { ControlAction::Reset } else { ControlAction::None },
        };
        cv
    }

    fn scope_at(position: u64) -> AudioScopeSnapshot {
        let mut scope = AudioScopeSnapshot::default();
        scope.wave_l[0] = (position / 800) as u8;
        scope.bands[0] = position as f32 / 96_000.0;
        scope
    }

    #[test]
    fn composition_survives_presentation_stalls_with_identical_feedback_history() {
        let ctx = egui::Context::default();
        let (mut live_producer, mut live_stream) = crate::visual_timeline::channel();
        let (mut stalled_producer, mut stalled_stream) = crate::visual_timeline::channel();
        let mut live = composition_viewport();
        let mut stalled = composition_viewport();
        for position in 0..96_000 {
            let cv = composition_input(position);
            live_producer.observe(RunMode::Composition, 1, position, 48_000, cv, || scope_at(position));
            stalled_producer.observe(RunMode::Composition, 1, position, 48_000, cv, || scope_at(position));
            if position % 800 == 0 {
                live.render_with_timeline(&ctx, position as f64 / 48_000.0, &cv, &scope_at(position), None,
                    RunMode::Composition, &mut live_stream);
            }
        }
        assert_eq!(stalled_stream.pending(), 120);
        // Catch up using the same wall time for every presentation. Only audio
        // timestamps determine the simulation, and each update remains bounded.
        while stalled_stream.pending() > 0 {
            let before = stalled.frame_index;
            stalled.render_with_timeline(&ctx, 80.0, &CvFrame::default(), &AudioScopeSnapshot::default(), None,
                RunMode::Composition, &mut stalled_stream);
            assert!(stalled.frame_index - before <= MAX_TICKS_PER_PRESENTATION as u32);
        }
        assert_eq!(live.frame_index, 120);
        assert_eq!(stalled.frame_index, live.frame_index);
        assert_eq!(stalled.latest_scope, live.latest_scope);
        assert_eq!(pixels(&stalled), pixels(&live));
        assert!(stalled.timeline_status().is_none());
    }

    #[test]
    fn composition_retains_changing_morph_analysis_and_optical_inputs_during_stalls() {
        use leviathan_core::control::ControlTarget;
        use leviathan_core::morph::{MorphBank, MorphEntry};
        use leviathan_gpu::optical::OpticalScanMode;
        use crate::visual_timeline::VisualInputs;

        fn inputs(position: u64) -> VisualInputs {
            let tick = position / 800;
            let amount = (tick % 11) as f32 / 10.0;
            let mut bank = MorphBank { active_a: 0, active_b: 1, ..Default::default() };
            for (slot, (parameter, a, b)) in [(1, 0.08, 0.92), (2, -0.6, 0.4), (3, 0.82, 0.6),
                (10, (tick % 32) as f32, 255.0 - (tick % 64) as f32)].into_iter().enumerate()
            {
                bank.snapshots[0].entries[slot] = MorphEntry {
                    target: ControlTarget::Visual { parameter }, value: a, depth: 0.7,
                };
                bank.snapshots[1].entries[slot] = MorphEntry {
                    target: ControlTarget::Visual { parameter }, value: b, depth: 0.9,
                };
            }
            VisualInputs {
                scope: scope_at(position),
                morph: VisualMorphState::capture(&bank, amount),
                audio: AudioUniforms::from_analysis(amount, 0.5 * amount, 1.0 - amount,
                    0.25, (tick % 3 == 0) as u8 as f32, true),
                optical: Some(OpticalScanConfig {
                    mode: OpticalScanMode::Hybrid, slit_x: 0.2 + 0.6 * amount,
                    slit_spread: 0.1 + 0.1 * amount, threshold: 0.2 + 0.3 * amount,
                }),
            }
        }

        let ctx = egui::Context::default();
        let (mut live_producer, mut live_stream) = crate::visual_timeline::channel();
        let (mut delayed_producer, mut delayed_stream) = crate::visual_timeline::channel();
        let mut live = composition_viewport();
        let mut delayed = composition_viewport();
        let mut reference = Vec::new();
        for position in 0..48_000 {
            let cv = composition_input(position);
            live_producer.observe(RunMode::Composition, 1, position, 48_000, cv, || inputs(position));
            delayed_producer.observe(RunMode::Composition, 1, position, 48_000, cv, || inputs(position));
            if position % 800 == 0 {
                live.render_with_timeline(&ctx, position as f64 / 48_000.0, &cv, &scope_at(position), None,
                    RunMode::Composition, &mut live_stream);
                reference.push((pixels(&live), live.audio_uniforms, live.optical_scan_config(),
                    *live.latest_optical_scan().unwrap()));
            }
        }
        assert_eq!(delayed_stream.pending(), 60);
        // The current UI inputs deliberately disagree with every retained tick.
        // Catch-up must consume the audio-owned state, even after a bank edit.
        let poison = MorphBank::default();
        while delayed_stream.pending() > 0 {
            delayed.set_visual_morph(&poison, 1.0);
            delayed.set_audio_uniforms(AudioUniforms::default());
            delayed.set_optical_scan(None);
            delayed.render_with_timeline(&ctx, 80.0, &CvFrame::default(), &AudioScopeSnapshot::default(), None,
                RunMode::Composition, &mut delayed_stream);
            let (image, analysis, optical, scan) = &reference[delayed.frame_index as usize - 1];
            assert_eq!(&pixels(&delayed), image);
            assert_eq!(&delayed.audio_uniforms, analysis);
            assert_eq!(&delayed.optical_scan_config(), optical);
            let actual = delayed.latest_optical_scan().unwrap();
            assert_eq!(actual.left, scan.left);
            assert_eq!(actual.right, scan.right);
            assert_eq!(actual.energy, scan.energy);
            assert_eq!(actual.overlay_xy, scan.overlay_xy);
        }
        assert!(reference.windows(2).any(|pair| pair[0].0 != pair[1].0));
        assert_eq!(delayed.frame_index, live.frame_index);
        assert!(delayed.timeline_status().unwrap().contains("readback arrival"));
    }

    #[test]
    fn composition_pause_preserves_image_and_explicit_restart_repeats_inputs() {
        let ctx = egui::Context::default();
        let (mut producer, mut stream) = crate::visual_timeline::channel();
        let mut viewport = composition_viewport();
        let mut reference = None;
        for epoch in 1..=2 {
            let paused = CvFrame::default();
            producer.observe(RunMode::Composition, epoch, 0, 48_000, paused, AudioScopeSnapshot::default);
            viewport.render_with_timeline(&ctx, 0.0, &paused, &AudioScopeSnapshot::default(), None,
                RunMode::Composition, &mut stream);
            assert_eq!(viewport.frame_index, 0);
            assert!(pixels(&viewport).iter().all(|&v| v == 0));
            for position in 0..16_000 {
                producer.observe(RunMode::Composition, epoch, position, 48_000,
                    composition_input(position), || scope_at(position));
            }
            while stream.pending() > 0 {
                viewport.render_with_timeline(&ctx, 1.0, &paused, &AudioScopeSnapshot::default(), None,
                    RunMode::Composition, &mut stream);
            }
            let image = pixels(&viewport);
            if let Some(reference) = &reference { assert_eq!(&image, reference); }
            else { reference = Some(image.clone()); }
            let before = viewport.frame_index;
            for now in [2.0, 10.0, 1000.0] {
                viewport.render_with_timeline(&ctx, now, &paused, &AudioScopeSnapshot::default(), None,
                    RunMode::Composition, &mut stream);
                assert!(viewport.preview.unwrap().0 > now, "paused presentation must not request a busy repaint loop");
            }
            assert_eq!(viewport.frame_index, before);
            assert_eq!(pixels(&viewport), image);
        }
    }

    #[test]
    fn composition_overflow_is_visible_and_requires_a_transport_epoch_restart() {
        let ctx = egui::Context::default();
        let (mut producer, mut stream) = crate::visual_timeline::channel();
        let mut viewport = composition_viewport();
        for position in 0..=(QUEUE_CAPACITY as u64 * 800) {
            producer.observe(RunMode::Composition, 1, position, 48_000,
                composition_input(position), AudioScopeSnapshot::default);
        }
        viewport.render_with_timeline(&ctx, 10.0, &CvFrame::default(), &AudioScopeSnapshot::default(), None,
            RunMode::Composition, &mut stream);
        assert_eq!(viewport.frame_index, 0);
        assert!(viewport.timeline_status().unwrap().contains("Reset transport"));
        assert_eq!(stream.pending(), 0);
        producer.observe(RunMode::Composition, 2, 0, 48_000, composition_input(0), AudioScopeSnapshot::default);
        viewport.render_with_timeline(&ctx, 11.0, &CvFrame::default(), &AudioScopeSnapshot::default(), None,
            RunMode::Composition, &mut stream);
        assert!(viewport.timeline_status().is_none());
        assert_eq!(viewport.frame_index, 1);
    }

    #[test]
    fn composition_keeps_live_probe_routing_and_discloses_arrival_timing() {
        let ctx = egui::Context::default();
        let (mut producer, mut stream) = crate::visual_timeline::channel();
        let mut viewport = composition_viewport();
        let probe = crate::shader_bus::Probe {
            request: crate::shader_bus::Request { epoch: 1, pulse: 0, word: 255, centre: [32768, 32768] },
            rotation: 0,
        };
        producer.observe(RunMode::Composition, 1, 0, 48_000, composition_input(0), AudioScopeSnapshot::default);
        viewport.render_with_timeline(&ctx, 1.0, &CvFrame::default(), &AudioScopeSnapshot::default(), Some(probe),
            RunMode::Composition, &mut stream);
        assert_eq!(viewport.take_probe_result().unwrap().request, probe.request);
        assert!(viewport.timeline_status().unwrap().contains("readback arrival"));
        viewport.render_with_timeline(&ctx, 10.0, &CvFrame::default(), &AudioScopeSnapshot::default(), Some(probe),
            RunMode::Composition, &mut stream);
        assert!(viewport.take_probe_result().is_none());
        assert_eq!(viewport.frame_index, 1);
    }

    #[test]
    fn scheduled_visual_reset_clears_history_without_removing_scalar_overlays() {
        use leviathan_core::control::{ControlAction, ControlTarget, ControlValue};
        let ctx = egui::Context::default();
        let (mut producer, mut stream) = crate::visual_timeline::channel();
        let (mut fresh_producer, mut fresh_stream) = crate::visual_timeline::channel();
        let mut viewport = composition_viewport();
        let mut fresh = composition_viewport();
        let mut cv = composition_input(0);
        cv.controls.values[0] = ControlValue { target: ControlTarget::Visual { parameter: 1 },
            base_mix: 0.0, offset: 0.9, ..ControlValue::default() };
        producer.observe(RunMode::Composition, 1, 0, 48_000, cv, AudioScopeSnapshot::default);
        viewport.render_with_timeline(&ctx, 0.0, &cv, &AudioScopeSnapshot::default(), None,
            RunMode::Composition, &mut stream);
        assert!(pixels(&viewport).iter().any(|&value| value != 0));
        for position in 1..=800 {
            cv.sample_position = position;
            cv.controls.values[1] = if position == 123 {
                ControlValue { target: ControlTarget::Visual { parameter: 0 },
                    action: ControlAction::Reset, ..ControlValue::default() }
            } else { ControlValue::default() };
            producer.observe(RunMode::Composition, 1, position, 48_000, cv, AudioScopeSnapshot::default);
        }
        fresh_producer.observe(RunMode::Composition, 1, 800, 48_000, cv, AudioScopeSnapshot::default);
        viewport.render_with_timeline(&ctx, 1.0, &cv, &AudioScopeSnapshot::default(), None,
            RunMode::Composition, &mut stream);
        fresh.render_with_timeline(&ctx, 1.0, &cv, &AudioScopeSnapshot::default(), None,
            RunMode::Composition, &mut fresh_stream);
        assert_eq!(viewport.frame_index, 2);
        assert_eq!(VisualUniforms::from_cv(&cv, 1, 32, 18).z_norm, 0.9);
        assert_eq!(pixels(&viewport), pixels(&fresh));
    }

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
                centre: [32768, 32768],
            },
            rotation: 0,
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
        assert_ne!(sampled.threshold_word(96), with_input.threshold_word(96));

        viewport.render_frame(&ctx, 3.0 * FRAME_PERIOD, &cv, &scope, Some(probe(3, 0)));
        assert_eq!(viewport.take_probe_result().unwrap().threshold_word(96), sampled.threshold_word(96));
    }

    fn software_byte_pixels(cv: &CvFrame, word: Option<u8>) -> Vec<u8> {
        use crate::shader_bus::{Probe, Request};

        let mut viewport = FeedbackViewport::new_software();
        let probe = word.map(|word| Probe {
            request: Request { epoch: 1, pulse: 0, word, centre: [32768, 32768] },
            rotation: 0,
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
    fn software_byte_morph_applies_after_score_and_live_probe_word() {
        use leviathan_core::control::{ControlTarget, ControlValue};
        use leviathan_core::morph::{MorphBank, MorphEntry};
        let mut bank = MorphBank { active_a: 0, active_b: 1, ..Default::default() };
        bank.snapshots[0].entries[0] = MorphEntry {
            target: ControlTarget::Visual { parameter: 10 }, value: 255.0, depth: 1.0,
        };
        let mut cv = CvFrame::default();
        cv.controls.values[0] = ControlValue {
            target: ControlTarget::Visual { parameter: 10 }, base_mix: 0.0, offset: 0.0,
            ..Default::default()
        };
        for probe_word in [None, Some(0)] {
            let mut viewport = FeedbackViewport::new_software();
            viewport.set_visual_morph(&bank, 0.0);
            let probe = probe_word.map(|word| crate::shader_bus::Probe {
                request: crate::shader_bus::Request { epoch: 1, pulse: 0, word, centre: [32768, 32768] }, rotation: 0,
            });
            viewport.render_frame(&egui::Context::default(), 0.0, &cv, &AudioScopeSnapshot::default(), probe);
            assert_eq!(pixels(&viewport), software_byte_pixels(&CvFrame::default(), Some(255)),
                "morph wins over the score's zero and the probe's zero");
        }
    }

    #[test]
    fn software_byte_morph_quantizes_after_score_in_free_and_composition() {
        use leviathan_core::control::{ControlTarget, ControlValue};
        use leviathan_core::morph::{MorphBank, MorphEntry};
        let mut bank = MorphBank { active_a: 0, active_b: 1, ..Default::default() };
        bank.snapshots[1].entries[0] = MorphEntry {
            target: ControlTarget::Visual { parameter: 10 }, value: 0.0, depth: 1.0,
        };
        let mut cv = CvFrame { run_v: 10.0, ..Default::default() };
        cv.controls.values[0] = ControlValue {
            target: ControlTarget::Visual { parameter: 10 }, base_mix: 0.0, offset: 0.6,
            ..Default::default()
        };
        let expected = software_byte_pixels(&CvFrame::default(), Some(0));
        assert_ne!(expected, software_byte_pixels(&CvFrame::default(), Some(1)),
            "the regression must distinguish the prematurely rounded byte");
        for composition in [false, true] {
            for word in [None, Some(0), Some(1)] {
                let ctx = egui::Context::default();
                let mut viewport = FeedbackViewport::new_software();
                let probe = word.map(|word| crate::shader_bus::Probe {
                    request: crate::shader_bus::Request { epoch: 1, pulse: 0, word, centre: [32768, 32768] },
                    rotation: 0,
                });
                if composition {
                    let (mut producer, mut stream) = crate::visual_timeline::channel();
                    producer.observe(RunMode::Composition, 1, 0, 48_000, cv,
                        || crate::visual_timeline::VisualInputs {
                            morph: VisualMorphState::capture(&bank, 0.5), ..Default::default()
                        });
                    viewport.render_with_timeline(&ctx, 1.0, &CvFrame::default(),
                        &AudioScopeSnapshot::default(), probe, RunMode::Composition, &mut stream);
                } else {
                    viewport.set_visual_morph(&bank, 0.5);
                    viewport.render_frame(&ctx, 0.0, &cv, &AudioScopeSnapshot::default(), probe);
                }
                assert_eq!(pixels(&viewport), expected, "composition={composition}, word={word:?}");
            }
        }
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

    pub(super) fn headless_render_state() -> egui_wgpu::RenderState {
        super::movie::headless().unwrap()
    }

    #[test]
    fn built_in_scenes_meet_the_custom_shader_contract() {
        for source in [SHIELD_WGSL, include_str!("gpu_view/prism.wgsl")] {
            leviathan_gpu::validate_wgsl_contract(source).unwrap();
        }
    }

    /// Lights quadrant bits from the shield block, so a wrong offset or size reads dark.
    #[test]
    #[ignore = "requires a wgpu adapter"]
    fn wgpu_shield_block_follows_prism_and_the_scene_draws_it() {
        use crate::shader_bus::{Probe, Request};
        let rs = headless_render_state();
        let mut gpu = GpuPingPong::new(&rs, 640, 360);
        let scope = AudioScopeSnapshot {
            prism: [[7.0; 4]; 7], shield: [0x1234, 57, 5, 0.5_f32.to_bits()], ..Default::default()
        };
        let uniforms = VisualUniforms { width: 640.0, height: 360.0, ..Default::default() };
        let mut word = |source: &str, scope: &AudioScopeSnapshot, pulse| {
            gpu.replace_shader(source).unwrap();
            let request = Request { epoch: 1, pulse, word: 0, centre: [32768, 32768] };
            gpu.step(&uniforms, &AudioUniforms::default(), scope, Some(Probe { request, rotation: 0 }), None);
            let _ = rs.device.poll(wgpu::Maintain::Wait);
            gpu.readback.as_mut().unwrap().poll(&rs.device).unwrap()
        };
        let start = SHIELD_WGSL.find("@fragment").unwrap();
        let check = format!("{}@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {{
            let right = all(audio.shield == vec4u(0x1234u, 57u, 5u, 0x3f000000u)) && audio.prism[6].w == 7.0;
            return vec4f(vec3f(select(0.0, 1.0, right)), 1.0);
        }}", &SHIELD_WGSL[..start]);
        assert_eq!(word(&check, &scope, 1).threshold_word(128), 0xFF);
        // The drawn scene must change when the chart does.
        let judge = word(SHIELD_WGSL, &scope, 2);
        let sand = word(SHIELD_WGSL, &AudioScopeSnapshot::default(), 3);
        assert_ne!(judge.wedges, sand.wedges);
    }

    #[test]
    #[ignore = "requires a wgpu adapter"]
    fn wgpu_shader_probe_reads_rendered_texels_in_bit_order() {
        use crate::shader_bus::{Probe, Request};

        let rs = headless_render_state();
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
                centre: [32768, 32768],
            },
            rotation: 13,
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
        assert_eq!(first.threshold_word(128), 0xc3);

        let dark = Probe {
            request: Request {
                pulse: 9,
                word: 0,
                centre: [32768, 32768],
                ..probe.request
            },
            rotation: 13,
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
        assert_eq!(second.threshold_word(128), 0);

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
                request: Request { pulse: 10 + index as u64, centre: [32768, 32768], ..probe.request },
                rotation: 13,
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
            let reply = gpu.readback.as_mut().unwrap().poll(&rs.device).unwrap();
            assert_eq!(reply.threshold_word(160), word);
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
        assert_eq!(gpu.readback.as_mut().unwrap().poll(&rs.device).unwrap().threshold_word(160), 0);
        drop(gpu);
        for id in &ids { assert!(rs.renderer.read().texture(id).is_none(), "native binding leaked after drop"); }
    }

    #[test]
    #[ignore = "requires a wgpu adapter"]
    fn gpu_luma_grid_matches_cpu_grid() {
        use crate::shader_bus::{luma_grid_from_rgba, Probe, Request, LUMA_GRID_W, LUMA_GRID_H};

        let rs = headless_render_state();
        // Texture: 256 x 144, so cells are 8 x 8 px.
        let width = 256u32;
        let height = 144u32;
        let mut gpu = GpuPingPong::new(&rs, width, height);

        // Source shader: bright where p.x < 128.0 && p.y < 72.0, the top-left quadrant only.
        // Uses @builtin(position) in pixels.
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
                let bright = select(0.0, 1.0, p.x < 128.0 && p.y < 72.0);
                return vec4<f32>(bright, bright, bright, 1.0);
            }
        "#).unwrap();

        let uniforms = VisualUniforms {
            width: width as f32,
            height: height as f32,
            ..Default::default()
        };

        // Create a probe and render with it
        let probe = Probe {
            request: Request {
                epoch: 1,
                pulse: 0,
                word: 0,
                centre: [32768, 32768],
            },
            rotation: 0,
        };

        let _id = gpu.step(
            &uniforms,
            &AudioUniforms::default(),
            &AudioScopeSnapshot::default(),
            Some(probe),
            None,
        );

        // Step 2: poll and get the grid
        let _ = rs.device.poll(wgpu::Maintain::Wait);
        let (gpu_probe, gpu_w, gpu_h, gpu_grid) = gpu.readback.as_mut().unwrap().poll_grid(&rs.device).unwrap();

        // Step 3: Build the CPU rgba with the same rule and run luma_grid_from_rgba
        let mut cpu_rgba = vec![0u8; (width * height * 4) as usize];
        for y in 0..height {
            for x in 0..width {
                let offset = ((y * width + x) * 4) as usize;
                // Top-left quadrant (x < 128 && y < 72) is white
                if x < 128 && y < 72 {
                    cpu_rgba[offset] = 255;
                    cpu_rgba[offset + 1] = 255;
                    cpu_rgba[offset + 2] = 255;
                    cpu_rgba[offset + 3] = 255;
                } else {
                    cpu_rgba[offset] = 0;
                    cpu_rgba[offset + 1] = 0;
                    cpu_rgba[offset + 2] = 0;
                    cpu_rgba[offset + 3] = 255;
                }
            }
        }

        let cpu_grid = luma_grid_from_rgba(&cpu_rgba, width as usize, height as usize);

        // Assertions:
        // every cell |gpu - cpu| <= 0.02
        for i in 0..(LUMA_GRID_W * LUMA_GRID_H) {
            let diff = (gpu_grid[i] - cpu_grid[i]).abs();
            assert!(diff <= 0.02, "cell {}: gpu={}, cpu={}, diff={}", i, gpu_grid[i], cpu_grid[i], diff);
        }

        // explicitly gpu[0] > 0.98 (top-left) and gpu[17 * 32] < 0.02 (bottom-left), so a vertical flip fails loudly
        assert!(gpu_grid[0] > 0.98, "top-left cell should be > 0.98: {}", gpu_grid[0]);
        assert!(gpu_grid[17 * LUMA_GRID_W] < 0.02, "bottom-left cell should be < 0.02: {}", gpu_grid[17 * LUMA_GRID_W]);

        // the reply word equals probe.luma_reply_from_grid(&cpu_grid, width, height).threshold_word(112)
        let expected_reply = gpu_probe.luma_reply_from_grid(&cpu_grid, width, height);
        let gpu_reply = gpu_probe.luma_reply_from_grid(&gpu_grid, gpu_w, gpu_h);
        assert_eq!(expected_reply.threshold_word(112), gpu_reply.threshold_word(112));
    }

    #[test]
    #[ignore = "requires a wgpu adapter"]
    fn gpu_luma_grid_averages_one_in_five_grating() {
        use crate::shader_bus::{Probe, Request};

        let rs = headless_render_state();
        let mut gpu = GpuPingPong::new(&rs, GPU_WIDTH, GPU_HEIGHT);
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
                let bright = select(0.0, 1.0, u32(p.x) % 5u == 2u);
                return vec4<f32>(bright, bright, bright, 1.0);
            }
        "#).unwrap();
        let uniforms = VisualUniforms {
            width: GPU_WIDTH as f32,
            height: GPU_HEIGHT as f32,
            ..Default::default()
        };
        let probe = Probe {
            request: Request { epoch: 1, pulse: 0, word: 0, centre: [32768, 32768] },
            rotation: 0,
        };
        gpu.step(
            &uniforms,
            &AudioUniforms::default(),
            &AudioScopeSnapshot::default(),
            Some(probe),
            None,
        );

        let _ = rs.device.poll(wgpu::Maintain::Wait);
        let (probe, width, height, grid) =
            gpu.readback.as_mut().unwrap().poll_grid(&rs.device).unwrap();
        assert!(grid.iter().all(|&luma| (luma - 0.20).abs() < 1e-6));
        assert_eq!(probe.luma_reply_from_grid(&grid, width, height).threshold_word(112), 0x00);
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
