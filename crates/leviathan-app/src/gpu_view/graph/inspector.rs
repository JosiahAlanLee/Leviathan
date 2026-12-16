//! Read the applied graph after rendering. No extra passes, copies or history ticks.
use super::*;

#[derive(Default)]
pub(super) struct Inspector {
    pub(super) open: bool,
    bus: usize,
    input: Option<usize>,
    actual_size: bool,
    tracing: bool,
}

// egui retains its own bind groups. Tie them to this graph, including on
// replacement, and retire them when the inspection window is no longer drawn.
pub(super) struct Bindings {
    rs: egui_wgpu::RenderState,
    slots: Vec<Vec<Option<egui::TextureId>>>,
}

impl Drop for Bindings {
    fn drop(&mut self) {
        let mut renderer = self.rs.renderer.write();
        for id in self.slots.iter().flatten().flatten() {
            renderer.free_texture(id);
        }
    }
}

// write is the NEXT tick. Every ring divides the graph period and holds
// at least the largest routed delay plus the just-completed frame.
fn slot(write: usize, len: usize, delay: u8) -> usize {
    debug_assert!(usize::from(delay) < len);
    (write % len + len - 1 - usize::from(delay)) % len
}

impl Graph {
    fn inspect(&mut self, rs: &egui_wgpu::RenderState, (bus, delay): Route) -> egui::TextureId {
        let bindings = self.inspection.get_or_insert_with(|| Bindings {
            rs: rs.clone(),
            slots: self.views.iter().map(|r| vec![None; r.len()]).collect(),
        });
        let ring = &self.views[bus];
        let index = slot(self.write, ring.len(), delay);
        *bindings.slots[bus][index].get_or_insert_with(|| {
            rs.renderer.write().register_native_texture(
                &rs.device,
                &ring[index],
                wgpu::FilterMode::Linear,
            )
        })
    }
}

impl Inspector {
    pub(super) fn toggle(&mut self, bus: usize) {
        self.open = !self.open;
        self.select(bus);
    }

    fn select(&mut self, bus: usize) {
        self.bus = bus;
        self.input = None;
    }

    fn reconcile(&mut self, cfg: &Settings) {
        if self.bus >= cfg.passes.len() {
            self.select(cfg.output);
        }
        if self
            .input
            .is_some_and(|i| cfg.inspection_routes(self.bus)[i].is_none())
        {
            self.input = None;
        }
    }

    fn show(
        &mut self,
        ui: &mut egui::Ui,
        graph: &mut Graph,
        rs: &egui_wgpu::RenderState,
        pending: bool,
    ) {
        self.reconcile(&graph.cfg);
        let cfg = &graph.cfg;
        let size = egui::vec2(cfg.width as f32, cfg.height as f32);
        let format = if cfg.half_float { "RGBA16F" } else { "RGBA8" };
        ui.horizontal_wrapped(|ui| {
            ui.strong("Applied buses");
            ui.label(format!("{}×{} · {format}", cfg.width, cfg.height));
            ui.separator();
            ui.label(format!("Output {}", LABELS[cfg.output]));
            let target = cfg.transition.target(cfg.output);
            if target != cfg.output {
                ui.label(format!("to {}", LABELS[target]));
            }
        });
        if pending {
            ui.colored_label(
                egui::Color32::LIGHT_YELLOW,
                "Draft differs · previews follow the applied graph.",
            );
        }
        let mut reveal = false;
        ui.toggle_value(&mut self.tracing, "Trace applied paths")
            .on_hover_text(
                "Select a bus in the trace to inspect it. The draft selection stays separate.",
            );
        if self.tracing {
            if let Some(bus) = trace::Trace::new(cfg, self.bus).summary(ui, cfg) {
                self.select(bus);
                reveal = true;
            }
        }
        let trace = self.tracing.then(|| trace::Trace::new(cfg, self.bus));
        let aspect = size.x / size.y;
        egui::ScrollArea::horizontal()
            .id_salt("bus thumbnails")
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    for i in 0..graph.views.len() {
                        let id = graph.inspect(rs, (i, 0));
                        let label =
                            format!("{} · {}", LABELS[i], graph.cfg.passes[i].effect.label());
                        ui.vertical(|ui| {
                            ui.set_width(116.);
                            let thumb = picture(
                                id,
                                egui::vec2(112., 63.).min(egui::vec2(63. * aspect, 112. / aspect)),
                            );
                            let response =
                                ui.add(egui::ImageButton::new(thumb).selected(self.bus == i));
                            if let Some(t) = &trace {
                                ui.painter().rect_stroke(
                                    response.rect,
                                    2.,
                                    egui::Stroke::new(2.0_f32, t.node(i)),
                                    egui::StrokeKind::Inside,
                                );
                            }
                            if reveal && self.bus == i {
                                response.scroll_to_me(Some(egui::Align::Center));
                            }
                            let name = ui.add(
                                egui::Label::new(&label)
                                    .truncate()
                                    .sense(egui::Sense::click()),
                            );
                            if response.union(name).on_hover_text(label).clicked() {
                                self.select(i);
                            }
                        });
                    }
                });
            });
        ui.separator();
        let routes = graph.cfg.inspection_routes(self.bus);
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.input, None, format!("Bus {}", LABELS[self.bus]));
            for (i, route) in routes.iter().enumerate() {
                let Some(&(bus, delay)) = route.as_ref() else {
                    continue;
                };
                let role = ["Main", "Aux", "Matte", "Previous"][i];
                let mut label = format!("{role} {}", LABELS[bus]);
                if delay > 0 {
                    label.push_str(&format!(" −{delay}"));
                }
                ui.selectable_value(&mut self.input, Some(i), label)
                    .on_hover_text(format!(
                        "Input from {} · {delay} ticks back ({:.1} ms)",
                        LABELS[bus],
                        f64::from(delay) * FRAME_PERIOD * 1000.
                    ));
            }
        });
        let route = self.input.and_then(|i| routes[i]).unwrap_or((self.bus, 0));
        let id = graph.inspect(rs, route);
        ui.horizontal_wrapped(|ui| {
            ui.strong(format!(
                "{} · {}",
                LABELS[route.0],
                graph.cfg.passes[route.0].effect.label()
            ));
            if route.1 > 0 {
                ui.label(format!(
                    "−{} ticks · {:.1} ms",
                    route.1,
                    f64::from(route.1) * FRAME_PERIOD * 1000.
                ));
            }
            ui.separator();
            ui.selectable_value(&mut self.actual_size, false, "Fit");
            ui.selectable_value(&mut self.actual_size, true, "1:1");
        });
        if self.actual_size {
            egui::ScrollArea::both()
                .id_salt(("bus pixels", route))
                .max_height(440.)
                .show(ui, |ui| {
                    ui.add(picture(id, size / ui.ctx().pixels_per_point()));
                });
        } else {
            let scale = (ui.available_width() / size.x).min(440. / size.y);
            ui.add(picture(id, size * scale));
        }
        ui.small("Inspection only · the projector and optical scan keep their output.");
    }
}

impl FeedbackViewport {
    pub(super) fn bus_inspector(&mut self, ctx: &egui::Context) {
        let inspector = &mut self.studio.inspector;
        let active = match &mut self.backend {
            Backend::Hardware(gpu) => gpu.graph.as_mut().map(|g| (g, &gpu.render_state)),
            _ => None,
        };
        if !inspector.open {
            if let Some((graph, _)) = active {
                graph.inspection = None;
            }
            return;
        }
        let mut open = true;
        egui::Window::new("Visual bus inspector")
            .open(&mut open)
            .default_size([536., 508.])
            .vscroll(true)
            .show(ctx, |ui| {
                if let Some((graph, rs)) = active {
                    let pending = !self.graph_draft.0 || graph.cfg != self.graph_draft.1;
                    inspector.show(ui, graph, rs, pending);
                } else {
                    ui.label("Enable multipass buses in Visual Patch Studio and apply the graph to inspect it. Requires wgpu.");
                }
            });
        inspector.open = open;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_inspection_follows_the_completed_tick_through_wrap() {
        for delay in 1..=MAX_DELAY {
            let plan = Plan::new(64, 36, false, &[(0, delay), (0, 0), (1, 1)], 2).unwrap();
            for tick in 0..2 * plan.period() {
                let next = (tick + 1) % plan.period();
                for i in 0..plan.buses() {
                    assert_eq!(slot(next, plan.ring(i), 0), plan.slot(i, tick));
                }
                assert_eq!(
                    slot(next, plan.ring(0), delay),
                    plan.slot(0, tick + plan.period() - usize::from(delay))
                );
            }
        }
    }

    #[test]
    fn changing_graph_drops_missing_inputs_and_buses() {
        let mut cfg = Settings::default();
        cfg.passes[3].effect = Effect::Flow;
        assert_eq!(cfg.input_routes(3), [Some((2, 2)), Some((2, 3)), None]);
        let mut inspector = Inspector::default();
        inspector.toggle(3);
        inspector.input = Some(1);
        cfg.passes[3].effect = Effect::Media;
        assert_eq!(cfg.input_routes(3), [None; 3]);
        inspector.reconcile(&cfg);
        assert_eq!(inspector.input, None);
        cfg.remove_bus();
        inspector.reconcile(&cfg);
        assert_eq!(inspector.bus, cfg.output);
        while cfg.passes.len() < MAX_BUSES {
            cfg.add_bus();
        }
        inspector.select(MAX_BUSES - 1);
        inspector.reconcile(&cfg);
        assert_eq!(inspector.bus, 15);
    }

    #[test]
    #[ignore = "requires a wgpu adapter"]
    fn inspection_reuses_and_releases_views_without_advancing_feedback() {
        let rs = crate::gpu_view::tests::headless_render_state();
        for half_float in [false, true] {
            let mut gpu = GpuPingPong::new(&rs, 64, 36);
            let cfg = Settings {
                width: 64,
                height: 36,
                half_float,
                ..Default::default()
            };
            gpu.graph = Some(Graph::new(&gpu, cfg.clone(), FEEDBACK_SHADER_WGSL).unwrap());
            let step = |gpu: &mut GpuPingPong| {
                gpu.step(
                    &Default::default(),
                    &Default::default(),
                    &Default::default(),
                    None,
                    None,
                )
            };
            step(&mut gpu);
            let first = gpu.graph.as_mut().unwrap().inspect(&rs, (2, 0));
            step(&mut gpu);
            let output = step(&mut gpu);
            let graph = gpu.graph.as_mut().unwrap();
            let write = graph.write;
            let tap = graph.inspect(&rs, graph.cfg.input_routes(3)[0].unwrap());
            assert_eq!(tap, first);
            assert_ne!(tap, graph.inspect(&rs, (2, 0)));
            assert_eq!(graph.write, write);
            assert_eq!(graph.cfg, cfg);
            assert_eq!(gpu.texture_ids[gpu.front_idx], output);
            assert!(rs.renderer.read().texture(&tap).is_some());
            graph.inspection = None;
            assert!(rs.renderer.read().texture(&tap).is_none());
            let reopened = graph.inspect(&rs, (0, 0));
            gpu.graph = None;
            assert!(rs.renderer.read().texture(&reopened).is_none());
            assert!(rs.renderer.read().texture(&output).is_some());
        }
    }
}
