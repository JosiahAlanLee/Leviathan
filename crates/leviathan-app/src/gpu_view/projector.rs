//! Present the texture already selected by the main frame, without stepping the graph.
use super::*;

fn fit(bounds: egui::Rect, size: egui::Vec2) -> egui::Rect {
    egui::Rect::from_center_size(
        bounds.center(),
        size * (bounds.width() / size.x).min(bounds.height() / size.y),
    )
}

impl FeedbackViewport {
    pub(crate) fn present_projector(&mut self, ctx: &egui::Context, id: egui::TextureId) {
        if !self.projector {
            return;
        }
        let size = match &self.backend {
            Backend::Hardware(gpu) => egui::vec2(gpu.width as f32, gpu.height as f32),
            Backend::Software { .. } => {
                egui::vec2(CPU_FALLBACK_WIDTH as f32, CPU_FALLBACK_HEIGHT as f32)
            }
        };
        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of("leviathan-projector"),
            egui::ViewportBuilder::default()
                .with_title("Leviathan Projector")
                .with_inner_size([960., 540.]),
            |ctx, class| {
                if class == egui::ViewportClass::Embedded {
                    self.projector = false;
                    return;
                }
                if ctx.input(|i| i.viewport().close_requested() || i.key_pressed(egui::Key::Escape))
                {
                    self.projector = false;
                    return;
                }
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE.fill(egui::Color32::BLACK))
                    .show(ctx, |ui| {
                        let bounds = ui.max_rect();
                        ui.painter().image(
                            id,
                            fit(bounds, size),
                            egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
                            egui::Color32::WHITE,
                        );
                        if ui
                            .allocate_rect(bounds, egui::Sense::click())
                            .double_clicked()
                        {
                            let full = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!full));
                        }
                    });
            },
        );
    }
}

#[test]
fn centre_letterbox_and_pillarbox() {
    let r = egui::Rect::from_min_size(egui::pos2(10., 20.), egui::vec2(100., 100.));
    for size in [egui::vec2(200., 100.), egui::vec2(100., 200.)] {
        let out = fit(r, size);
        assert_eq!(out.center(), r.center());
        assert_eq!(out.size(), size * 0.5);
    }
}
