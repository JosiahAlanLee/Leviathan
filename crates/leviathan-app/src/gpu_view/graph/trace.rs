//! Reachability of the configured cables, independent of the pixels in flight.
use super::*;
use egui::Color32;

const LOOP: Color32 = Color32::from_rgb(255, 135, 203);
const UP: Color32 = Color32::from_rgb(81, 217, 202);
const DOWN: Color32 = Color32::from_rgb(148, 186, 255);
const DIM: Color32 = Color32::from_rgb(78, 85, 95);

impl Settings {
    /// A previous-output texture is bound on every pass, but only these
    /// built-ins use it. Lane values can still modulate the contribution to zero.
    pub(super) fn local_history(&self, i: usize) -> bool {
        match self.passes[i].effect {
            Effect::Echo | Effect::Field(field::Kind::Marble | field::Kind::Physarum) => true,
            Effect::Texture(kind) => kind.simulation(),
            Effect::Flow => self.flows[i].uses_history(),
            Effect::Smear => self.smears[i].uses_history(),
            Effect::Mesh => self.meshes[i].uses_history(),
            _ => false,
        }
    }

    pub(super) fn inspection_routes(&self, i: usize) -> [Option<Route>; 4] {
        let [main, aux, matte] = self.input_routes(i);
        [main, aux, matte, self.local_history(i).then_some((i, 1))]
    }
}

pub(super) struct Trace {
    // Bit j is set if some nonempty path leads from i to j.
    paths: [u16; MAX_BUSES],
    focus: usize,
}

fn valid(from: usize, to: usize, delay: u8) -> bool {
    delay <= MAX_DELAY && (delay > 0 || from < to)
}

impl Trace {
    pub(super) fn new(cfg: &Settings, focus: usize) -> Self {
        let n = cfg.passes.len();
        let mut paths = [0u16; MAX_BUSES];
        for to in 0..n {
            for (from, delay) in cfg.input_routes(to).into_iter().flatten() {
                // Drafts can still refer to removed buses or illegal forward reads.
                if from < n && valid(from, to, delay) {
                    paths[from] |= 1 << to;
                }
            }
        }
        // Transitive closure in at most 16 x 16 word operations. A diagonal
        // bit means there really is a return path, even across several delays.
        for via in 0..n {
            let destinations = paths[via];
            for row in &mut paths[..n] {
                if *row & (1 << via) != 0 {
                    *row |= destinations;
                }
            }
        }
        Self { paths, focus }
    }

    fn reaches(&self, from: usize, to: usize) -> bool {
        self.paths[from] & (1 << to) != 0
    }

    fn related(&self, i: usize) -> bool {
        i == self.focus || self.reaches(i, self.focus) || self.reaches(self.focus, i)
    }

    pub(super) fn node(&self, i: usize) -> Color32 {
        if !self.related(i) {
            DIM
        } else if self.reaches(i, i) {
            LOOP
        } else if i == self.focus {
            Color32::WHITE
        } else if self.reaches(i, self.focus) {
            UP
        } else {
            DOWN
        }
    }

    fn loop_edge(&self, from: usize, to: usize, delay: u8) -> bool {
        valid(from, to, delay) && self.related(to) && self.reaches(to, from)
    }

    pub(super) fn edge(&self, from: usize, to: usize, delay: u8) -> egui::Stroke {
        if !valid(from, to, delay) {
            return egui::Stroke::new(1.0_f32, DIM);
        }
        // Exclude side branches even if their endpoints occur in the trace.
        let upstream = to == self.focus || self.reaches(to, self.focus);
        let downstream = from == self.focus || self.reaches(self.focus, from);
        if !upstream && !downstream {
            egui::Stroke::new(1.0_f32, DIM)
        } else if self.reaches(to, from) {
            egui::Stroke::new(3.0_f32, LOOP)
        } else {
            egui::Stroke::new(2.0_f32, if upstream { UP } else { DOWN })
        }
    }

    pub(super) fn summary(&self, ui: &mut egui::Ui, cfg: &Settings) -> Option<usize> {
        let mut jump = None;
        let selected = self.focus;
        let output = cfg.output;
        let target = cfg.transition.target(output);
        ui.horizontal_wrapped(|ui| {
            ui.strong(format!("Trace {}", LABELS[selected]));
            let feeds = |i| i < cfg.passes.len() && (i == selected || self.reaches(selected, i));
            ui.label(match (feeds(output), target != output && feeds(target)) {
                (true, true) => "Feeds both transition sides",
                (true, false) => "Feeds output",
                (false, true) => "Feeds transition destination",
                _ => "No path to output",
            });
        });
        let buses = 0..cfg.passes.len();
        let mut list = |name: &str, color, include: &dyn Fn(usize) -> bool| {
            let mut members = buses.clone().filter(|&i| include(i)).peekable();
            if members.peek().is_none() {
                return;
            }
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(color, name);
                for i in members {
                    let label = format!("{} · {}", LABELS[i], cfg.passes[i].effect.label());
                    if ui.small_button(label).clicked() {
                        jump = Some(i);
                    }
                }
            });
        };
        list("Upstream", UP, &|i| {
            i != selected && self.reaches(i, selected)
        });
        list("Downstream", DOWN, &|i| {
            i != selected && self.reaches(selected, i)
        });
        list("Local history", Color32::LIGHT_YELLOW, &|i| {
            self.related(i) && cfg.local_history(i)
        });
        if buses.clone().any(|i| self.related(i) && self.reaches(i, i)) {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(LOOP, "Cable loops");
                for to in buses {
                    for (role, route) in cfg.input_routes(to).into_iter().enumerate() {
                        let Some((from, delay)) = route else { continue };
                        if from >= cfg.passes.len() || !self.loop_edge(from, to, delay) {
                            continue;
                        }
                        let tap = if delay == 0 {
                            String::new()
                        } else {
                            format!(" −{delay}")
                        };
                        let suffix = ["", " aux", " matte"][role];
                        let label = format!("{}{tap} to {}{suffix}", LABELS[from], LABELS[to]);
                        let hint = format!(
                            "{} input of {} · {delay} ticks back. Select the source.",
                            ["Main", "Aux", "Matte"][role],
                            LABELS[to]
                        );
                        if ui.small_button(label).on_hover_text(hint).clicked() {
                            jump = Some(from);
                        }
                    }
                }
            });
        }
        jump
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delayed_chain_and_local_history_are_distinct_from_cable_loops() {
        let mut cfg = Settings::default();
        cfg.passes[0].effect = Effect::Media;
        let trace = Trace::new(&cfg, 1);
        assert!(trace.reaches(0, 3));
        assert!(!trace.reaches(3, 0));
        assert_eq!(trace.edge(0, 1, 0).color, UP);
        assert_eq!(trace.edge(2, 3, 2).color, DOWN);
        assert_eq!(cfg.inspection_routes(3)[3], Some((3, 1)));
        assert!(!(0..4).any(|i| trace.reaches(i, i)));
        assert_eq!(cfg.inspection_routes(0), [None; 4]);
    }

    #[test]
    fn only_cycle_edges_are_highlighted_and_invalid_draft_links_are_skipped() {
        let mut cfg = Settings::default();
        cfg.passes[0].source = 2;
        let trace = Trace::new(&cfg, 3);
        assert_eq!(trace.edge(2, 0, 1).color, LOOP);
        assert_eq!(trace.edge(0, 1, 0).color, LOOP);
        assert_eq!(trace.edge(1, 2, 0).color, LOOP);
        assert_eq!(trace.edge(2, 3, 2).color, UP);
        cfg.passes[0].delay = 0;
        assert!(!Trace::new(&cfg, 0).reaches(0, 0));
        cfg.passes[0].source = 3;
        cfg.passes[0].delay = 1;
        cfg.remove_bus();
        assert!(!Trace::new(&cfg, 0).reaches(0, 0));
    }

    #[test]
    fn matte_and_aux_cables_participate_and_unrelated_loops_dim() {
        let mut cfg = Settings::default();
        cfg.passes[0].effect = Effect::Media;
        cfg.passes[1].effect = Effect::Matte;
        cfg.mattes[1] = serde_json::from_str(
            r#"{"from":"Bus","matte_bus":2,"matte_delay":1,"background":0,"background_delay":0}"#,
        )
        .unwrap();
        cfg.passes[3].source = 3;
        let trace = Trace::new(&cfg, 0);
        assert!(trace.reaches(0, 2));
        assert_eq!(trace.edge(2, 1, 1).color, LOOP);
        assert_eq!(trace.edge(3, 3, 2).color, DIM);
        assert_eq!(Trace::new(&cfg, 3).edge(3, 3, 2).color, LOOP);
        cfg.passes[1].effect = Effect::Flow;
        assert!(!Trace::new(&cfg, 1).reaches(1, 1));
        cfg.flows[1] = serde_json::from_str(r#"{"smoothing":0}"#).unwrap();
        assert!(!cfg.local_history(1));
    }

    #[test]
    fn jumping_from_the_trace_preserves_the_transition_and_graph() {
        let mut cfg = Settings::default();
        cfg.passes[2].effect = Effect::Media;
        cfg.transition =
            serde_json::from_str(r#"{"style":"Fade","destination":1,"parameter":6}"#).unwrap();
        let before = cfg.clone();
        let trace = Trace::new(&cfg, 0);
        let ctx = egui::Context::default();
        let render = |events| {
            let mut jump = None;
            let output = ctx.run(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        jump = trace.summary(ui, &cfg);
                    });
                },
            );
            (jump, output)
        };
        let (_, output) = render(vec![]);
        let text = |label: &str| {
            output.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == label => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            })
        };
        assert!(text("Feeds transition destination").is_some());
        let pos = text("B · Echo").unwrap();
        for pressed in [true, false] {
            let (jump, _) = render(vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                },
            ]);
            if !pressed {
                assert_eq!(jump, Some(1));
            }
        }
        assert_eq!(cfg, before);
    }

    #[test]
    fn all_sixteen_buses_can_share_a_return_path() {
        let mut cfg = Settings::default();
        while cfg.passes.len() < MAX_BUSES {
            cfg.add_bus();
        }
        cfg.passes[0].source = MAX_BUSES - 1;
        let trace = Trace::new(&cfg, MAX_BUSES - 1);
        assert!(trace.paths.iter().all(|&row| row == u16::MAX));
    }
}
