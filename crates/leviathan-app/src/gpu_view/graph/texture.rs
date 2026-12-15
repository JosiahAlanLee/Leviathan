//! One stage per bus. Simulations integrate their own previous state.
//! Stateless filters read the routed image and preserve its alpha.
use super::*;
use leviathan_gpu::texture as shaders;
use process::Control;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Kind {
    GrayScott,
    Life,
    Brain,
    Blur,
    Sharpen,
    Sobel,
    Emboss,
    Dilate,
    Erode,
    Normals,
    Refraction,
    Bloom,
    ChromaSplit,
    PixelSort,
    Bleed,
    Ringing,
    Tape,
    Crt,
}
use Kind::*;
pub(super) const ALL: [Kind; 18] = [
    GrayScott,
    Life,
    Brain,
    Blur,
    Sharpen,
    Sobel,
    Emboss,
    Dilate,
    Erode,
    Normals,
    Refraction,
    Bloom,
    ChromaSplit,
    PixelSort,
    Bleed,
    Ringing,
    Tape,
    Crt,
];

impl Kind {
    pub(super) fn simulation(self) -> bool {
        matches!(self, GrayScott | Life | Brain)
    }
    pub(super) fn label(self) -> &'static str {
        match self {
            GrayScott => "Gray–Scott",
            Life => "Life",
            Brain => "Brian’s Brain",
            Blur => "Blur",
            Sharpen => "Sharpen",
            Sobel => "Sobel edges",
            Emboss => "Emboss",
            Dilate => "Dilate",
            Erode => "Erode",
            Normals => "Normal map",
            Refraction => "Refraction",
            Bloom => "Bloom",
            ChromaSplit => "RGB split",
            PixelSort => "Pixel sort",
            Bleed => "Chroma bleed",
            Ringing => "Ringing",
            Tape => "Tape",
            Crt => "CRT",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Params {
    seed: u16,
    from_input: bool,
    injection: u8,
    feed: u16,
    kill: u16,
    radius: u8,
    threshold: u8,
    span: u8,
    vertical: bool,
    descending: bool,
    mix: u8,
    control: Control,
}
impl Default for Params {
    fn default() -> Self {
        Self {
            seed: 57,
            from_input: false,
            injection: 0,
            feed: 360,
            kill: 620,
            radius: 2,
            threshold: 35,
            span: 16,
            vertical: false,
            descending: false,
            mix: 100,
            control: Control::Constant,
        }
    }
}
pub(super) fn defaults(params: &[Params; BUSES]) -> bool {
    *params == [Params::default(); BUSES]
}

impl Params {
    pub(super) fn validate(self) -> Result<(), String> {
        if self.injection > 100
            || self.feed > 1000
            || self.kill > 1000
            || !(1..=16).contains(&self.radius)
            || self.threshold > 100
            || !(2..=16).contains(&self.span)
            || self.mix > 100
        {
            return Err("Invalid texture or simulation parameters".into());
        }
        Ok(())
    }

    pub(super) fn edit(&mut self, ui: &mut egui::Ui, kind: Kind) {
        ui.horizontal_wrapped(|ui| {
            if kind.simulation() {
                ui.checkbox(&mut self.from_input, "Seed from input");
                if !self.from_input || (kind != GrayScott && self.injection > 0) {
                    ui.add(egui::DragValue::new(&mut self.seed).prefix("Seed "));
                }
                if kind == GrayScott {
                    ui.add(
                        egui::DragValue::new(&mut self.feed)
                            .range(0..=1000)
                            .prefix("Feed ×10⁴ "),
                    );
                    ui.add(
                        egui::DragValue::new(&mut self.kill)
                            .range(0..=1000)
                            .prefix("Kill ×10⁴ "),
                    );
                }
                ui.add(
                    egui::DragValue::new(&mut self.injection)
                        .range(0..=100)
                        .prefix("Inject ")
                        .suffix("%"),
                );
                if self.injection > 0 {
                    self.control.edit(ui, "Inject lane");
                }
            } else {
                if kind == PixelSort {
                    ui.add(
                        egui::DragValue::new(&mut self.span)
                            .range(2..=16)
                            .prefix("Span "),
                    );
                    ui.checkbox(&mut self.vertical, "Vertical");
                    ui.checkbox(&mut self.descending, "Descending");
                } else {
                    ui.add(
                        egui::DragValue::new(&mut self.radius)
                            .range(1..=16)
                            .prefix("Radius "),
                    );
                }
                if kind == Tape {
                    ui.add(egui::DragValue::new(&mut self.seed).prefix("Seed "));
                }
                ui.add(
                    egui::DragValue::new(&mut self.mix)
                        .range(0..=100)
                        .prefix("Mix ")
                        .suffix("%"),
                );
                self.control.edit(ui, "Mix lane");
            }
            if matches!(kind, Bloom | PixelSort)
                || (kind.simulation() && (self.from_input || self.injection > 0))
            {
                ui.add(
                    egui::DragValue::new(&mut self.threshold)
                        .range(0..=100)
                        .prefix("Threshold ")
                        .suffix("%"),
                );
            }
        });
        if kind.simulation() && !self.from_input && self.injection == 0 {
            ui.small("Self-seeded. Enable input seeding or raise Inject to use the routed image.");
        }
    }

    pub(super) fn uses_input(self, kind: Kind) -> bool {
        !kind.simulation() || self.from_input || self.injection != 0
    }

    pub(super) fn shader(self, kind: Kind) -> String {
        let Self {
            seed,
            from_input,
            injection,
            feed,
            kill,
            radius,
            threshold,
            span,
            vertical,
            descending,
            mix,
            control,
        } = self;
        let mut wgsl = format!(
            r#"{common}
const seed = {seed}u;
const radius = {radius}i;
const threshold = {threshold}.0/100.0;
fn drive() -> f32 {{return clamp({lane},0.0,1.0);}}
"#,
            common = shaders::COMMON,
            lane = control.expr()
        );
        let body = match kind {
            GrayScott | Life | Brain => {
                wgsl.push_str(&format!(
                    r#"
const from_input = {from_input};
const reaction = {reaction};
const brain = {brain};
const feed = {feed}.0/10000.0;
const kill = {kill}.0/10000.0;
const injection = {injection}.0/100.0;
{sim}
"#,
                    reaction = kind == GrayScott,
                    brain = kind == Brain,
                    sim = shaders::SIMULATION
                ));
                if kind == GrayScott {
                    "gray_scott(p)"
                } else {
                    "automaton(p)"
                }
            }
            PixelSort => {
                wgsl.push_str(&format!("const span = {span}i;\nconst vertical = {vertical};\nconst descending = {descending};\n{}",shaders::SORT));
                "sorted(p)"
            }
            Tape | Crt | Bleed | Ringing => {
                wgsl.push_str(shaders::TAPE);
                match kind {
                    Tape => "vec4f(tape(p),src.a)",
                    Crt => "vec4f(crt(p),src.a)",
                    Bleed => "vec4f(bleed(p),src.a)",
                    _ => "vec4f(ringing(p),src.a)",
                }
            }
            _ => {
                let expression = match kind {
                    Blur | Bloom => "blur",
                    Sharpen => "2.0*e-blur",
                    Sobel => "vec3f(length(grad))",
                    Emboss => "vec3f(0.5+grad.x+grad.y)",
                    Dilate => "max(max(max(a,b),max(c,d)),max(max(e,f),max(max(g,h),i)))",
                    Erode => "min(min(min(a,b),min(c,d)),min(min(e,f),min(min(g,h),i)))",
                    Normals => "0.5+0.5*normalize(vec3f(-grad*3.0,1.0))",
                    Refraction => "read_at(p+vec2i(round(grad*8.0*f32(radius)))).rgb",
                    ChromaSplit => "vec3f(d.r,e.g,f.b)",
                    _ => unreachable!(),
                };
                wgsl.push_str(&shaders::FILTER.replace("FILTER_EXPRESSION", expression));
                if kind == Bloom {
                    "vec4f(bloom(p),src.a)"
                } else {
                    "vec4f(filtered(p),src.a)"
                }
            }
        };
        wgsl.push_str("\n@fragment fn fs_main(@builtin(position) pos:vec4f)->@location(0) vec4f {\nlet p=vec2i(pos.xy);\n");
        if kind.simulation() {
            wgsl.push_str(&format!("return {body};\n}}"));
        } else {
            wgsl.push_str(&format!("let src=read_at(p);\nreturn clamp(mix(src,{body},drive()*{mix}.0/100.0),vec4f(-65504.0),vec4f(65504.0));\n}}"));
        }
        wgsl
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn settings_roundtrip_and_history_budget() {
        let mut cfg = Settings::default();
        let legacy = serde_json::to_string(&cfg).unwrap();
        assert!(!legacy.contains("textures"));
        assert_eq!(serde_json::from_str::<Settings>(&legacy).unwrap(), cfg);
        cfg.textures[1].seed = 123;
        for kind in ALL {
            cfg.passes[1].effect = Effect::Texture(kind);
            assert_eq!(
                serde_json::from_slice::<Settings>(&serde_json::to_vec(&cfg).unwrap()).unwrap(),
                cfg
            );
            validate_wgsl_contract(&cfg.textures[1].shader(kind)).unwrap();
        }
        cfg.passes[1].effect = Effect::Texture(Life);
        cfg.passes[1].delay = 16;
        assert_eq!(cfg.plan().unwrap().slots(), 3);
        cfg.textures[1].injection = 1;
        assert_eq!(cfg.plan().unwrap().slots(), 17);
        cfg.textures[1].span = 17;
        assert!(cfg.plan().is_err());
    }

    fn setup(width: u32, height: u32) -> Settings {
        let mut cfg = Settings {
            width,
            height,
            output: 1,
            ..Default::default()
        };
        cfg.passes[0].effect = Effect::Source(source::Kind::Fbm);
        cfg.passes[1] = Pass {
            effect: Effect::Texture(Blur),
            source: 0,
            delay: 0,
        };
        cfg.passes[2] = Pass {
            effect: Effect::Copy,
            source: 1,
            delay: 0,
        };
        cfg.passes[3] = cfg.passes[2];
        cfg
    }

    fn install(gpu: &mut GpuPingPong, cfg: Settings, shader: &str) {
        let mut graph =
            Graph::new(gpu, cfg.clone(), shader).unwrap_or_else(|e| panic!("{:?}: {e}", cfg.passes[1]));
        graph.clear(&gpu.render_state);
        gpu.graph = Some(graph);
    }

    fn frame(gpu: &mut GpuPingPong, tick: u32) -> Vec<u8> {
        frame_with_zoom(gpu, tick, 0.0)
    }
    fn frame_with_zoom(gpu: &mut GpuPingPong, tick: u32, zoom: f32) -> Vec<u8> {
        gpu.step(
            &VisualUniforms {
                width: gpu.width as f32,
                height: gpu.height as f32,
                frame_index: tick,
                z_norm: zoom,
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
        let bytes = read.buffer.slice(..).get_mapped_range().to_vec();
        read.buffer.unmap();
        bytes
    }

    #[test]
    #[ignore = "requires a wgpu adapter"]
    fn texture_stages_render_and_simulations_restart_at_nonzero_ticks() {
        let rs = crate::gpu_view::tests::headless_render_state();
        let mut gpu = GpuPingPong::new(&rs, 256, 144);
        let mut cfg = setup(256, 144);
        for fp in [false, true] {
            cfg.half_float = fp;
            cfg.passes[1].effect = Effect::Copy;
            install(&mut gpu, cfg.clone(), FEEDBACK_SHADER_WGSL);
            let reference = frame(&mut gpu, 0);
            for kind in ALL {
                cfg.passes[1].effect = Effect::Texture(kind);
                install(&mut gpu, cfg.clone(), FEEDBACK_SHADER_WGSL);
                let first = frame(&mut gpu, 0);
                assert!(
                    first != reference && first.chunks_exact(4).any(|p| p != &first[..4]),
                    "{kind:?}"
                );
                if kind.simulation() {
                    let next = frame(&mut gpu, 1);
                    assert!(next != first, "{kind:?} static");
                    gpu.graph.as_mut().unwrap().clear(&rs);
                    assert!(frame(&mut gpu, 93) == first, "{kind:?} reset");
                    assert!(frame(&mut gpu, 94) == next, "{kind:?} replay");
                }
                if kind == GrayScott {
                    for _ in 95..125 {
                        gpu.step(
                            &Default::default(),
                            &Default::default(),
                            &Default::default(),
                            None,
                            None,
                        );
                    }
                    let later = frame(&mut gpu, 125);
                    assert!(later != first && later.chunks_exact(4).any(|v| v[1] > 32));
                }
            }
        }
    }

    #[test]
    #[ignore = "requires a wgpu adapter"]
    fn tracker_lane_gates_injection_and_filter_mix() {
        let rs = crate::gpu_view::tests::headless_render_state();
        let mut gpu = GpuPingPong::new(&rs, 64, 36);
        let mut cfg = setup(64, 36);
        cfg.passes[0].effect = Effect::Scene;
        cfg.passes[1].effect = Effect::Texture(Life);
        cfg.textures[1] = Params {
            from_input: true,
            injection: 100,
            control: Control::Zoom,
            ..Default::default()
        };
        let white = TRANSFER.replace("return value;", "return vec4f(1.0);");
        install(&mut gpu, cfg.clone(), &white);
        assert_eq!(frame(&mut gpu, 0)[0], 255);
        assert_eq!(frame(&mut gpu, 1)[0], 0);
        assert_eq!(frame_with_zoom(&mut gpu, 2, 1.0)[0], 255);
        cfg.passes[1].effect = Effect::Texture(Sobel);
        install(&mut gpu, cfg.clone(), &white);
        assert_eq!(frame(&mut gpu, 0)[0], 255);
        assert_eq!(frame_with_zoom(&mut gpu, 1, 1.0)[0], 0);
    }

    #[test]
    #[ignore = "requires a wgpu adapter"]
    fn life_blinker_and_blur_impulse() {
        let rs = crate::gpu_view::tests::headless_render_state();
        let mut gpu = GpuPingPong::new(&rs, 64, 36);
        let mut cfg = setup(64, 36);
        cfg.passes[0].effect = Effect::Scene;
        cfg.passes[1].effect = Effect::Texture(Life);
        cfg.textures[1].from_input = true;
        let line = TRANSFER.replace(
            "return value;",
            "return vec4f(select(0.0,1.0,pixel.y==15 && abs(pixel.x-30)<=1));",
        );
        install(&mut gpu, cfg.clone(), &line);
        let a = frame(&mut gpu, 0);
        let b = frame(&mut gpu, 1);
        assert!(a == frame(&mut gpu, 2));
        for i in 0..64 * 36 {
            let (x, y) = (i % 64, i / 64);
            assert_eq!(a[4 * i] > 0, y == 15 && (29..=31).contains(&x));
            assert_eq!(b[4 * i] > 0, x == 30 && (14..=16).contains(&y));
        }
        cfg.passes[1].effect = Effect::Texture(Blur);
        cfg.textures[1].radius = 1;
        let dot = TRANSFER.replace(
            "return value;",
            "return vec4f(select(0.0,1.0,pixel.y==15 && pixel.x==30));",
        );
        install(&mut gpu, cfg.clone(), &dot);
        let img = frame(&mut gpu, 0);
        for (i, expected) in [(0, 64), (1, 32), (65, 16), (2, 0)] {
            assert!(img[4 * (64 * 15 + 30 + i)].abs_diff(expected) <= 1);
        }
    }

    #[test]
    #[ignore = "requires a wgpu adapter"]
    fn sort_respects_threshold_barriers_and_partial_tiles() {
        let rs = crate::gpu_view::tests::headless_render_state();
        let mut gpu = GpuPingPong::new(&rs, 64, 36);
        let mut cfg = setup(64, 36);
        cfg.passes[0].effect = Effect::Scene;
        cfg.passes[1].effect = Effect::Texture(PixelSort);
        cfg.textures[1].span = 7;
        cfg.textures[1].threshold = 25;
        let ramp = TRANSFER.replace(
            "return value;",
            "let n=(pixel.x+pixel.y)%11; return vec4f(f32(n)/10.0);",
        );
        for vertical in [false, true] {
            cfg.textures[1].vertical = vertical;
            cfg.textures[1].descending = true;
            install(&mut gpu, cfg.clone(), &ramp);
            let img = frame(&mut gpu, 0);
            let len = if vertical { 36 } else { 64 };
            let mut values: Vec<_> = (0..len).map(|n| n % 11).collect();
            for chunk in values.chunks_mut(7) {
                for run in chunk.split_mut(|v| *v < 3) {
                    run.sort_by(|a, b| b.cmp(a));
                }
            }
            for (i, v) in values.into_iter().enumerate() {
                let at = i * if vertical { 64 } else { 1 };
                assert!(
                    img[4 * at].abs_diff((v * 255 / 10) as u8) <= 1,
                    "{vertical} {i}"
                );
            }
        }
    }
}
