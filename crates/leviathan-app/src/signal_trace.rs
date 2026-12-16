// SPDX-License-Identifier: BSD-3-Clause
//! Structural tracing only. Cables describe possible paths, not signal levels.
use crate::{patch_studio_ui::PatchLayoutMode, ui_style, LeviathanApp};
use eframe::egui;
use leviathan_core::{
    control::{ControlSource, ControlTarget},
    rack_routing::LaneInput,
};
use leviathan_dsp::patchbay::{
    PatchCable, PatchDest as Dst, PatchGraph, PatchSource as Src, MAX_PATCH_CABLES,
};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Mode {
    #[default]
    Off,
    Lane,
    Module,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Root {
    Lane(u8),
    Module(u16),
}

impl Mode {
    pub(super) fn root(self, lane: usize, node: Option<u16>) -> Option<Root> {
        match self {
            Self::Off => None,
            Self::Lane => Some(Root::Lane(lane as u8)),
            Self::Module => node.map(Root::Module),
        }
    }
}

fn source(s: Src) -> Option<Root> {
    match s {
        Src::LaneAudio(n) | Src::LaneGate(n) | Src::LanePitch(n) | Src::LaneVel(n) => {
            Some(Root::Lane(n))
        }
        Src::NodeOut { node_id, .. } => Some(Root::Module(node_id)),
        _ => None,
    }
}
fn dest(d: Dst) -> Option<Root> {
    match d {
        Dst::LaneAudioReturn(n)
        | Dst::LanePitchMod(n)
        | Dst::LaneGateOverride(n)
        | Dst::LaneByteBus(n) => Some(Root::Lane(n)),
        Dst::NodeIn { node_id, .. } => Some(Root::Module(node_id)),
        _ => None,
    }
}

pub(super) struct Trace {
    upstream: [bool; MAX_PATCH_CABLES],
    downstream: [bool; MAX_PATCH_CABLES],
}
fn cables(graph: &PatchGraph) -> &[PatchCable] {
    &graph.cables[..usize::from(graph.cable_count).min(MAX_PATCH_CABLES)]
}

impl Trace {
    pub(super) fn new(graph: &PatchGraph, root: Root) -> Self {
        // Keep the two searches independent so a shared mixer doesn't pull in
        // its sibling inputs. Stop at the rails. Visit feedback loops once.
        let walk = |forward: bool| {
            let mut marks = [false; MAX_PATCH_CABLES];
            let mut queue = vec![root];
            let mut index = 0;
            while index < queue.len() {
                let current = queue[index];
                index += 1;
                for (i, c) in cables(graph).iter().enumerate() {
                    let (from, to) = if forward {
                        (source(c.source), dest(c.dest))
                    } else {
                        (dest(c.dest), source(c.source))
                    };
                    // A return to the root is already an endpoint of the opposite walk.
                    if from != Some(current) || (current != root && to == Some(root)) {
                        continue;
                    }
                    marks[i] = true;
                    if let Some(next @ Root::Module(id)) = to {
                        if graph.node_index(id).is_some() && !queue.contains(&next) {
                            queue.push(next);
                        }
                    }
                }
            }
            marks
        };
        Self {
            upstream: walk(false),
            downstream: walk(true),
        }
    }

    pub(super) fn contains(&self, i: usize) -> bool {
        self.upstream[i] || self.downstream[i]
    }
    pub(super) fn includes_node(&self, g: &PatchGraph, id: u16) -> bool {
        let node = Some(Root::Module(id));
        cables(g)
            .iter()
            .enumerate()
            .any(|(i, c)| self.contains(i) && (source(c.source) == node || dest(c.dest) == node))
    }

    pub(super) fn list(
        &self,
        ui: &mut egui::Ui,
        g: &PatchGraph,
        monitor: &crate::cable_monitor::Monitor,
    ) {
        let count = (0..cables(g).len()).filter(|&i| self.contains(i)).count();
        let state = if g.enabled { "enabled" } else { "disabled" };
        ui.strong(format!(
            "Patchbay {state} · {count} connected cable{}",
            if count == 1 { "" } else { "s" }
        ));
        if count == 0 {
            return;
        }
        let view = monitor.view(g, ui.input(|i| i.time));
        if view.live {
            ui.small(
                "Live · 150 ms hold · No read means the destination did not sample this cable.",
            );
        } else {
            ui.small("Wiring only · no current cable readings");
        }
        for (i, c) in cables(g).iter().enumerate() {
            if !self.contains(i) {
                continue;
            }
            let (side, color) = match (self.upstream[i], self.downstream[i]) {
                (true, true) => ("Loop", ui_style::ACCENT_AMBER),
                (true, false) => ("In", ui_style::ACCENT_CYAN),
                _ => ("Out", ui_style::ACCENT_EMERALD),
            };
            let delay = if g.delayed_cables[i] {
                " · delayed feedback"
            } else {
                ""
            };
            let status = if view.live {
                format!("{} · ", view.label(g, i))
            } else {
                String::new()
            };
            ui.colored_label(
                color,
                format!("{side} · {status}{}{delay}", describe(g, *c)),
            );
        }
    }
}

fn describe(g: &PatchGraph, c: PatchCable) -> String {
    let module = |id, port: u8, output| {
        let Some(index) = g.node_index(id) else {
            return format!("Missing module #{id}");
        };
        let node = &g.nodes[index];
        let ports = if output {
            node.module.output_ports()
        } else {
            node.module.input_ports()
        };
        let label = ports.get(port as usize).map_or("?", |p| p.0);
        let status = if node.bypassed { " (bypassed)" } else { "" };
        format!("{} #{id}{status} · {label}", node.module.title())
    };
    let src = match c.source {
        Src::NodeOut { node_id, port } => module(node_id, port, true),
        Src::LaneAudio(n) => format!("Lane {} audio", n + 1),
        Src::LaneGate(n) => format!("Lane {} gate", n + 1),
        Src::LanePitch(n) => format!("Lane {} pitch", n + 1),
        Src::LaneVel(n) => format!("Lane {} velocity", n + 1),
        Src::TransportClock => "Clock".into(),
        Src::TransportReset => "Reset".into(),
        Src::TransportRun => "Run".into(),
        Src::TransportFill => "Fill".into(),
        Src::TrackerByteBus => "Tracker ByteBus".into(),
        Src::ShaderReturn => "Shader return".into(),
        Src::AutomationZ => "Zoom".into(),
        Src::AutomationRoll => "Roll".into(),
        Src::AutomationFeedback => "Feedback".into(),
        Src::KitAudio => "Kit audio".into(),
    };
    let dst = match c.dest {
        Dst::NodeIn { node_id, port } => module(node_id, port, false),
        Dst::LaneAudioReturn(n) => format!(
            "Lane {} audio return ({:?})",
            n + 1,
            g.lane_return_modes[n as usize]
        ),
        Dst::LanePitchMod(n) => format!("Lane {} pitch modulation", n + 1),
        Dst::LaneGateOverride(n) => format!("Lane {} gate override", n + 1),
        Dst::LaneByteBus(n) => format!("Lane {} ByteBus", n + 1),
        Dst::MasterAuxReturn => "Master aux".into(),
    };
    format!("{src} → {dst}")
}

fn target_lane(t: ControlTarget) -> Option<u8> {
    match t {
        ControlTarget::Voice { lane, .. }
        | ControlTarget::Mixer { lane, .. }
        | ControlTarget::LaneInsert { lane, .. } => Some(lane),
        _ => None,
    }
}

// These are the source fields in leviathan_gpu::visual_control::base_value.
fn visual_source(lane: u8, parameter: u16) -> Option<&'static str> {
    match parameter {
        4..=7 if parameter - 4 == u16::from(lane) => Some("Gate"),
        8..=9 if parameter - 8 == u16::from(lane) => Some("Pitch"),
        _ => None,
    }
}

impl LeviathanApp {
    pub(super) fn draw_signal_trace(&mut self, ui: &mut egui::Ui, lane: usize) {
        egui::CollapsingHeader::new("Signal trace").show(ui, |ui| self.lane_paths(ui, lane));
    }
    fn lane_paths(&mut self, ui: &mut egui::Ui, lane: usize) {
        let n = lane as u8;
        let pat = self.selected_pattern;
        ui.strong(format!("Lane {} · Pattern {pat:02X}", lane + 1));
        let inputs = &self.instruments.routing.inputs;
        let input = if self
            .instruments
            .clip_lanes
            .as_ref()
            .is_some_and(|c| c.has_lane(lane))
        {
            "Clip lane".into()
        } else {
            match inputs[lane] {
                LaneInput::Instrument => self.lane_patches[lane].machine.display_name().to_string(),
                LaneInput::Capture => "Capture sample".into(),
                LaneInput::Lane(i) => format!("Lane {} into VAST", i + 1),
            }
        };
        let mix = if self.lane_mix.audible_mask() & (1 << lane) == 0 {
            "muted by mute/solo"
        } else {
            "unmuted"
        };
        ui.label(format!("Base input · {input} → lane mixer ({mix})"));
        for (i, &src) in inputs.iter().enumerate() {
            if src == LaneInput::Lane(n) {
                ui.label(format!("Audio → Lane {} VAST input", i + 1));
            }
        }
        let graph = &self.patch_studio_ui.graph;
        let trace = Trace::new(graph, Root::Lane(n));
        let mut catalog = None;
        for (i, c) in self.patterns[pat].controls.lanes.iter().enumerate() {
            let from = c.source == ControlSource::Notes(n);
            let to = target_lane(c.target) == Some(n);
            let via = matches!(c.target, ControlTarget::Patch { node, .. } if trace.includes_node(graph, node));
            let visual = matches!(c.target, ControlTarget::Visual { parameter } if visual_source(n, parameter).is_some());
            if !from && !to && !via && !visual {
                continue;
            }
            let clock = match c.source {
                ControlSource::Rows => "Rows".into(),
                ControlSource::Notes(l) => format!("Lane {} notes", l + 1),
            };
            let state = if c.enabled { "" } else { " (disabled)" };
            ui.label(format!(
                "{clock} → C{}{state} → {}",
                i + 1,
                catalog
                    .get_or_insert_with(|| self.control_catalog(pat))
                    .label(c.target)
            ));
        }
        if lane < 4 {
            ui.small("Visual inputs before automation · effect depends on scene");
            for p in leviathan_gpu::visual_control::VISUAL_PARAMETERS {
                if let Some(src) = visual_source(n, p.id) {
                    ui.label(format!("{src} → {}", p.label));
                }
            }
        }
        if self.instruments.shader_bus.route.lane == Some(n) {
            ui.label("Shader return → OT2 frame position");
        }
        ui.separator();
        trace.list(ui, graph, &self.patch_studio_ui.cable_monitor);
        if ui.button("Highlight lane in Patch Studio").clicked() {
            let studio = &mut self.patch_studio_ui;
            studio.trace_mode = Mode::Lane;
            if studio.layout == PatchLayoutMode::Off {
                studio.layout = PatchLayoutMode::RightSplit;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feedback_reaches_both_rails_once_and_follows_ids() {
        let mut g = PatchGraph::preset_seance_spectral_feedback();
        g.nodes.swap(0, 2);
        g.nodes[0].bypassed = true;
        g.enabled = false;
        let trace = Trace::new(&g, Root::Lane(4));
        assert!((0..6).all(|i| trace.contains(i)));
        assert!(trace.downstream[0] && !trace.upstream[0]);
        assert!(trace.upstream[4] && !trace.downstream[4]);
        assert!(trace.upstream[2] && trace.downstream[2]);
        assert!(trace.includes_node(&g, 3));
        assert!(describe(&g, g.cables[4]).contains("(bypassed)"));
        assert!(describe(&g, g.cables[4]).ends_with("Lane 5 ByteBus"));
        let other = Trace::new(&g, Root::Lane(0));
        assert!(!(0..6).any(|i| other.contains(i)));
        assert!(!other.includes_node(&g, 3));
        assert_eq!(Mode::Module.root(4, None), None);
    }

    #[test]
    fn shared_module_does_not_pull_in_sibling_sources_or_cross_lane_rails() {
        let mut g = PatchGraph::preset_seance_spectral_feedback();
        g.cable_count = 5;
        let input = |n| Dst::NodeIn {
            node_id: n,
            port: 0,
        };
        let output = |n| Src::NodeOut {
            node_id: n,
            port: 0,
        };
        for (i, (source, dest)) in [
            (output(2), Dst::LaneGateOverride(1)),
            (Src::LaneGate(1), input(3)),
            (output(1), input(2)),
            (Src::LanePitch(0), input(1)),
            (Src::LaneVel(2), input(2)),
        ]
        .into_iter()
        .enumerate()
        {
            g.cables[i] = PatchCable { source, dest };
        }
        let lane = Trace::new(&g, Root::Lane(0));
        assert_eq!(&lane.downstream[..5], &[true, false, true, true, false]);
        let m = Trace::new(&g, Root::Module(2));
        assert_eq!(&m.upstream[..5], &[false, false, true, true, true]);
        assert_eq!(&m.downstream[..5], &[true, false, false, false, false]);
        assert!(!m.includes_node(&g, 3));
    }

    #[test]
    fn visual_sources_match_gpu_base_values() {
        for lane in 0..leviathan_core::NUM_LANES {
            let mut cv = leviathan_core::CvFrame::default();
            cv.gate_v[lane] = 10.;
            cv.pitch_v[lane] = 2.;
            for id in 4..=9 {
                let expected = match visual_source(lane as u8, id) {
                    Some("Gate") => 1.,
                    Some("Pitch") => 2.,
                    _ => 0.,
                };
                assert_eq!(
                    leviathan_gpu::visual_control::base_value(id, &cv),
                    Some(expected)
                );
            }
        }
    }

    #[test]
    fn lane_view_lists_note_linked_visual_target_and_shader_return() {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = LeviathanApp::with_audio(&cc, |_, _, _, _, _| Err("UI test".into()));
        let pat = app.selected_pattern;
        let c = &mut app.patterns[pat].controls.lanes[2];
        c.source = ControlSource::Notes(4);
        c.target = ControlTarget::Visual { parameter: 1 };
        c.enabled = false;
        app.instruments.shader_bus.route.lane = Some(4);
        app.patch_studio_ui.graph = PatchGraph::preset_seance_spectral_feedback();
        let output = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| app.lane_paths(ui, 4));
        });
        let labels = output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            labels.contains("Lane 5 notes → C3 (disabled) → Visual · Zoom"),
            "{labels}"
        );
        assert!(labels.contains("Shader return → OT2 frame position"));
        assert!(labels.contains("6 connected cables"));
        assert_eq!(
            app.patch_studio_ui.graph,
            PatchGraph::preset_seance_spectral_feedback()
        );
    }
}
