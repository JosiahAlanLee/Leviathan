//! One fused transform, displacement, colour and composite per bus.
//! Project files store enum names and bounded integers, never shader fragments.
use super::*;

macro_rules! choices {
    ($name:ident { $($variant:ident => $expr:literal),+ $(,)? }) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
        pub(super) enum $name { $($variant),+ }
        impl $name {
            const ALL: &'static [Self] = &[$(Self::$variant),+];
            pub(super) fn expr(self) -> &'static str {
                match self { $(Self::$variant => $expr),+ }
            }
            pub(super) fn edit(&mut self, ui: &mut egui::Ui, label: &str) {
                ui.label(label);
                egui::ComboBox::from_id_salt(label).width(106.0)
                    .selected_text(format!("{self:?}"))
                    .show_ui(ui, |ui| {
                        for &choice in Self::ALL {
                            ui.selectable_value(self, choice, format!("{choice:?}"));
                        }
                    });
            }
        }
    };
}

choices!(Transform {
    Off => "p",
    Rotate => "turn(p,-PI*t)",
    Scale => "p*exp2(-2.0*t)",
    ScrollX => "p-vec2f(t*aspect.x,0.0)",
    ScrollY => "p-vec2f(0.0,t)",
    Repeat => "tile(p,aspect,vec2f(count))",
    RepeatX => "tile(p,aspect,vec2f(count,1.0))",
    RepeatY => "tile(p,aspect,vec2f(1.0,count))",
    MirrorX => "vec2f(abs(p.x),p.y)",
    MirrorY => "vec2f(p.x,abs(p.y))",
    MirrorGrid => "abs(tile(p,aspect,vec2f(count)))",
    Kaleidoscope => "kaleidoscope(p,count,PI*t)",
    Pixelate => "pixelate(p,count,size)",
    Polar => "vec2f(angle(p)/TAU*aspect.x,length(p)-0.5)",
    Unpolar => "turn(vec2f(uv.y,0.0),p.x*TAU/aspect.x)",
    Twist => "turn(p,TAU*t*length(p))",
    Fisheye => "p*exp2(t*min(dot(p,p),3.0))",
    Shear => "vec2f(p.x+p.y*t,p.y)",
    Ripple => "p*(1.0+0.1*t*sin(TAU*count*length(p)))",
    Wobble => "p+0.08*t*sin(TAU*(count*p.yx+u.beat))",
});

choices!(Modulation {
    Off => "q",
    Displace => "q+depth*(aux.rg-0.5)",
    ScrollX => "q+vec2f(signal*depth,0.0)",
    ScrollY => "q+vec2f(0.0,signal*depth)",
    Rotate => "turn(q,signal*depth*TAU)",
    Scale => "q*exp2(2.0*signal*depth)",
    Pixelate => "pixelate(q,1.0+abs(depth)*light*count,size)",
    Kaleidoscope => "mix(q,kaleidoscope(q,count,signal*depth*PI),abs(depth))",
    Repeat => "tile(q,aspect,vec2f(1.0+abs(depth)*light*count))",
    Twist => "turn(q,length(q)*TAU*depth*signal)",
    Hue => "q",
});

choices!(Colour {
    Off => "vec4f(c,a.a)",
    Invert => "vec4f(1.0-c,a.a)",
    Grayscale => "vec4f(vec3f(y),a.a)",
    Brightness => "vec4f(c+tone,a.a)",
    Contrast => "vec4f(0.5+(c-0.5)*exp2(2.0*tone),a.a)",
    Saturate => "vec4f(mix(vec3f(y),c,1.0+tone),a.a)",
    Hue => "vec4f(hue(c,PI*tone),a.a)",
    Gamma => "vec4f(pow(max(c,vec3f(0.0)),vec3f(exp2(-2.0*tone))),a.a)",
    Threshold => "vec4f(vec3f(step(cut,y)),a.a)",
    LumaKey => "vec4f(c,a.a*smoothstep(cut-0.025,cut+0.025,y))",
    Posterize => "vec4f(round(c*levels)/levels,a.a)",
    Dither => "vec4f(dither(c,vec2u(pos.xy),levels),a.a)",
    Fold => "vec4f(1.0-abs(2.0*fract(c*(1.0+abs(tone)*3.0))-1.0),a.a)",
    SineFold => "vec4f(0.5+0.5*sin(TAU*c*levels),a.a)",
    Contours => "vec4f(vec3f(smoothstep(0.38,0.49,abs(fract(y*levels)-0.5))),a.a)",
    Vignette => "vec4f(c*(1.0-abs(tone)*smoothstep(0.1,0.75,length(p))),a.a)",
    Duotone => "vec4f(mix(vec3f(0.008,0.02,0.07),vec3f(1.0,0.68,0.17),clamp(y,0.0,1.0)),a.a)",
    Red => "vec4f(vec3f(c.r),a.a)",
    Green => "vec4f(vec3f(c.g),a.a)",
    Blue => "vec4f(vec3f(c.b),a.a)",
    Alpha => "vec4f(vec3f(a.a),1.0)",
    Shift => "vec4f(c.gbr,a.a)",
});

choices!(Composite {
    Off => "base",
    Blend => "b",
    Add => "vec4f(x+b.rgb,base.a)",
    Subtract => "vec4f(x-b.rgb,base.a)",
    Multiply => "vec4f(x*b.rgb,base.a)",
    Difference => "vec4f(abs(x-b.rgb),base.a)",
    Lighten => "vec4f(max(x,b.rgb),base.a)",
    Darken => "vec4f(min(x,b.rgb),base.a)",
    Screen => "vec4f(1.0-(1.0-x)*(1.0-b.rgb),base.a)",
    Overlay => "vec4f(overlay(x,b.rgb),base.a)",
    Mask => "vec4f(x*light,base.a)",
    AlphaMask => "vec4f(x,base.a*b.a)",
    Over => "over(base,b)",
    Under => "over(b,base)",
    Wipe => "select(base,b,uv.x<weight)",
    LumaWipe => "select(base,b,weight>0.0 && light<=weight)",
});

choices!(Control {
    Constant => "1.0",
    Zoom => "u.zoom",
    Roll => "u.roll/PI",
    Feedback => "u.feedback",
    RedPulse => "u.gates.x",
    GridX => "u.gates.y",
    GridY => "u.gates.z",
    BlueAccent => "u.gates.w",
    FieldM => "clamp(u.pitch.x/5.0,-1.0,1.0)",
    FieldN => "clamp(u.pitch.y/5.0,-1.0,1.0)",
    Byte => "f32(u.word&255u)/255.0",
});

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Params {
    transform: Transform,
    amount: i16,
    count: u8,
    modulation: Modulation,
    depth: i16,
    colour: Colour,
    tone: i16,
    levels: u8,
    composite: Composite,
    mix: u8,
    auxiliary: u8,
    delay: u8,
    drive: Control,
    blend: Control,
}
impl Default for Params {
    fn default() -> Self {
        Self {
            transform: Transform::Off,
            amount: 25,
            count: 6,
            modulation: Modulation::Off,
            depth: 25,
            colour: Colour::Off,
            tone: 25,
            levels: 4,
            composite: Composite::Off,
            mix: 50,
            auxiliary: 0,
            delay: 1,
            drive: Control::Constant,
            blend: Control::Constant,
        }
    }
}
pub(super) fn defaults(params: &[Params; BUSES]) -> bool {
    *params == [Params::default(); BUSES]
}

impl Params {
    pub(super) fn validate(self, bus: usize) -> Result<(), String> {
        if usize::from(self.auxiliary) >= BUSES
            || self.delay > MAX_DELAY
            || (self.delay == 0 && usize::from(self.auxiliary) >= bus)
            || [self.amount, self.depth, self.tone]
                .iter()
                .any(|x| !(-100..=100).contains(x))
            || !(2..=64).contains(&self.count)
            || !(2..=64).contains(&self.levels)
            || self.mix > 100
        {
            return Err(format!("Invalid processor settings on bus {}", LABELS[bus]));
        }
        Ok(())
    }

    pub(super) fn route(self) -> Option<(usize, u8)> {
        (self.modulation != Modulation::Off || self.composite != Composite::Off)
            .then_some((usize::from(self.auxiliary), self.delay))
    }

    pub(super) fn edit(&mut self, ui: &mut egui::Ui, bus: usize) {
        let signed = |ui: &mut egui::Ui, n: &mut i16, label: &str| {
            ui.add(
                egui::DragValue::new(n)
                    .range(-100..=100)
                    .prefix(label)
                    .suffix("%"),
            );
        };
        ui.horizontal_wrapped(|ui| {
            self.transform.edit(ui, "Transform");
            if matches!(
                self.transform,
                Transform::Rotate
                    | Transform::Scale
                    | Transform::ScrollX
                    | Transform::ScrollY
                    | Transform::Kaleidoscope
                    | Transform::Twist
                    | Transform::Fisheye
                    | Transform::Shear
                    | Transform::Ripple
                    | Transform::Wobble
            ) {
                signed(ui, &mut self.amount, "Amount ");
            }
            self.modulation.edit(ui, "Modulate");
            if self.modulation != Modulation::Off {
                signed(ui, &mut self.depth, "Depth ");
            }
        });
        ui.horizontal_wrapped(|ui| {
            if matches!(
                self.transform,
                Transform::Repeat
                    | Transform::RepeatX
                    | Transform::RepeatY
                    | Transform::MirrorGrid
                    | Transform::Pixelate
                    | Transform::Kaleidoscope
                    | Transform::Ripple
                    | Transform::Wobble
            ) || matches!(
                self.modulation,
                Modulation::Repeat | Modulation::Pixelate | Modulation::Kaleidoscope
            ) {
                ui.add(
                    egui::DragValue::new(&mut self.count)
                        .range(2..=64)
                        .prefix("Count "),
                );
            }
            self.colour.edit(ui, "Colour");
            match self.colour {
                Colour::Posterize | Colour::Dither | Colour::Contours | Colour::SineFold => {
                    ui.add(
                        egui::DragValue::new(&mut self.levels)
                            .range(2..=64)
                            .prefix("Levels "),
                    );
                }
                Colour::Brightness
                | Colour::Contrast
                | Colour::Gamma
                | Colour::Saturate
                | Colour::Hue
                | Colour::Threshold
                | Colour::LumaKey
                | Colour::Fold
                | Colour::Vignette => signed(ui, &mut self.tone, "Tone "),
                _ => {}
            }
            self.drive.edit(ui, "Drive");
        });
        ui.horizontal_wrapped(|ui| {
            self.composite.edit(ui, "Composite");
            if self.composite != Composite::Off {
                ui.add(
                    egui::DragValue::new(&mut self.mix)
                        .range(0..=100)
                        .prefix("Mix ")
                        .suffix("%"),
                );
                self.blend.edit(ui, "Mix lane");
            }
        });
        if self.route().is_some() {
            ui.horizontal_wrapped(|ui| {
                ui.label("Aux input");
                for (i, name) in LABELS.iter().enumerate() {
                    ui.selectable_value(&mut self.auxiliary, i as u8, *name);
                }
                let min = u8::from(usize::from(self.auxiliary) >= bus);
                self.delay = self.delay.max(min);
                ui.add(
                    egui::DragValue::new(&mut self.delay)
                        .range(min..=MAX_DELAY)
                        .prefix("Delay "),
                );
            });
        }
    }

    // Each operation expands to a fixed expression, with no dynamic shader text from a project.
    pub(super) fn shader(self) -> String {
        let hue = if self.modulation == Modulation::Hue {
            "hue(a.rgb,signal*depth*TAU)"
        } else {
            "a.rgb"
        };
        let result = match self.composite {
            Composite::Wipe | Composite::LumaWipe => "combined",
            _ => "mix(base,combined,weight)",
        };
        format!(
            r#"{helpers}
@fragment fn fs_main(@builtin(position) pos: vec4f) -> @location(0) vec4f {{
    let size = vec2f(textureDimensions(primary_image));
    let uv = pos.xy/size;
    let aspect = size/size.y;
    let p = (uv-0.5)*aspect;
    let drive = {drive};
    let t = ({amount}.0/100.0)*drive;
    let depth = ({depth}.0/100.0)*drive;
    let count = {count}.0;
    let tone = ({tone}.0/100.0)*drive;
    let cut = 0.5+0.5*tone;
    let levels = {levels}.0-1.0;
    let weight = clamp(({mix}.0/100.0)*({blend}),0.0,1.0);
    let b = textureLoad(auxiliary_image,vec2i(pos.xy),0);
    let aux = clamp(b.rgb,vec3f(0.0),vec3f(1.0));
    let light = luma(aux);
    let signal = light-0.5;
    let q = {transform};
    let warped = {warp};
    let a = textureSampleLevel(primary_image,linear_filter,warped/aspect+0.5,0.0);
    let c = {hue};
    let y = luma(c);
    let base = {colour};
    let x = base.rgb;
    let combined = {composite};
    // Keep repeated HDR addition within finite half-float range.
    return clamp({result},vec4f(-65504.0),vec4f(65504.0));
}}"#,
            helpers = leviathan_gpu::PROCESS_WGSL,
            drive = self.drive.expr(),
            amount = self.amount,
            depth = self.depth,
            count = self.count,
            tone = self.tone,
            levels = self.levels,
            mix = self.mix,
            blend = self.blend.expr(),
            transform = self.transform.expr(),
            warp = self.modulation.expr(),
            colour = self.colour.expr(),
            composite = self.composite.expr()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routing_budget_and_project_compatibility() {
        let mut cfg = Settings::default();
        let legacy = serde_json::to_string(&cfg).unwrap();
        assert!(!legacy.contains("processors"));
        assert_eq!(serde_json::from_str::<Settings>(&legacy).unwrap(), cfg);
        cfg.processors[2] = Params {
            auxiliary: 1,
            delay: 8,
            modulation: Modulation::Rotate,
            drive: Control::FieldN,
            ..Default::default()
        };
        assert_eq!(cfg.plan().unwrap().slots(), 3);
        cfg.passes[2].effect = Effect::Process;
        assert_eq!(cfg.plan().unwrap().slots(), 9);
        let bytes = serde_json::to_vec(&cfg).unwrap();
        assert_eq!(serde_json::from_slice::<Settings>(&bytes).unwrap(), cfg);
        cfg.processors[2].modulation = Modulation::Off;
        assert_eq!(cfg.plan().unwrap().slots(), 3);
        cfg.processors[2].composite = Composite::Blend;
        assert_eq!(cfg.plan().unwrap().slots(), 9);
        cfg.processors[2].delay = 0;
        cfg.processors[2].auxiliary = 2;
        assert!(cfg.plan().is_err());
        cfg.processors[2].auxiliary = 1;
        cfg.processors[2].tone = i16::MIN;
        assert!(cfg.plan().is_err());
    }

    // The same geometry is used by the documentation contact sheet. Read
    // through the optical path so the final RGBA8 conversion is exercised.
    fn pixels(gpu: &mut GpuPingPong, zoom: f32) -> Vec<u8> {
        gpu.step(
            &VisualUniforms {
                width: gpu.width as f32,
                height: gpu.height as f32,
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
    fn auxiliary_delay_and_mix_lane_have_exact_pixel_results() {
        let rs = crate::gpu_view::tests::headless_render_state();
        let mut gpu = GpuPingPong::new(&rs, 64, 36);
        let mut cfg = Settings {
            width: 64,
            height: 36,
            output: 2,
            ..Default::default()
        };
        cfg.passes[1] = Pass {
            source: 0,
            delay: 0,
            effect: Effect::Process,
        };
        cfg.processors[1].colour = Colour::Invert;
        cfg.passes[2] = Pass {
            source: 1,
            delay: 0,
            effect: Effect::Process,
        };
        cfg.processors[2] = Params {
            composite: Composite::Blend,
            delay: 2,
            mix: 100,
            blend: Control::Zoom,
            ..Default::default()
        };
        let white = TRANSFER.replace("return value;", "return vec4f(1.0);");
        for fp in [false, true] {
            cfg.half_float = fp;
            gpu.graph = Some(Graph::new(&gpu, cfg.clone(), &white).unwrap());
            for _ in 0..2 {
                gpu.graph.as_mut().unwrap().clear(&rs);
                for (zoom, expected) in [(1.0, 0), (1.0, 0), (1.0, 255), (0.0, 0), (0.25, 64)] {
                    let image = pixels(&mut gpu, zoom);
                    assert!(image.chunks_exact(4).all(|p| p[0].abs_diff(expected) <= 1));
                }
            }
        }
    }

    #[test]
    #[ignore = "requires a wgpu adapter"]
    fn translucent_layers_use_straight_alpha() {
        let rs = crate::gpu_view::tests::headless_render_state();
        let mut gpu = GpuPingPong::new(&rs, 64, 36);
        let mut cfg = Settings {
            width: 64,
            height: 36,
            output: 2,
            ..Default::default()
        };
        cfg.passes[1] = Pass {
            source: 0,
            delay: 0,
            effect: Effect::Process,
        };
        cfg.processors[1].colour = Colour::Invert;
        cfg.passes[2] = Pass {
            source: 0,
            delay: 0,
            effect: Effect::Process,
        };
        let red = TRANSFER.replace("return value;", "return vec4f(1.0,0.0,0.0,0.5);");
        for (composite, expected) in [
            (Composite::Over, [170, 85, 85, 191]),
            (Composite::Under, [85, 170, 170, 191]),
            (Composite::AlphaMask, [255, 0, 0, 64]),
        ] {
            cfg.processors[2] = Params {
                composite,
                auxiliary: 1,
                delay: 0,
                mix: 100,
                ..Default::default()
            };
            gpu.graph = Some(Graph::new(&gpu, cfg.clone(), &red).unwrap());
            let image = pixels(&mut gpu, 0.0);
            assert!(
                image[..4]
                    .iter()
                    .zip(expected)
                    .all(|(a, b)| a.abs_diff(b) <= 1),
                "{composite:?} {:?}",
                &image[..4]
            );
        }
    }

    #[test]
    #[ignore = "requires a wgpu adapter"]
    fn all_operations_render_on_two_sources() {
        let rs = crate::gpu_view::tests::headless_render_state();
        let mut gpu = GpuPingPong::new(&rs, 256, 144);
        let mut cfg = Settings {
            width: 256,
            height: 144,
            output: 2,
            ..Default::default()
        };
        cfg.passes[0].effect = Effect::Source(source::Kind::Fbm);
        cfg.passes[1].effect = Effect::Source(source::Kind::Rings);
        cfg.passes[2] = Pass {
            source: 0,
            delay: 0,
            effect: Effect::Process,
        };
        cfg.passes[3] = Pass {
            source: 2,
            delay: 0,
            effect: Effect::Copy,
        };
        let base = Params {
            delay: 0,
            auxiliary: 1,
            ..Default::default()
        };
        cfg.processors[2] = Params {
            composite: Composite::Blend,
            ..base
        };
        let mut cases = vec![base];
        for &transform in &Transform::ALL[1..] {
            cases.push(Params { transform, ..base });
        }
        for &colour in &Colour::ALL[1..] {
            cases.push(Params { colour, ..base });
        }
        for &modulation in &Modulation::ALL[1..] {
            cases.push(Params { modulation, ..base });
        }
        for &composite in &Composite::ALL[1..] {
            cases.push(Params { composite, ..base });
        }
        for &drive in Control::ALL {
            cases.push(Params {
                transform: Transform::Twist,
                modulation: Modulation::Displace,
                colour: Colour::Dither,
                composite: Composite::Screen,
                drive,
                blend: drive,
                ..base
            });
        }
        for fp in [false, true] {
            cfg.half_float = fp;
            gpu.graph = Some(Graph::new(&gpu, cfg.clone(), FEEDBACK_SHADER_WGSL).unwrap());
            let mut reference = Vec::new();
            for (index, params) in cases.iter().enumerate() {
                let g = gpu.graph.as_mut().unwrap();
                g.stages[2] = Some(
                    GpuPingPong::compile_pipeline(&rs, &g.layout, g.format, &params.shader())
                        .unwrap_or_else(|err| panic!("{params:?}: {err}")),
                );
                let image = pixels(&mut gpu, 0.0);
                if index == 0 {
                    reference = image;
                } else if matches!(params.composite, Composite::Over | Composite::AlphaMask) {
                    // Both sources are opaque, so these preserve the primary.
                    assert!(image == reference);
                } else if params.drive == Control::Constant {
                    assert!(image != reference, "no change: {params:?}");
                }
            }
        }
    }
}
