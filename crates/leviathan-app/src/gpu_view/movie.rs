use super::*;
pub(super) fn headless() -> Result<egui_wgpu::RenderState, String> {
    fn wait<F: Future>(future: F) -> Result<F::Output, String> {
        let mut future = std::pin::pin!(future);
        let waker = Waker::from(Arc::new(NoopWake));
        let mut context = Context::from_waker(&waker);
        for _ in 0..500 {
            if let Poll::Ready(output) = future.as_mut().poll(&mut context) {
                return Ok(output);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Err("wgpu setup timed out".into())
    }

    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::from_env_or_default());
    let adapter = wait(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))?
        .ok_or("No headless wgpu adapter available")?;
    let (device, queue) = wait(adapter.request_device(&wgpu::DeviceDescriptor::default(), None))?
        .map_err(|e| e.to_string())?;
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let renderer = egui_wgpu::Renderer::new(&device, format, None, 1, false);
    Ok(egui_wgpu::RenderState {
        adapter,
        available_adapters: Vec::new(),
        device,
        queue,
        target_format: format,
        renderer: Arc::new(egui::mutex::RwLock::new(renderer)),
    })
}

#[cfg(not(target_os = "android"))]
pub(crate) use desktop::Movie;
#[cfg(not(target_os = "android"))]
mod desktop {
    use super::*;
    use crate::{
        project::Project,
        visual_timeline::{self, VisualInputs, VisualProducer, TICKS_PER_SECOND},
    };
    use leviathan_dsp::{AudioAnalysis, AudioAnalyzer};
    use leviathan_gpu::AudioScopeTap;
    use std::{
        io::{self, Write},
        process::{Child, Command, Stdio},
    };

    use crate::export::StagingDirectory;
    pub(crate) struct Movie {
        viewport: FeedbackViewport,
        tx: VisualProducer,
        rx: VisualConsumer,
        scope: AudioScopeTap,
        spectrum: crate::spectrum_tap::SpectrumTap,
        analyzer: AudioAnalyzer,
        analysis: AudioAnalysis,
        block: [[f32; 2]; 128],
        reactive: bool,
        rate: u32,
        frames: u64,
        encoder: Child,
        stage: StagingDirectory,
    }

    impl Drop for Movie {
        fn drop(&mut self) {
            drop(self.encoder.stdin.take());
            let _ = self.encoder.kill();
            let _ = self.encoder.wait();
        }
    }

    impl Movie {
        pub(crate) fn new(project: &Project, rate: u32, path: &Path) -> io::Result<Self> {
            if path.try_exists()? {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "Choose a new MP4 filename",
                ));
            }
            let stage = StagingDirectory::new(path)?;
            let rs = headless().map_err(io::Error::other)?;
            let gpu = GpuPingPong::new(&rs, GPU_WIDTH, GPU_HEIGHT);
            let mut viewport =
                FeedbackViewport::from_backend(Backend::Hardware(Box::new(gpu)), String::new());
            if let Some(cs) = &project.custom_shader {
                viewport
                    .apply_custom_shader_source(cs.name.clone(), cs.wgsl.clone(), None)
                    .map_err(io::Error::other)?;
            }
            viewport.scenes = project.instruments.scenes.curves();
            let mut graph = project.instruments.visual_graph.clone();
            viewport.graph_dirty = true;
            viewport.sync_graph(&mut graph);
            if let Some(e) = viewport.graph_error.take() {
                return Err(io::Error::other(e));
            }
            // Every picture is decoded before tick zero, and a missing file stops the render.
            viewport.wait_for_media().map_err(io::Error::other)?;
            let Backend::Hardware(gpu) = &viewport.backend else {
                unreachable!()
            };
            let (tx, rx) = visual_timeline::channel();
            let encoder = Command::new("ffmpeg")
                .args([
                    "-nostdin",
                    "-v",
                    "error",
                    "-f",
                    "rawvideo",
                    "-pixel_format",
                    "rgba",
                    "-video_size",
                    &format!("{}x{}", gpu.width, gpu.height),
                    "-framerate",
                    &TICKS_PER_SECOND.to_string(),
                    "-i",
                    "pipe:0",
                    "-an",
                    "-vf",
                    "pad=ceil(iw/2)*2:ceil(ih/2)*2",
                    "-c:v",
                    "libx264",
                    "-threads",
                    "2",
                    "-preset",
                    "veryfast",
                    "-crf",
                    "16",
                    "-pix_fmt",
                    "yuv420p",
                ])
                .arg(stage.path.join("picture.mp4"))
                .stdin(Stdio::piped())
                .spawn()
                .map_err(|e| {
                    io::Error::other(format!(
                        "Cannot start FFmpeg (requires libx264 and AAC): {e}"
                    ))
                })?;
            Ok(Self {
                viewport,
                tx,
                rx,
                scope: AudioScopeTap::new(rate as f32),
                spectrum: crate::spectrum_tap::SpectrumTap::new(rate as f32),
                analyzer: Default::default(),
                analysis: Default::default(),
                block: [[0.; 2]; 128],
                reactive: project.instruments.audio_reactive,
                rate,
                frames: 0,
                encoder,
                stage,
            })
        }

        pub(crate) fn sample(
            &mut self,
            frame: u32,
            mut cv: CvFrame,
            master: [f32; 2],
            rack: &leviathan_dsp::SynthRack,
            patch: Option<&crate::patch_host::PatchHostBox>,
            bank: &leviathan_core::morph_compiled::CompiledMorph,
            m: f32,
            word: Option<u8>,
        ) -> io::Result<()> {
            self.scope.push_stereo(master[0], master[1]);
            self.spectrum.push_stereo(master[0], master[1]);
            if self.reactive {
                let i = frame as usize % self.block.len();
                self.block[i] = master;
                if i + 1 == self.block.len() {
                    self.analysis = self.analyzer.process(&self.block, self.rate as f32);
                }
            }
            // Continue the presentation clock through the release tail, even with the sequencer stopped.
            cv.run_v = 5.;
            cv.sample_position = u64::from(frame);
            self.tx.observe(
                RunMode::Composition,
                1,
                cv.sample_position,
                self.rate,
                cv,
                || VisualInputs {
                    scope: {
                        let mut scope = crate::patch_host::PatchHostBox::visual_scope(patch, self.scope.with_prism(rack.prism_snapshot()));
                        self.spectrum.write(&mut scope);
                        scope
                    },
                    morph: VisualMorphState::capture(bank, m),
                    audio: AudioUniforms::from_analysis(
                        self.analysis.level,
                        self.analysis.low,
                        self.analysis.mid,
                        self.analysis.high,
                        self.analysis.onset,
                        self.reactive,
                    ),
                    optical: None,
                },
            );
            if let Some(s) = self.rx.pop() {
                if s.tick != self.frames {
                    return Err(io::Error::other("Discontinuous visual clock"));
                }
                if s.reset {
                    self.viewport.clear_feedback();
                }
                let Backend::Hardware(gpu) = &mut self.viewport.backend else {
                    unreachable!()
                };
                let uniforms =
                    s.morph
                        .uniforms_from_cv(&s.cv, s.tick as u32, gpu.width, gpu.height, word);
                let uniforms = self.viewport.scenes.apply(&s.cv, uniforms);
                // Reuse the full-frame staging copy. Consume it synchronously before reusing the buffer.
                gpu.step(
                    &uniforms,
                    &s.audio,
                    &s.scope,
                    None,
                    Some(Default::default()),
                );
                let _ = gpu.render_state.device.poll(wgpu::Maintain::Wait);
                let read = gpu.optical_readback.as_mut().unwrap();
                read.pending
                    .take()
                    .ok_or_else(|| io::Error::other("Missing video readback"))?
                    .1
                    .recv()
                    .map_err(io::Error::other)?
                    .map_err(io::Error::other)?;
                let bytes = read.buffer.slice(..).get_mapped_range();
                let stdin = self.encoder.stdin.as_mut().unwrap();
                let result = bytes
                    .chunks_exact(read.bytes_per_row as usize)
                    .take(gpu.height as usize)
                    .try_for_each(|row| stdin.write_all(&row[..gpu.width as usize * 4]));
                drop(bytes);
                read.buffer.unmap();
                result.map_err(|e| {
                    io::Error::other(format!(
                        "FFmpeg video pipe failed (check libx264 support): {e}"
                    ))
                })?;
                self.frames += 1;
            }
            Ok(())
        }

        pub(crate) fn finish(mut self, path: &Path, samples: u32, wav: &Path) -> io::Result<()> {
            if self.frames != (u64::from(samples - 1) * TICKS_PER_SECOND / u64::from(self.rate)) + 1
            {
                return Err(io::Error::other("Incomplete video"));
            }
            drop(self.encoder.stdin.take());
            if !self.encoder.wait()?.success() {
                return Err(io::Error::other("FFmpeg video encode failed"));
            }
            let output = self.stage.path.join("movie.mp4");
            let status = Command::new("ffmpeg")
                .args(["-nostdin", "-v", "error", "-i"])
                .arg(self.stage.path.join("picture.mp4"))
                .arg("-i")
                .arg(wav)
                .args([
                    "-c:v",
                    "copy",
                    "-c:a",
                    "aac",
                    "-b:a",
                    "256k",
                    "-movflags",
                    "+faststart",
                ])
                .arg(&output)
                .status()?;
            if !status.success() {
                return Err(io::Error::other("FFmpeg AAC mux failed"));
            }
            fs::hard_link(output, path)
        }
    }
}
