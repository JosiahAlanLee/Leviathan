//! Shared visual envelopes are evaluated at presentation time from the song clock.
pub(crate) mod timeline;
use eframe::egui::{self, Color32};
use leviathan_core::{ChainOverrides, CvFrame, Pattern, PatternChain};
use leviathan_gpu::{visual_control::VISUAL_PARAMETERS, VisualUniforms};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
enum Shape {
    #[default]
    Linear,
    Smooth,
    Cut,
    Late,
    Early,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Curve {
    parameter: u16,
    from: u8,
    to: u8,
    shape: Shape,
}
impl Default for Curve {
    fn default() -> Self {
        Self {
            parameter: 0,
            from: 0,
            to: 100,
            shape: Shape::Linear,
        }
    }
}
impl Curve {
    fn sample(self, t: f32) -> f32 {
        let t = t.clamp(0., 1.);
        let x = match self.shape {
            Shape::Linear => t,
            Shape::Smooth => t * t * (3. - 2. * t),
            Shape::Cut => {
                if t < 0.5 {
                    0.
                } else {
                    1.
                }
            }
            Shape::Late => t * t,
            Shape::Early => t * (2. - t),
        };
        (self.from as f32 + (self.to as f32 - self.from as f32) * x) * 0.01
    }
    fn draw(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            let label = VISUAL_PARAMETERS
                .iter()
                .find(|p| p.id == self.parameter)
                .map_or("Off", |p| p.label);
            egui::ComboBox::from_id_salt("target")
                .selected_text(label)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.parameter, 0, "Off");
                    for p in VISUAL_PARAMETERS {
                        ui.selectable_value(&mut self.parameter, p.id, p.label);
                    }
                });
            if self.parameter == 0 {
                return;
            }
            for (title, v) in [("From ", &mut self.from), ("To ", &mut self.to)] {
                ui.add(
                    egui::DragValue::new(v)
                        .prefix(title)
                        .suffix("%")
                        .range(0..=100),
                );
            }
            egui::ComboBox::from_id_salt("shape")
                .selected_text(format!("{:?}", self.shape))
                .show_ui(ui, |ui| {
                    for s in [
                        Shape::Linear,
                        Shape::Smooth,
                        Shape::Cut,
                        Shape::Early,
                        Shape::Late,
                    ] {
                        ui.selectable_value(&mut self.shape, s, format!("{s:?}"));
                    }
                });
            if ui.small_button("Reverse").clicked() {
                std::mem::swap(&mut self.from, &mut self.to);
            }
        });
    }
}
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Scene {
    name: String,
    lanes: [Curve; 2],
}
#[derive(Clone, Default, Serialize, Deserialize)]
pub(crate) struct Bank(Box<[Scene; 16]>);
#[derive(Default)]
pub(crate) struct Curves([[Curve; 2]; 16]);
impl Curves {
    fn get(&self, cv: &CvFrame) -> Option<&[Curve; 2]> {
        self.0.get(usize::from(cv.scene.checked_sub(1)?))
    }
    pub fn has_byte(&self, cv: &CvFrame) -> bool {
        self.get(cv)
            .is_some_and(|s| s.iter().any(|c| c.parameter == 10))
    }
    pub fn apply(&self, cv: &CvFrame, mut u: VisualUniforms) -> VisualUniforms {
        if let Some(lanes) = self.get(cv) {
            for c in lanes {
                let x = c.sample(cv.scene_phase);
                match c.parameter {
                    1 => u.z_norm = x,
                    2 => u.roll_rad = (2. * x - 1.) * std::f32::consts::PI,
                    3 => u.feedback_norm = x * 0.98,
                    4..=7 => u.gate_energy[usize::from(c.parameter - 4)] = x,
                    8..=9 => u.pitch_norm[usize::from(c.parameter - 8)] = 10. * x - 5.,
                    10 => u.byte_mask = (x * 255.).round() as u32,
                    _ => {}
                }
            }
        }
        u
    }
}
impl Bank {
    pub fn empty(&self) -> bool {
        self.0.iter().all(|s| s == &Scene::default())
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.0.iter().any(|s| {
            s.name.chars().count() > 32
                || s.lanes
                    .iter()
                    .any(|l| l.parameter > 10 || l.from > 100 || l.to > 100)
        }) {
            return Err("Invalid visual scene name or curve".into());
        }
        Ok(())
    }
    pub fn curves(&self) -> Curves {
        Curves(std::array::from_fn(|i| self.0[i].lanes))
    }
    fn label(&self, id: u8) -> String {
        if id == 0 {
            return "Pattern".into();
        }
        let name = &self.0[id as usize - 1].name;
        format!("S{id:02} {name}")
    }
    pub fn draw(
        &mut self,
        ui: &mut egui::Ui,
        patterns: &[Pattern],
        chain: &PatternChain,
        selected: usize,
        editable: bool,
        bpm: f64,
    ) -> Option<(usize, ChainOverrides)> {
        let count = chain.as_slice().len();
        let sel = selected.min(count.checked_sub(1)?);
        let beats = |i| {
            patterns
                .get(chain.as_slice()[i] as usize)
                .map_or(0., |p| p.duration_beats())
                * f64::from(chain.entry_overrides(i).unwrap_or_default().repeats)
        };
        let secs = |b: f64| b * 60. / bpm.max(1.);
        let colors = [
            Color32::from_rgb(88, 214, 210),
            Color32::from_rgb(247, 177, 92),
        ];
        let before = chain.entry_overrides(sel)?;
        let mut entry = before;
        let start: f64 = (0..sel).map(beats).sum();
        ui.add_enabled_ui(editable,|ui|{
 ui.horizontal_wrapped(|ui|{
 ui.monospace(format!("Entry {:02}   {:.2} s + {:.2} s",sel+1,secs(start),secs(beats(sel))));
 ui.add(egui::DragValue::new(&mut entry.repeats).prefix("Plays ").range(1..=leviathan_core::MAX_PASSES));
 entry.fill_every=entry.fill_every.min(entry.repeats);
 egui::ComboBox::from_id_salt("scene-select").selected_text(self.label(entry.scene)).show_ui(ui,|ui|{
 for i in 0..=16{ui.selectable_value(&mut entry.scene,i,self.label(i));}
 });
 });
 if entry.scene!=0{
 let slot=entry.scene as usize-1;
 let uses=(0..count).filter(|&i|i!=sel&&chain.entry_overrides(i).unwrap().scene==entry.scene).count();
 let s=&mut self.0[slot];
 ui.horizontal_wrapped(|ui|{
 ui.add(egui::TextEdit::singleline(&mut s.name).hint_text("Name this scene").char_limit(32).desired_width(160.));
 ui.small(format!("Shared slot · {} entries · edits affect all uses",uses+1));
 });
 for (i,c) in s.lanes.iter_mut().enumerate(){ui.push_id(i,|ui|{
 ui.horizontal_wrapped(|ui|{ui.colored_label(colors[i],format!("● {}",i+1));c.draw(ui);});
 });}
 if s.lanes[0].parameter!=0&&s.lanes[0].parameter==s.lanes[1].parameter{ui.colored_label(colors[1],"Lane 2 overrides lane 1 on this target.");}
 ui.small("Envelopes span all plays. Match the Scene transition progress target to animate a blend. Pattern restores tracker controls.");
 }
 });
        (entry != before).then_some((sel, entry))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scene_curve_crosses_repeats_and_resets_on_next_entry() {
        use leviathan_core::{EngineConfig, LaunchTarget, SongPlayer};
        let mut p = SongPlayer::new(EngineConfig {
            sample_rate: 192.,
            bpm: 60.,
            ..Default::default()
        });
        let patterns = [Pattern {
            length: 4,
            ..Default::default()
        }];
        let mut chain = PatternChain::default();
        assert!(chain.push_with_overrides(
            0,
            ChainOverrides {
                scene: 1,
                repeats: 2,
                ..Default::default()
            }
        ));
        chain.push(0);
        p.set_chain(chain);
        p.launch(LaunchTarget::Chain, 1);
        p.evaluator.playing = true;
        let mut bank = Bank::default();
        bank.0[0].name = "Flood".into();
        bank.0[0].lanes[0] = Curve {
            parameter: 6,
            shape: Shape::Smooth,
            ..Default::default()
        };
        bank.0[0].lanes[1] = Curve {
            parameter: 10,
            from: 100,
            to: 0,
            ..Default::default()
        };
        let bank: Bank = serde_json::from_slice(&serde_json::to_vec(&bank).unwrap()).unwrap();
        let curves = bank.curves();
        for i in 0..=384 {
            let (cv, _) = p.step_sample(&patterns);
            let u = curves.apply(
                &cv,
                VisualUniforms {
                    z_norm: 0.7,
                    ..Default::default()
                },
            );
            assert_eq!(u.z_norm, 0.7);
            if i == 192 {
                assert_eq!(cv.scene, 1);
                assert!((u.gate_energy[2] - 0.5).abs() < 0.001);
                assert_eq!(u.byte_mask, 128);
            }
            if i == 384 {
                assert_eq!(cv.scene, 0);
                assert_eq!(u.byte_mask, 0);
            }
        }
    }
    #[test]
    fn scene_validation_and_narrow_editor() {
        let mut bank = Bank::default();
        assert!(bank.empty());
        bank.0[0].lanes[0].parameter = 11;
        assert!(bank.validate().is_err());
        bank.0[0].lanes[0].parameter = 6;
        let ctx = egui::Context::default();
        let mut chain = PatternChain::default();
        for _ in 0..64 {
            chain.push_with_overrides(
                0,
                ChainOverrides {
                    scene: 1,
                    ..Default::default()
                },
            );
        }
        for width in [380., 1150.] {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 640.),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let mut score = timeline::State::default();
                        let graph = Box::new(leviathan_dsp::patchbay::PatchGraph::default());
                        assert!(score.draw(ui, &[Pattern::default()], &chain, Default::default(),
                            true, 112., 0., &bank, timeline::Sources {
                                graph: &graph,
                                patches: &leviathan_dsp::default_lane_patches(),
                                gestures: &Vec::new(),
                            }).is_none());
                        assert!(bank
                            .draw(
                                ui,
                                &[Pattern::default()],
                                &chain,
                                0,
                                true,
                                112.,
                            )
                            .is_none());
                        assert!(ui.min_rect().width() <= width);
                    });
                },
            );
        }
    }
}
