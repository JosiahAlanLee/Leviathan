//! Veins: a leaf, mycelium or branching crown that grows with the song and carries
//! signals out from its roots. `leviathan_gpu::veins` has the method. The veins are
//! worked out once, on Apply; each frame only draws them, so any frame can be drawn alone.
//! Project files store enum names and bounded integers, never shader text.
use super::*;
use leviathan_gpu::sources::COMMON;
use leviathan_gpu::veins::{self, Outline, Soil, VEINS_WGSL};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Shape {
    #[default]
    Leaf,
    Thicket,
    Dish,
    Crown,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum View {
    #[default]
    Picture,
    /// Signals and growing tips on black: lamps for a Light bus.
    Glow,
    /// Flat colour: bodies for a Light bus.
    Body,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Growing {
    /// Stays as grown as the Grown setting says.
    #[default]
    Held,
    /// Grows once from the start of the song.
    Once,
    /// Grows, fades and starts again.
    Cycle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Params {
    shape: Shape,
    view: View,
    growing: Growing,
    seed: u16,
    roots: u8,
    evenness: u8,
    midrib_pct: u8,
    /// Thinnest vein, in percent of the thickest.
    finest_pct: u8,
    thickness_pct: u16,
    grown_pct: u8,
    /// How long growing takes.
    beats: u16,
    signals_pct: u16,
    /// Signals on their way at once, from a root to the farthest tip.
    waves: u8,
    /// Quarter beats between signals.
    every: u8,
    /// How much of a signal's brightness comes from its root's gate.
    gate_pct: u8,
    tissue: [u8; 3],
    vessel: [u8; 3],
    /// Signals from odd roots, then from even ones.
    signal: [[u8; 3]; 2],
}

impl Default for Params {
    fn default() -> Self {
        Self {
            shape: Shape::Leaf,
            view: View::Picture,
            growing: Growing::Held,
            seed: 3,
            roots: 4,
            evenness: 3,
            midrib_pct: 55,
            finest_pct: 9,
            thickness_pct: 100,
            grown_pct: 100,
            beats: 64,
            signals_pct: 100,
            waves: 3,
            every: 8,
            gate_pct: 0,
            tissue: [52, 122, 38],
            vessel: [150, 196, 104],
            signal: [[190, 255, 170], [255, 190, 100]],
        }
    }
}

/// The veins are smooth, so larger pictures can share this size.
const MAX_WIDTH: u32 = 1280;

fn picture_size(width: u32, height: u32) -> (u32, u32) {
    let by = f64::from(width.max(MAX_WIDTH)) / f64::from(MAX_WIDTH);
    ((f64::from(width) / by) as u32, ((f64::from(height) / by).round() as u32).max(1))
}

impl Params {
    pub(super) fn validate(self) -> Result<(), String> {
        if !(1..=8).contains(&self.roots)
            || !(1..=10).contains(&self.evenness)
            || !(20..=100).contains(&self.midrib_pct)
            || !(3..=60).contains(&self.finest_pct)
            || !(20..=400).contains(&self.thickness_pct)
            || self.grown_pct > 100
            || !(1..=4096).contains(&self.beats)
            || self.signals_pct > 400
            || !(1..=16).contains(&self.waves)
            || !(1..=64).contains(&self.every)
            || self.gate_pct > 100
        {
            return Err("Vein settings out of range".into());
        }
        Ok(())
    }

    pub(super) fn storage(self, width: u32, height: u32) -> u64 {
        let (w, h) = picture_size(width, height);
        u64::from(w) * u64::from(h) * 16
    }

    fn soil(self) -> Soil {
        Soil {
            outline: match self.shape {
                Shape::Leaf => Outline::Leaf,
                Shape::Thicket => Outline::Thicket,
                Shape::Dish => Outline::Dish,
                Shape::Crown => Outline::Crown,
            },
            seed: self.seed.into(),
            roots: self.roots.into(),
            evenness: self.evenness.into(),
            midrib: f32::from(self.midrib_pct) / 100.0,
            thinnest: f32::from(self.finest_pct) / 100.0,
            radius: 0.009 * f32::from(self.thickness_pct) / 100.0,
        }
    }

    // Only closed enum choices and bounded integers enter shader source.
    pub(super) fn shader(self) -> String {
        let pct = |v: u16| f32::from(v) / 100.0;
        let rgb = |c: [u8; 3]| format!("vec3f({:?},{:?},{:?})", f32::from(c[0]) / 255.0, f32::from(c[1]) / 255.0, f32::from(c[2]) / 255.0);
        format!(
            "const scale = 1.0;
const rate = 1.0;
const offset = 0.0;
const held = {:?};
const growing = {}u;
const beats = {}.0;
const signals = {:?};
const waves = {}.0;
const every = {:?};
const by_gate = {:?};
const show = {}u;
const tissue = {};
const vessel = {};
const signal_a = {};
const signal_b = {};
{COMMON}{VEINS_WGSL}",
            1.02 * pct(self.grown_pct.into()), self.growing as u8, self.beats, pct(self.signals_pct), self.waves,
            f32::from(self.every) / 4.0, pct(self.gate_pct.into()), self.view as u8,
            rgb(self.tissue), rgb(self.vessel), rgb(self.signal[0]), rgb(self.signal[1]),
        )
    }

    pub(super) fn edit(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            for (shape, hint) in [(Shape::Leaf, "One root and a midrib."), (Shape::Thicket, "Fills the picture from several roots."),
                (Shape::Dish, "A disc, grown from near its middle."), (Shape::Crown, "Rises from the bottom edge.")] {
                ui.selectable_value(&mut self.shape, shape, format!("{shape:?}")).on_hover_text(hint);
            }
            ui.add(egui::DragValue::new(&mut self.seed).prefix("Seed "));
            if self.shape == Shape::Leaf {
                ui.add(egui::DragValue::new(&mut self.midrib_pct).range(20..=100).prefix("Midrib ").suffix("%"))
                    .on_hover_text("Lower makes the side veins leave at a wider angle.");
            } else {
                ui.add(egui::DragValue::new(&mut self.roots).range(1..=8).prefix("Roots "))
                    .on_hover_text("Growths from different roots stop where they meet.");
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.add(egui::DragValue::new(&mut self.evenness).range(1..=10).prefix("Evenness "))
                .on_hover_text("1 wanders wildly. 10 grows straight and orderly.");
            ui.add(egui::DragValue::new(&mut self.finest_pct).range(3..=60).prefix("Finest ").suffix("%"))
                .on_hover_text("The thinnest vein drawn, compared with the thickest.");
            ui.add(egui::DragValue::new(&mut self.thickness_pct).range(20..=400).prefix("Thickness ").suffix("%"));
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Growth");
            ui.selectable_value(&mut self.growing, Growing::Held, "Held");
            ui.selectable_value(&mut self.growing, Growing::Once, "Once").on_hover_text("From the start of the song.");
            ui.selectable_value(&mut self.growing, Growing::Cycle, "Cycle").on_hover_text("Grows, fades and starts again.");
            if self.growing == Growing::Held {
                ui.add(egui::DragValue::new(&mut self.grown_pct).range(0..=100).prefix("Grown ").suffix("%"));
            } else {
                ui.add(egui::DragValue::new(&mut self.beats).range(1..=4096).prefix("Over ").suffix(" beats"));
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.add(egui::DragValue::new(&mut self.signals_pct).range(0..=400).prefix("Signals ").suffix("%"))
                .on_hover_text("Light that runs out from the roots, and glows at growing tips.");
            ui.add(egui::DragValue::new(&mut self.waves).range(1..=16).prefix("At once "))
                .on_hover_text("Signals on their way at the same time. More makes them slower.");
            ui.add(egui::DragValue::new(&mut self.every).range(1..=64).prefix("Every ").suffix("/4 beat"));
            ui.add(egui::DragValue::new(&mut self.gate_pct).range(0..=100).prefix("Gates ").suffix("%"))
                .on_hover_text("How much signals wait for a gate. Roots take lanes 1 to 4 in turn.");
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Show");
            ui.selectable_value(&mut self.view, View::Picture, "Picture");
            ui.selectable_value(&mut self.view, View::Glow, "Glow").on_hover_text("Signals and growing tips on black, as lamps for a Light bus.");
            ui.selectable_value(&mut self.view, View::Body, "Body").on_hover_text("Flat colour, as bodies for a Light bus.");
            for (colour, hint) in [(&mut self.tissue, "Ground"), (&mut self.vessel, "Veins")] {
                ui.color_edit_button_srgb(colour).on_hover_text(hint);
            }
            let [first, second] = &mut self.signal;
            ui.color_edit_button_srgb(first).on_hover_text("Signals from the first, third, ... root");
            ui.color_edit_button_srgb(second).on_hover_text("Signals from the second, fourth, ... root");
        });
    }
}

/// Grow the veins and hand them to the GPU.
pub(super) fn grow(rs: &egui_wgpu::RenderState, params: Params, width: u32, height: u32) -> wgpu::TextureView {
    let (width, height) = picture_size(width, height);
    let growth = veins::draw(&params.soil(), width as usize, height as usize);
    let size = wgpu::Extent3d { width, height, depth_or_array_layers: 2 };
    let texture = rs.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("veins"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    rs.queue.write_texture(
        wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
        &growth.half_floats(),
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(width * 8), rows_per_image: Some(height) },
        size,
    );
    texture.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() })
}

/// A: the leaf's signals. B: the leaf itself. C: B lit by A and a low sun.
pub(super) fn leaf_example(cfg: &mut Settings) {
    while cfg.passes.len() < 3 {
        cfg.add_bus();
    }
    for (bus, view) in [(0, View::Glow), (1, View::Body)] {
        cfg.passes[bus] = Pass { effect: Effect::Veins, source: 0, delay: 1 };
        cfg.veins[bus] = Params { view, ..Default::default() };
    }
    cfg.passes[2] = Pass { effect: Effect::Light, source: 0, delay: 0 };
    cfg.lights[2] = light::Params::leaf();
    cfg.output = 2;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vein_settings_validate_and_round_trip() {
        let mut cfg = Settings::default();
        assert!(!serde_json::to_string(&cfg).unwrap().contains("veins"));
        leaf_example(&mut cfg);
        cfg.veins[1].growing = Growing::Cycle;
        let without = { let mut c = cfg.clone(); c.passes[0].effect = Effect::Copy; c.plan().unwrap().target_bytes };
        assert_eq!(cfg.plan().unwrap().target_bytes, without + cfg.veins[0].storage(cfg.width, cfg.height));
        let saved = serde_json::to_string(&cfg).unwrap();
        assert_eq!(serde_json::from_str::<Settings>(&saved).unwrap(), cfg);
        assert!(serde_json::from_str::<Params>(r#"{"shader":"x"}"#).is_err());
        validate_wgsl_contract(&cfg.veins[1].shader()).unwrap();
        for bad in [Params { roots: 0, ..Default::default() }, Params { every: 0, ..Default::default() },
            Params { beats: 0, ..Default::default() }, Params { finest_pct: 1, ..Default::default() }] {
            assert!(bad.validate().is_err(), "{bad:?}");
        }
        assert_eq!(picture_size(1920, 1080), (1280, 720));
        assert_eq!(picture_size(640, 360), (640, 360));
    }

    /// Average brightness, 0 to 255, at each beat in turn.
    fn brightness(params: Params, beats: &[f32], gate: f32) -> Vec<f32> {
        let rs = crate::gpu_view::tests::headless_render_state();
        let (width, height) = (320, 180);
        let mut gpu = GpuPingPong::new(&rs, width, height);
        let mut cfg = Settings { width, height, output: 0, ..Default::default() };
        cfg.passes[0] = Pass { effect: Effect::Veins, source: 0, delay: 1 };
        cfg.veins[0] = params;
        gpu.graph = Some(Graph::new(&gpu, cfg, FEEDBACK_SHADER_WGSL).unwrap());
        beats.iter().map(|&beat| {
            let u = VisualUniforms { width: width as f32, height: height as f32, beat, gate_energy: [gate; 4], ..Default::default() };
            gpu.step(&u, &AudioUniforms::default(), &Default::default(), None, Some(Default::default()));
            let _ = rs.device.poll(wgpu::Maintain::Wait);
            let read = gpu.optical_readback.as_mut().unwrap();
            let (_, rx) = read.pending.take().unwrap();
            rx.recv().unwrap().unwrap();
            let image = read.buffer.slice(..).get_mapped_range().to_vec();
            read.buffer.unmap();
            image.chunks_exact(4).map(|p| (f32::from(p[0]) + f32::from(p[1]) + f32::from(p[2])) / 3.0).sum::<f32>() / (image.len() / 4) as f32
        }).collect()
    }

    #[test]
    #[ignore = "requires a wgpu adapter"]
    fn veins_grow_with_the_song_and_signals_follow_gates() {
        for shape in [Shape::Leaf, Shape::Thicket, Shape::Dish, Shape::Crown] {
            let body = Params { shape, view: View::Body, growing: Growing::Once, beats: 16, ..Default::default() };
            let seen = brightness(body, &[0.0, 4.0, 8.0, 12.0, 16.0, 40.0, 4.0], 0.0);
            assert!(seen[0] < 1.0, "{shape:?} {seen:?}");
            assert!(seen.windows(2).take(4).all(|w| w[0] < w[1]), "{shape:?} {seen:?}");
            assert_eq!(seen[4], seen[5], "grown for good");
            assert_eq!(seen[1], seen[6], "any moment can be drawn again");
        }
        let cycle = brightness(Params { growing: Growing::Cycle, beats: 16, ..Default::default() }, &[13.0, 15.99, 29.0], 0.0);
        assert!(cycle[1] < 1.0 && cycle[0] > 10.0, "{cycle:?}");
        let glow = Params { view: View::Glow, gate_pct: 100, ..Default::default() };
        let (off, on) = (brightness(glow, &[3.0], 0.0)[0], brightness(glow, &[3.0], 1.0)[0]);
        assert!(off < 0.1 && on > 0.3, "{off} {on}");
    }
}
