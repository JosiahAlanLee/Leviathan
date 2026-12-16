//! Chladni pass settings. The plate rocks with the beat, turns with the ByteBus high
//! nibble and swirls its feedback trail. Sway scales that automatic rotation, because a
//! whole frame that rocks and turns makes many viewers motion sick.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Params {
    /// Automatic rotation in percent: 100 is the built-in shader exactly, 0 holds the
    /// plate still apart from the Roll lane.
    sway: u16,
}

impl Default for Params {
    fn default() -> Self {
        Self { sway: 100 }
    }
}

pub(super) fn defaults(v: &[Params; BUSES]) -> bool {
    v.iter().all(|p| *p == Params::default())
}

impl Params {
    pub(super) fn validate(self) -> Result<(), String> {
        if self.sway > 200 {
            return Err("Chladni sway out of range".into());
        }
        Ok(())
    }
    pub(super) fn shader(self) -> String {
        leviathan_gpu::chladni_feedback_shader(f32::from(self.sway) / 100.0)
    }
    pub(super) fn edit(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.add(
                egui::DragValue::new(&mut self.sway)
                    .range(0..=200)
                    .prefix("Sway ")
                    .suffix("%"),
            )
            .on_hover_text(
                "How far the plate rocks with the beat and turns with the ByteBus. \
                 0 holds it still; the Roll lane still applies.",
            );
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sway_defaults_validates_and_round_trips() {
        let mut cfg = Settings::default();
        let legacy = serde_json::to_string(&cfg).unwrap();
        assert!(!legacy.contains("chladni"));
        assert_eq!(cfg.chladni[2].shader(), leviathan_gpu::CHLADNI_FEEDBACK_SHADER_WGSL);
        cfg.chladni[2].sway = 0;
        let saved = serde_json::to_string(&cfg).unwrap();
        assert!(saved.contains(r#""chladni":[{"sway":100},{"sway":100},{"sway":0},{"sway":100}]"#));
        assert_eq!(serde_json::from_str::<Settings>(&saved).unwrap(), cfg);
        assert!(cfg.chladni[2].shader().contains("const CHLADNI_SWAY: f32 = 0.0;"));
        assert!(cfg.plan().is_ok());
        cfg.chladni[2].sway = 201;
        assert!(cfg.plan().is_err());
        assert!(serde_json::from_str::<Params>(r#"{"sway":50,"spin":1}"#).is_err());
    }

    fn plate(sway: u16, beat: f32) -> Vec<u8> {
        let rs = crate::gpu_view::tests::headless_render_state();
        let mut gpu = GpuPingPong::new(&rs, 160, 90);
        let mut cfg = Settings { width: 160, height: 90, output: 0, ..Default::default() };
        cfg.passes[0] = Pass { effect: Effect::Chladni, source: 0, delay: 1 };
        cfg.chladni[0].sway = sway;
        let mut graph = Graph::new(&gpu, cfg, FEEDBACK_SHADER_WGSL).unwrap();
        graph.clear(&rs);
        gpu.graph = Some(graph);
        let u = VisualUniforms { width: 160., height: 90., beat, byte_mask: 0xf0, ..Default::default() };
        gpu.step(&u, &AudioUniforms::default(), &Default::default(), None, Some(Default::default()));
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
    fn sway_scales_the_plate_rotation() {
        // Beat 1 rocks the plate by 0.18 rad and the high nibble turns it by 0.175 rad.
        assert!(plate(100, 1.0) != plate(0, 1.0));
        assert!(plate(0, 1.0) != plate(50, 1.0));
        // Equal settings render equal frames, so the differences come from the sway.
        assert!(plate(0, 1.0) == plate(0, 1.0));
    }
}
