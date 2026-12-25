//! Studio routing, output transitions and row-based visual locks.
use super::*;
use crate::tracker_edit::EditHistory;
use leviathan_core::control::{ControlCell, ControlLane, ControlOp, ControlSource, ControlTarget};
use leviathan_core::Pattern;
use leviathan_gpu::visual_control::VISUAL_PARAMETERS;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Style {
    Off,
    Fade,
    Wipe,
    Iris,
    Luma,
    Cut,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Transition {
    style: Style,
    destination: usize,
    parameter: u16,
}
impl Default for Transition {
    fn default() -> Self {
        Self {
            style: Style::Off,
            destination: 1,
            parameter: 6,
        }
    }
}
impl Transition {
    pub(super) fn is_default(&self) -> bool {
        *self == Self::default()
    }
    pub(super) fn validate(self, buses: usize) -> Result<(), String> {
        if (self.style != Style::Off && self.destination >= buses) || !(1..=10).contains(&self.parameter) {
            return Err("Invalid visual transition".into());
        }
        Ok(())
    }
    /// Keep the destination inside a graph that has lost buses.
    pub(super) fn fit(&mut self, buses: usize) {
        if self.destination >= buses {
            self.destination = 0;
        }
    }
    pub(super) fn target(self, output: usize) -> usize {
        if self.style == Style::Off {
            output
        } else {
            self.destination
        }
    }
    pub(super) fn edit(&mut self, ui: &mut egui::Ui, output: usize, buses: usize) {
        ui.horizontal_wrapped(|ui| {
            use Style::*;
            ui.label("Transition");
            for style in [Off, Fade, Wipe, Iris, Luma, Cut] {
                ui.selectable_value(&mut self.style, style, format!("{style:?}"));
            }
        });
        if self.style == Style::Off {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("{} →", LABELS[output]));
            for (i, name) in LABELS.iter().enumerate().take(buses) {
                ui.selectable_value(&mut self.destination, i, *name);
            }
            ui.label("Progress");
            picker(ui, &mut self.parameter);
        });
        if output == self.destination {
            ui.small("Choose a different destination for a visible transition.");
        }
    }
    pub(super) fn shader(self) -> String {
        let weight = match self.style {
            Style::Off => return TRANSFER.into(),
            Style::Fade => "t",
            Style::Cut => "step(0.5,t)",
            Style::Wipe => "step(uv.x,t)",
            Style::Iris => "step(length(uv-0.5)*1.414214,t)",
            Style::Luma => "smoothstep(luma(b.rgb)-0.04,luma(b.rgb)+0.04,t)",
        };
        let lane = match self.parameter {
            1 => "u.zoom",
            2 => "0.5+u.roll/TAU",
            3 => "u.feedback/0.98",
            4 => "u.gates.x",
            5 => "u.gates.y",
            6 => "u.gates.z",
            7 => "u.gates.w",
            8 => "0.5+u.pitch.x*0.1",
            9 => "0.5+u.pitch.y*0.1",
            10 => "f32(u.word&255u)/255.0",
            _ => unreachable!(),
        };
        format!(
            r#"{helpers}
@fragment fn fs_main(@builtin(position) p:vec4f)->@location(0) vec4f {{
 let uv=p.xy/vec2f(textureDimensions(primary_image));
 let a=textureLoad(primary_image,vec2i(p.xy),0);
 let b=textureLoad(auxiliary_image,vec2i(p.xy),0);
 let t=clamp({lane},0.0,1.0);
 if t<=0.0 {{return a;}}
 if t>=1.0 {{return b;}}
 return mix(a,b,{weight});
}}"#,
            helpers = leviathan_gpu::PROCESS_WGSL
        )
    }
}

/// A visual parameter's value from 0 to 1, as the transition's shader reads it.
pub(super) fn lane_unit(id: u16, u: &VisualUniforms) -> f32 {
    let value = match id {
        1 => u.z_norm,
        2 => 0.5 + u.roll_rad / std::f32::consts::TAU,
        3 => u.feedback_norm / 0.98,
        4..=7 => u.gate_energy[usize::from(id - 4)],
        8 | 9 => 0.5 + u.pitch_norm[usize::from(id - 8)] * 0.1,
        10 => (u.byte_mask & 255) as f32 / 255.0,
        _ => 0.0,
    };
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

pub(super) fn picker(ui: &mut egui::Ui, id: &mut u16) {
    egui::ComboBox::from_id_salt("visual scalar")
        .selected_text(VISUAL_PARAMETERS[usize::from(*id - 1)].label)
        .show_ui(ui, |ui| {
            for d in VISUAL_PARAMETERS {
                ui.selectable_value(id, d.id, d.label);
            }
        });
}

impl Settings {
    /// Visible inputs in diagram order. Procedural sources have no main cable.
    pub(super) fn input_routes(&self, i: usize) -> [Option<Route>; 3] {
        let p = &self.passes[i];
        let main =
            uses_input(p.effect, self.textures[i], self.fields[i], &self.meshes[i]).then_some((p.source, p.delay));
        let (aux, matte) = match p.effect {
            Effect::Process => (self.processors[i].route(), None),
            Effect::Matte => self.mattes[i].routes(),
            Effect::Flow => (flow::Params::route(*p), None),
            Effect::Smear => (self.smears[i].route(), None),
            Effect::Lookup => (self.lookups[i].route(), None),
            Effect::Remap => (self.remaps[i].route(), None),
            Effect::TimeMachine => (self.times[i].route(), None),
            Effect::Light => self.lights[i].routes(),
            _ => (None, None),
        };
        [main, aux, matte]
    }
}

pub(crate) struct Studio {
    pub(super) inspector: inspector::Inspector,
    pub open: bool,
    pub(super) selected: usize,
    tracing: bool,
    pub(super) parameter: u16,
    value: f32,
    beats: f32,
    status: String,
}
impl Default for Studio {
    fn default() -> Self {
        Self {
            open: false,
            inspector: Default::default(),
            selected: 0,
            tracing: false,
            parameter: 6,
            value: 1.0,
            beats: 4.0,
            status: String::new(),
        }
    }
}

impl Studio {
    // Select a matching row lane or a pristine slot. Never repurpose a note
    // lane, phrase, disabled assignment or a lane with dormant edits.
    fn write(
        &self,
        pattern: &mut Pattern,
        history: &mut EditHistory,
        row: usize,
        op: ControlOp,
    ) -> Result<bool, &'static str> {
        let target = ControlTarget::Visual {
            parameter: self.parameter,
        };
        let lanes = &pattern.controls.lanes;
        let index = lanes
            .iter()
            .position(|l| l.enabled && l.target == target)
            .or_else(|| lanes.iter().position(|l| *l == ControlLane::default()))
            .ok_or("No free control lane")?;
        let lane = &lanes[index];
        if lane.source != ControlSource::Rows || lane.phrase.is_some() {
            return Err("Edit the existing note or phrase binding in Controls.");
        }
        let mut cell = ControlCell {
            op,
            ..Default::default()
        };
        if op.has_value() {
            cell.value = self.value;
        }
        if op.uses_beats() {
            cell.beats = self.beats;
        }
        if !cell.is_valid() {
            return Err("Invalid visual lock");
        }
        if lane.cells[row] == cell {
            return Ok(false);
        }
        history.record_before_edit(pattern);
        let lane = &mut pattern.controls.lanes[index];
        lane.enabled = true;
        lane.target = target;
        lane.cells[row] = cell;
        Ok(true)
    }
    fn lock_bar(
        &mut self,
        ui: &mut egui::Ui,
        pattern: &mut Pattern,
        history: &mut EditHistory,
        row: usize,
        morph: &mut crate::morph_ui::MorphUiState,
    ) -> bool {
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            ui.strong(format!("Row {row:02X}"));
            picker(ui, &mut self.parameter);
            let d = VISUAL_PARAMETERS[usize::from(self.parameter - 1)];
            self.value = self.value.clamp(d.min, d.max);
            ui.add(
                egui::DragValue::new(&mut self.value)
                    .speed((d.max - d.min) / 150.0)
                    .range(d.min..=d.max)
                    .suffix(d.unit),
            );
            ui.add(
                egui::DragValue::new(&mut self.beats)
                    .range(0.01..=256.0)
                    .suffix(" beats"),
            );
            for op in [
                ControlOp::Set,
                ControlOp::Ramp,
                ControlOp::Return,
                ControlOp::Empty,
            ] {
                let label = if op == ControlOp::Empty {
                    "Clear".into()
                } else {
                    format!("{op:?}")
                };
                if ui.button(label).clicked() {
                    match self.write(pattern, history, row, op) {
                        Ok(done) => {
                            changed = done;
                            self.status.clear();
                        }
                        Err(e) => self.status = e.into(),
                    }
                }
            }
            if ui.button("Morph A/B").clicked() {
                morph.open = true;
                morph.picker_group = crate::morph_ui::TargetGroup::Visual;
                morph.picker_param = self.parameter;
            }
        });
        if !self.status.is_empty() {
            ui.label(&self.status);
        }
        if let Some(l) = pattern.controls.lanes.iter().find(|l| {
            l.enabled
                && l.target
                    == ControlTarget::Visual {
                        parameter: self.parameter,
                    }
        }) {
            ui.small(format!(
                "Current cell  {}",
                crate::control_ui::cell_label(l.cells[row])
            ));
        }
        changed
    }
    pub(super) fn diagram(&mut self, ui: &mut egui::Ui, cfg: &mut Settings) {
        let n = cfg.passes.len();
        // A project with fewer buses may have been loaded since the last selection.
        self.selected = self.selected.min(n - 1);
        let mut reveal = false;
        ui.toggle_value(&mut self.tracing, "Trace draft paths")
            .on_hover_text("Follow configured cables from the selected bus. The inspector traces the applied graph separately.");
        if self.tracing {
            if let Some(bus) = trace::Trace::new(cfg, self.selected).summary(ui, cfg) {
                self.selected = bus;
                reveal = true;
            }
        }
        // Each bus's edges get their own lane above (main) and below (auxiliary, matte)
        // the row of nodes; lanes pack closer as buses are added.
        let spacing = if n <= 4 { 11.0 } else { (44.0 / (n - 1) as f32).max(5.0) };
        let height = 52.0 + 2.0 * (22.0 + spacing * (n.max(4) - 1) as f32);
        // Past about eight buses the row scrolls rather than squeezing the nodes.
        let width = ui.available_width().max(400.0).max(n as f32 * 96.0);
        egui::ScrollArea::horizontal().id_salt("bus diagram").show(ui, |ui| self.draw_diagram(ui, cfg, width, height, spacing, reveal));
        if self.tracing {
            ui.small("Pink cables form loops. Negative numbers show ticks back. H marks local history. Main above, auxiliary and matte (m) below.");
        } else {
            ui.small("Select a bus to edit its wiring. Main above, auxiliary and matte (m) below. Amber paths read previous ticks.");
        }
    }

    fn draw_diagram(&mut self, ui: &mut egui::Ui, cfg: &Settings, width: f32, height: f32, spacing: f32, reveal: bool) {
        let trace = self.tracing.then(|| trace::Trace::new(cfg, self.selected));
        let n = cfg.passes.len();
        let (r, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
        let nodes: Vec<egui::Rect> = (0..n)
            .map(|i| {
                egui::Rect::from_center_size(
                    egui::pos2(r.left() + width * (i as f32 + 0.5) / n as f32, r.center().y),
                    egui::vec2(width / n as f32 - 10.0, 52.0),
                )
            })
            .collect();
        let painter = ui.painter();
        for i in 0..cfg.passes.len() {
            let [main, aux, matte] = cfg.input_routes(i);
            // A matte edge runs just below the auxiliary one and is marked "m".
            for (route, sign, lane) in [(main, -1.0, 0.0), (aux, 1.0, 0.0), (matte, 1.0, 5.0)] {
                // A route to a removed bus has nothing to draw from; plan() names it.
                let Some((source, delay)) = route else { continue };
                let Some(from) = nodes.get(source) else {
                    continue;
                };
                let start = from.center() + egui::vec2(16.0 + lane, 26.0 * sign);
                let end = nodes[i].center() + egui::vec2(-16.0 + lane, 26.0 * sign);
                let y = start.y + sign * (12.0 + spacing * i as f32 + lane);
                let colour = if delay > 0 {
                    egui::Color32::from_rgb(244, 177, 85)
                } else {
                    egui::Color32::from_rgb(68, 207, 190)
                };
                let stroke = trace.as_ref().map_or(egui::Stroke::new(1.5_f32, colour), |t| t.edge(source, i, delay));
                let colour = stroke.color;
                painter.line_segment([start, egui::pos2(start.x, y)], stroke);
                painter.line_segment([egui::pos2(start.x, y), egui::pos2(end.x, y)], stroke);
                let tip = egui::pos2(end.x, y);
                painter.arrow(tip, end - tip, stroke);
                let mark = if lane > 0.0 { "m" } else { "" };
                if delay > 0 || lane > 0.0 {
                    let delay = if delay > 0 { format!("−{delay}") } else { String::new() };
                    painter.text(
                        tip + egui::vec2(3.0, sign * 7.0),
                        egui::Align2::LEFT_CENTER,
                        format!("{mark}{delay}"),
                        egui::FontId::monospace(10.0),
                        colour,
                    );
                }
            }
        }
        for (i, node) in nodes.iter().enumerate() {
            if reveal && i == self.selected {
                ui.scroll_to_rect(*node, Some(egui::Align::Center));
            }
            let label = format!(
                "{}{}{}\n{}",
                LABELS[i],
                if i == cfg.output { " · OUT" } else { "" },
                if self.tracing && cfg.local_history(i) { " · H" } else { "" },
                cfg.passes[i].effect.label()
            );
            let mut button = egui::Button::new(label).selected(i == self.selected);
            if let Some(t) = &trace {
                button = button.stroke(egui::Stroke::new(2.0_f32, t.node(i)));
            }
            if ui
                .put(*node, button)
                .clicked()
            {
                self.selected = i;
            }
        }
    }
}

impl FeedbackViewport {
    pub(crate) fn studio_window(
        &mut self,
        ctx: &egui::Context,
        preview: Option<egui::TextureId>,
        saved: &mut Option<Box<Settings>>,
        pattern: &mut Pattern,
        history: &mut EditHistory,
        row: usize,
        morph: &mut crate::morph_ui::MorphUiState,
    ) -> bool {
        self.bus_inspector(ctx);
        let mut open = self.studio.open;
        if !open {
            return false;
        }
        let mut changed = false;
        egui::Window::new("Visual Patch Studio")
            .open(&mut open)
            .default_width(620.0)
            .vscroll(true)
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if let Some(id) = preview {
                        ui.add(crate::gpu_view::picture(id, egui::vec2(224.0, 126.0)));
                    }
                    ui.vertical(|ui| {
                        ui.label("Live output · routing edits take effect on Apply");
                        if ui.selectable_label(self.studio.inspector.open, "Inspect buses")
                            .on_hover_text("Preview the applied buses and their inputs without switching the projector.")
                            .clicked()
                        {
                            self.studio.inspector.toggle(self.studio.selected);
                        }
                        if ui.button("Model studio").clicked() {
                            self.modeler.launch(self.studio.selected);
                        }
                        if ui.button("Revert draft").clicked() {
                            self.graph_draft = (saved.is_some(), saved.as_deref().cloned().unwrap_or_default());
                        }
                        if ui.button("Use transition lane").clicked() {
                            self.studio.parameter = self.graph_draft.1.transition.parameter;
                        }
                    });
                });
                self.edit_graph(ui, saved, true);
                if let Some(e) = &self.graph_error {
                    ui.colored_label(egui::Color32::LIGHT_RED, e);
                }
                ui.separator();
                ui.push_id("lock", |ui| {
                    changed = self.studio.lock_bar(ui, pattern, history, row, morph)
                });
            });
        self.studio.open = open;
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn row_locks_reuse_target_and_undo_without_taking_over_notes() {
        let s = Studio::default();
        let mut p = Pattern::default();
        let mut h = EditHistory::default();
        assert!(s.write(&mut p, &mut h, 7, ControlOp::Set).unwrap());
        assert!(!s.write(&mut p, &mut h, 7, ControlOp::Set).unwrap());
        assert!(s.write(&mut p, &mut h, 8, ControlOp::Ramp).unwrap());
        assert!(p.controls.is_valid());
        assert_eq!(p.controls.lanes[0].cells[8].beats, 4.0);
        assert!(h.undo(&mut p, &mut 120.0));
        assert_eq!(p.controls.lanes[0].cells[8].op, ControlOp::Empty);
        p.controls.lanes[0].source = ControlSource::Notes(0);
        assert!(s.write(&mut p, &mut h, 8, ControlOp::Return).is_err());
    }
    #[test]
    fn settings_and_transition_validation() {
        let mut cfg = Settings::default();
        assert!(!serde_json::to_string(&cfg).unwrap().contains("transition"));
        cfg.transition.style = Style::Fade;
        let bytes = serde_json::to_vec(&cfg).unwrap();
        assert_eq!(serde_json::from_slice::<Settings>(&bytes).unwrap(), cfg);
        cfg.transition.destination = 4;
        assert!(cfg.plan().is_err());
        cfg.transition.destination = 0;
        cfg.transition.parameter = 0;
        assert!(cfg.plan().is_err());
    }
    #[test]
    #[ignore = "requires a wgpu adapter"]
    fn transition_endpoints_and_fade_reach_optical_output() {
        let rs = crate::gpu_view::tests::headless_render_state();
        let mut gpu = GpuPingPong::new(&rs, 64, 36);
        let mut cfg = Settings {
            width: 64,
            height: 36,
            output: 0,
            ..Default::default()
        };
        cfg.passes[1] = Pass {
            effect: Effect::Copy,
            source: 3,
            delay: 1,
        };
        cfg.passes[3] = Pass {
            effect: Effect::Copy,
            source: 3,
            delay: 1,
        };
        let white = TRANSFER.replace("return value;", "return vec4f(1.0);");
        for style in [
            Style::Fade,
            Style::Wipe,
            Style::Luma,
            Style::Iris,
            Style::Cut,
        ] {
            cfg.transition.style = style;
            let mut g = Graph::new(&gpu, cfg.clone(), &white).unwrap();
            g.clear(&rs);
            gpu.graph = Some(g);
            for t in [0.0, 0.5, 1.0] {
                gpu.step(
                    &VisualUniforms {
                        gate_energy: [0.0, 0.0, t, 0.0],
                        ..Default::default()
                    },
                    &Default::default(),
                    &Default::default(),
                    None,
                    Some(Default::default()),
                );
                let _ = rs.device.poll(wgpu::Maintain::Wait);
                let read = gpu.optical_readback.as_mut().unwrap();
                read.pending.take().unwrap().1.recv().unwrap().unwrap();
                let bytes = read.buffer.slice(..).get_mapped_range();
                if t != 0.5 || style == Style::Fade {
                    assert!(bytes
                        .chunks_exact(4)
                        .all(|p| p[0].abs_diff(((1.0 - t) * 255.0) as u8) <= 1));
                }
                drop(bytes);
                read.buffer.unmap();
            }
        }
    }
}
