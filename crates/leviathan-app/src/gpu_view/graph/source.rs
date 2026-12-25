use super::*;
use leviathan_gpu::sources::{COMMON, FIELDS, HARMONOGRAPH, MATERIALS, STROKE_VERTICES};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Kind {
    Oscillator,
    Rings,
    Grid,
    Noise,
    Fbm,
    Voronoi,
    Circle,
    Box,
    Polygon,
    Metaballs,
    PixelOsc,
    Harmonograph,
    Lamps,
    Scales,
    Agate,
}
use Kind::*;

pub(super) const ALL: [Kind; 15] = [
    Oscillator,
    Rings,
    Grid,
    Noise,
    Fbm,
    Voronoi,
    Circle,
    Box,
    Polygon,
    Metaballs,
    PixelOsc,
    Harmonograph,
    Lamps,
    Scales,
    Agate,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Params {
    scale_pct: u16,
    rate_pct: i16,
    phase_deg: u16,
    detail: u8,
    seed: u16,
    block_px: u8,
    geometry: u8,
    spread_pct: u16,
    threshold_pct: i16,
}
impl Default for Params {
    fn default() -> Self {
        Self {
            scale_pct: 100,
            rate_pct: 30,
            phase_deg: 0,
            detail: 6,
            seed: 57,
            block_px: 5,
            geometry: 1,
            spread_pct: 160,
            threshold_pct: 0,
        }
    }
}

const ENTRY: &str = "@fragment fn fs_main(@builtin(position) p: vec4f) -> @location(0) vec4f {\n";

impl Params {
    /// A good starting point for sources that the shared defaults don't suit.
    pub(super) fn of(kind: Kind) -> Self {
        match kind {
            Lamps => Self { detail: 4, seed: 5, ..Default::default() },
            Scales => Self { detail: 4, rate_pct: 8, spread_pct: 400, threshold_pct: 20, ..Default::default() },
            _ => Self::default(),
        }
    }

    pub(super) fn validate(self) -> Result<(), String> {
        if !(10..=400).contains(&self.scale_pct)
            || !(-400..=400).contains(&self.rate_pct)
            || self.phase_deg > 360
            || !(3..=32).contains(&self.detail)
            || !(1..=64).contains(&self.block_px)
            || self.geometry > 3
            || self.spread_pct > 800
            || !(-100..=100).contains(&self.threshold_pct)
        {
            return Err("Procedural source parameter outside supported range".into());
        }
        Ok(())
    }

    pub(super) fn edit(&mut self, ui: &mut egui::Ui, kind: Kind) {
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::DragValue::new(&mut self.scale_pct)
                    .range(10..=400)
                    .prefix("Scale ")
                    .suffix("%"),
            );
            ui.add(
                egui::DragValue::new(&mut self.rate_pct)
                    .range(-400..=400)
                    .prefix("Rate ")
                    .suffix("%"),
            );
            ui.add(
                egui::DragValue::new(&mut self.phase_deg)
                    .range(0..=360)
                    .prefix("Phase ")
                    .suffix("°"),
            );
            if !matches!(kind, Circle | Box | Metaballs) {
                let label = match kind {
                    Polygon => "Sides ",
                    Harmonograph => "Ratio ",
                    Lamps => "Lamps ",
                    Agate => "Bands ",
                    _ => "Density ",
                };
                ui.add(
                    egui::DragValue::new(&mut self.detail)
                        .range(3..=32)
                        .prefix(label),
                );
            }
            if kind == PixelOsc {
                for (n, name) in ["Linear", "Radial", "Saddle", "Random"]
                    .into_iter()
                    .enumerate()
                {
                    ui.selectable_value(&mut self.geometry, n as u8, name);
                }
                ui.add(
                    egui::DragValue::new(&mut self.block_px)
                        .range(1..=64)
                        .prefix("Cell ")
                        .suffix(" px"),
                );
                ui.add(
                    egui::DragValue::new(&mut self.spread_pct)
                        .range(0..=800)
                        .prefix("Spread ")
                        .suffix("%"),
                );
                ui.add(
                    egui::DragValue::new(&mut self.threshold_pct)
                        .range(-100..=100)
                        .prefix("Threshold ")
                        .suffix("%"),
                );
            }
            if matches!(kind, Lamps | Scales) {
                let (label, hint) = if kind == Lamps {
                    ("Pulse ", "How much each lamp brightens with its gate: lanes 1 to 4 by default.")
                } else {
                    ("Colours ", "How much the cells differ in colour.")
                };
                ui.add(egui::DragValue::new(&mut self.spread_pct).range(0..=800).prefix(label).suffix("%")).on_hover_text(hint);
            }
            if kind == Scales {
                ui.add(egui::DragValue::new(&mut self.threshold_pct).range(0..=100).prefix("Gaps ").suffix("%"));
            }
            if matches!(kind, Noise | Fbm | Voronoi | Metaballs | Lamps | Scales | Agate)
                || (kind == PixelOsc && self.geometry == 3)
            {
                ui.add(egui::DragValue::new(&mut self.seed).prefix("Seed "));
            }
        });
    }

    // Only closed enum choices and bounded integers enter shader source.
    pub(super) fn shader(self, kind: Kind) -> String {
        let Self {
            scale_pct,
            rate_pct,
            phase_deg,
            detail,
            seed,
            block_px,
            geometry,
            spread_pct,
            threshold_pct,
        } = self;
        let mut wgsl = format!(
            r#"
const scale = {scale_pct}.0/100.0;
const rate = {rate_pct}.0/100.0;
const offset = {phase_deg}.0/360.0;
const detail = {detail}.0;
const seed = {seed}u;
const block = {block_px}.0;
const geometry = {geometry}u;
const spread = {spread_pct}.0/100.0;
const threshold = {threshold_pct}.0/100.0;
{COMMON}
"#
        );
        let field = match kind {
            Harmonograph => {
                wgsl.push_str(HARMONOGRAPH);
                return wgsl;
            }
            Oscillator => "oscillator",
            Rings => "rings",
            Grid => "grid",
            Noise => "noise",
            Fbm => "fractal",
            Voronoi => "voronoi",
            Circle => "circle",
            Box => "box_field",
            Polygon => "polygon",
            Metaballs => "metaballs",
            PixelOsc => "pixel_clock",
            Lamps => "lamps",
            Scales => "scales",
            Agate => "agate",
        };
        wgsl.push_str(FIELDS);
        wgsl.push_str(ENTRY);
        if matches!(kind, Lamps | Scales | Agate) {
            wgsl.insert_str(wgsl.len() - ENTRY.len(), MATERIALS);
            // Lamps answer the gates themselves, and matter keeps its density.
            wgsl.push_str(&format!("return vec4f({field}(coordinates(p.xy),clock()+phase()),1.0);\n}}"));
        } else if kind == PixelOsc {
            wgsl.push_str("return accent(pixel_clock(p.xy));\n}");
        } else {
            wgsl.push_str(&format!(
                "return accent({field}(coordinates(p.xy),clock()+phase()));\n}}"
            ));
        }
        wgsl
    }
}

impl Effect {
    pub(super) fn vertices(self) -> u32 {
        match self {
            Effect::Source(Harmonograph) => STROKE_VERTICES,
            Effect::Audio(kind) => kind.vertices(),
            _ => 3,
        }
    }
    pub(super) fn label(self) -> String {
        match self {
            Effect::Texture(kind) => kind.label().to_owned(),
            Effect::Field(kind) => kind.label().to_owned(),
            Effect::Audio(kind) => kind.label().to_owned(),
            Effect::Source(kind) => format!("{kind:?}"),
            Effect::TimeMachine => "Time machine".to_owned(),
            Effect::Media => "Media".to_owned(),
            other => format!("{other:?}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_settings_roundtrip_and_reject_bad_parameters() {
        let mut cfg = Settings::default();
        let old = serde_json::to_string(&cfg).unwrap();
        assert!(!old.contains("generators"));
        assert_eq!(serde_json::from_str::<Settings>(&old).unwrap(), cfg);
        for kind in ALL {
            cfg.passes[2].effect = Effect::Source(kind);
            cfg.generators[2].rate_pct = -123;
            cfg.generators[2].threshold_pct = -8;
            let json = serde_json::to_string(&cfg).unwrap();
            assert_eq!(serde_json::from_str::<Settings>(&json).unwrap(), cfg);
            validate_wgsl_contract(&cfg.generators[2].shader(kind)).unwrap();
        }
        cfg.passes[2].delay = MAX_DELAY;
        let plan = cfg.plan().unwrap();
        assert!((0..4).all(|bus| plan.ring(bus) <= 3), "unused routes should not grow history");
        cfg.passes[2].source = 4;
        assert!(cfg.plan().is_err());
        cfg.passes[2].source = 0;
        cfg.generators[2].block_px = 0;
        assert!(cfg.plan().is_err());
    }

    #[test]
    #[ignore = "requires a wgpu adapter"]
    fn source_pixels_animate_and_replay() {
        let rs = crate::gpu_view::tests::headless_render_state();
        let (width, height) = (256, 144);
        let mut gpu = GpuPingPong::new(&rs, width, height);
        let mut cfg = Settings {
            width,
            height,
            output: 0,
            ..Default::default()
        };
        for p in &mut cfg.passes[1..] {
            p.effect = Effect::Copy;
            p.source = 0;
            p.delay = 0;
        }
        for (kind, half_float) in ALL.into_iter().flat_map(|k| [(k, false), (k, true)]) {
            cfg.half_float = half_float;
            cfg.passes[0].effect = Effect::Source(kind);
            gpu.graph = Some(Graph::new(&gpu, cfg.clone(), FEEDBACK_SHADER_WGSL).unwrap());
            let mut render = |frame_index, z_norm| {
                gpu.step(
                    &VisualUniforms {
                        width: width as f32,
                        height: height as f32,
                        frame_index,
                        z_norm,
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
                let pixels = read.buffer.slice(..).get_mapped_range().to_vec();
                read.buffer.unmap();
                pixels
            };
            let first = render(0, 0.0);
            assert!(first != render(0, 0.45), "{kind:?} ignores Zoom");
            assert!(
                first.chunks_exact(4).any(|v| v != &first[..4]),
                "{kind:?} is flat"
            );
            assert!(first != render(37, 0.0), "{kind:?} is static");
            assert!(first == render(0, 0.0), "{kind:?} depends on history");
            if kind == PixelOsc {
                for y in 0..height {
                    for x in 0..width {
                        let a = ((y * width + x) * 4) as usize;
                        let b = (((y / 5 * 5) * width + x / 5 * 5) * 4) as usize;
                        assert_eq!(&first[a..a + 4], &first[b..b + 4]);
                    }
                }
            }
        }
    }
}
