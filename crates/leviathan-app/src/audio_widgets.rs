//! Custom `egui::Painter` audio controls (VU meters, vertical faders, pan bars,
//! precision filled parameter bars, illuminated hardware pads, and section cards).
use eframe::egui::{self, Color32, CornerRadius, FontId, Margin, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2};

use crate::ui_style;

/// Draw a recessed hardware-style section card with a slim accent bar and title.
pub fn section_card<R>(
    ui: &mut egui::Ui,
    title: &str,
    accent: Color32,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    egui::Frame::NONE
        .fill(ui_style::BG_SURFACE)
        .stroke(Stroke::new(1.0_f32, ui_style::BORDER_SUBTLE))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (pip, _) = ui.allocate_exact_size(Vec2::new(3.0, 13.0), Sense::hover());
                ui.painter().rect_filled(pip, 1.5, accent);
                ui.label(
                    egui::RichText::new(title)
                        .strong()
                        .size(12.5)
                        .color(ui_style::TEXT_PRIMARY),
                );
            });
            ui.add_space(3.0);
            add_contents(ui)
        })
        .inner
}

/// Draw an illuminated compact toggle pad (used for M/S, FILL, Play, etc.).
pub fn accent_button(
    ui: &mut egui::Ui,
    label: &str,
    active: bool,
    active_bg: Color32,
    active_fg: Color32,
    active_border: Color32,
) -> egui::Response {
    let text = egui::RichText::new(label)
        .strong()
        .color(if active { active_fg } else { ui_style::TEXT_PRIMARY });
    let mut btn = egui::Button::new(text).corner_radius(CornerRadius::same(3));
    if active {
        btn = btn.fill(active_bg).stroke(Stroke::new(1.0_f32, active_border));
    }
    ui.add(btn)
}

/// Draw a compact illuminated M/S pad that keeps exact label text (`"M"` / `"S"`).
pub fn pad_toggle(
    ui: &mut egui::Ui,
    label: &str,
    active: bool,
    active_bg: Color32,
    active_border: Color32,
) -> egui::Response {
    let text = egui::RichText::new(label)
        .monospace()
        .size(11.0)
        .strong()
        .color(if active {
            Color32::WHITE
        } else {
            ui_style::TEXT_MUTED
        });
    let fill = if active {
        active_bg
    } else {
        ui_style::BG_WELL
    };
    let stroke = Stroke::new(
        1.0_f32,
        if active {
            active_border
        } else {
            ui_style::BORDER_SUBTLE
        },
    );
    ui.add_sized(
        [20.0, 17.0],
        egui::Button::new(text)
            .fill(fill)
            .stroke(stroke)
            .corner_radius(CornerRadius::same(2)),
    )
}

/// Segmented horizontal stereo LED peak meter (`-60 dBFS .. 0 dBFS`) + `CLIP` LED.
pub fn stereo_peak_meter(ui: &mut egui::Ui, levels: [f32; 2], clipping: [bool; 2], level_floor: f32) {
    let bar_w = 54.0_f32;
    let bar_h = 6.0_f32;
    let gap = 2.0_f32;
    let total_h = bar_h * 2.0 + gap;

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let (rect, response) = ui.allocate_exact_size(Vec2::new(bar_w + 14.0, total_h + 4.0), Sense::hover());
        let p = ui.painter();
        p.rect_filled(rect, 3.0, ui_style::BG_WELL);
        p.rect_stroke(rect, 3.0, Stroke::new(1.0_f32, ui_style::BORDER_SUBTLE), StrokeKind::Inside);

        let segments = 12usize;
        let seg_gap = 1.0_f32;
        let inner_x = rect.left() + 12.0;
        let seg_w = ((bar_w - 2.0) - seg_gap * (segments as f32 - 1.0)) / segments as f32;

        let mut dbs = [0.0_f32; 2];
        for (ch, ch_lbl) in ["L", "R"].into_iter().enumerate() {
            let y = rect.top() + 2.0 + ch as f32 * (bar_h + gap);
            p.text(
                Pos2::new(rect.left() + 6.0, y + bar_h * 0.5),
                egui::Align2::CENTER_CENTER,
                ch_lbl,
                FontId::monospace(8.5),
                ui_style::TEXT_MUTED,
            );
            let db = 20.0 * levels[ch].max(level_floor).log10();
            dbs[ch] = db;
            let norm = ((db + 60.0) / 60.0).clamp(0.0, 1.0);
            let lit = (norm * segments as f32).ceil() as usize;

            for s in 0..segments {
                let sx = inner_x + s as f32 * (seg_w + seg_gap);
                let seg_rect = Rect::from_min_size(Pos2::new(sx, y), Vec2::new(seg_w, bar_h));
                let is_lit = s < lit || (clipping[ch] && s + 1 == segments);
                let color = if is_lit {
                    if s >= segments - 2 || clipping[ch] && s >= segments - 3 {
                        ui_style::ACCENT_RED
                    } else if s >= segments - 5 {
                        ui_style::ACCENT_AMBER
                    } else {
                        ui_style::ACCENT_EMERALD
                    }
                } else {
                    Color32::from_rgb(24, 30, 38)
                };
                p.rect_filled(seg_rect, 1.0, color);
            }
        }
        response.on_hover_text(format!(
            "Master peak · L {:.1} dBFS · R {:.1} dBFS",
            dbs[0], dbs[1]
        ));

        let any_clip = clipping[0] || clipping[1];
        let clip_text = egui::RichText::new("CLIP")
            .monospace()
            .size(10.0)
            .strong()
            .color(if any_clip { Color32::WHITE } else { ui_style::TEXT_DIM });
        egui::Frame::NONE
            .fill(if any_clip { ui_style::ACCENT_RED } else { ui_style::BG_WELL })
            .stroke(Stroke::new(
                1.0_f32,
                if any_clip { ui_style::ACCENT_RED } else { ui_style::BORDER_SUBTLE },
            ))
            .corner_radius(CornerRadius::same(2))
            .inner_margin(Margin::symmetric(4, 1))
            .show(ui, |ui| {
                ui.label(clip_text)
                    .on_hover_text("The mix exceeded 0 dBFS before the limiter");
            });
    });
}

/// Hardware-style vertical channel fader. Never mutates `*value` unless dragged.
pub fn vertical_fader(
    ui: &mut egui::Ui,
    value: &mut f32,
    min: f32,
    max: f32,
    unity: Option<f32>,
    accent: Color32,
    size: Vec2,
) -> egui::Response {
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let span = (max - min).max(f32::EPSILON);

    let pad_y = 6.0_f32;
    let track_top = rect.top() + pad_y;
    let track_bottom = rect.bottom() - pad_y;
    let track_h = (track_bottom - track_top).max(1.0);

    if response.dragged() {
        let delta_y = response.drag_delta().y;
        if delta_y != 0.0 {
            let sensitivity = if ui.input(|i| i.modifiers.shift) { 0.25 } else { 1.0 };
            let next = (*value - (delta_y / track_h) * span * sensitivity).clamp(min, max);
            if next != *value {
                *value = next;
                response.mark_changed();
            }
        }
    }

    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let cx = rect.center().x;
        let norm = ((*value - min) / span).clamp(0.0, 1.0);
        let knob_y = track_bottom - norm * track_h;

        // Recessed slot
        let slot = Rect::from_min_max(Pos2::new(cx - 2.5, track_top), Pos2::new(cx + 2.5, track_bottom));
        p.rect_filled(slot, 2.0, ui_style::BG_WELL);
        p.rect_stroke(slot, 2.0, Stroke::new(1.0_f32, ui_style::BORDER_SUBTLE), StrokeKind::Inside);

        // Calibrated System-100m style silkscreen tick scale along both sides
        for step in 0..=8 {
            let t = step as f32 / 8.0;
            let ty = track_bottom - t * track_h;
            let major = step % 2 == 0;
            let len = if major { 4.5_f32 } else { 2.5_f32 };
            let col = if major {
                Color32::from_rgb(92, 106, 122)
            } else {
                Color32::from_rgb(52, 62, 74)
            };
            p.line_segment(
                [Pos2::new(cx - 5.0 - len, ty), Pos2::new(cx - 5.0, ty)],
                Stroke::new(1.0_f32, col),
            );
            p.line_segment(
                [Pos2::new(cx + 5.0, ty), Pos2::new(cx + 5.0 + len, ty)],
                Stroke::new(1.0_f32, col),
            );
        }

        // Unity tick mark (e.g. 100%)
        if let Some(u) = unity {
            let un = ((u - min) / span).clamp(0.0, 1.0);
            let uy = track_bottom - un * track_h;
            p.line_segment(
                [Pos2::new(rect.left() + 1.0, uy), Pos2::new(cx - 4.5, uy)],
                Stroke::new(1.2_f32, Color32::from_rgb(175, 190, 206)),
            );
            p.line_segment(
                [Pos2::new(cx + 4.5, uy), Pos2::new(rect.right() - 1.0, uy)],
                Stroke::new(1.2_f32, Color32::from_rgb(175, 190, 206)),
            );
        }

        // Filled active level
        let fill = Rect::from_min_max(Pos2::new(cx - 1.5, knob_y), Pos2::new(cx + 1.5, track_bottom));
        p.rect_filled(fill, 1.0, accent);

        // Tactile fader cap
        let cap = Rect::from_center_size(Pos2::new(cx, knob_y), Vec2::new(rect.width() - 8.0, 11.0));
        let cap_fill = if response.dragged() || response.hovered() {
            Color32::from_rgb(66, 79, 94)
        } else {
            Color32::from_rgb(48, 58, 70)
        };
        p.rect_filled(cap, 2.0, cap_fill);
        p.rect_stroke(
            cap,
            2.0,
            Stroke::new(1.0_f32, if response.hovered() || response.dragged() { accent } else { ui_style::BORDER_STRONG }),
            StrokeKind::Inside,
        );
        // Center groove line on cap
        p.line_segment(
            [Pos2::new(cap.left() + 3.0, knob_y), Pos2::new(cap.right() - 3.0, knob_y)],
            Stroke::new(1.2_f32, accent),
        );
    }

    response
}

/// Matte-black hardware rotary pointer knob (System-100m / Voltage Lab 2 style)
/// Never mutates `*value` unless dragged or double-clicked.
pub fn bipolar_pan_bar(
    ui: &mut egui::Ui,
    value: &mut f32,
    accent: Color32,
    width: f32,
) -> egui::Response {
    let (rect, mut response) = ui.allocate_exact_size(Vec2::new(width, 10.0), Sense::click_and_drag());
    if response.double_clicked() && *value != 0.0 {
        *value = 0.0;
        response.mark_changed();
    } else if response.dragged() {
        let dx = response.drag_delta().x;
        if dx != 0.0 {
            let sensitivity = if ui.input(|i| i.modifiers.shift) { 0.25 } else { 1.0 };
            let next = (*value + (dx / rect.width().max(1.0)) * 2.0 * sensitivity).clamp(-1.0, 1.0);
            if next != *value {
                *value = next;
                response.mark_changed();
            }
        }
    }

    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        p.rect_filled(rect, 2.0, ui_style::BG_WELL);
        p.rect_stroke(
            rect,
            2.0,
            Stroke::new(1.0_f32, if response.hovered() || response.dragged() { accent } else { ui_style::BORDER_SUBTLE }),
            StrokeKind::Inside,
        );
        let cx = rect.center().x;
        let norm = value.clamp(-1.0, 1.0);
        let px = cx + norm * (rect.width() * 0.5 - 2.0);
        let (x0, x1) = if px < cx { (px, cx) } else { (cx, px) };
        let bar = Rect::from_min_max(Pos2::new(x0, rect.top() + 2.0), Pos2::new(x1, rect.bottom() - 2.0));
        p.rect_filled(bar, 1.0, accent);
        // Center tick
        p.line_segment(
            [Pos2::new(cx, rect.top() + 1.0), Pos2::new(cx, rect.bottom() - 1.0)],
            Stroke::new(1.0_f32, ui_style::TEXT_DIM),
        );
    }

    response
}

/// Matte-black hardware rotary pointer knob (System-100m / Voltage Lab 2 style)
/// Never mutates `*value` unless dragged; pairs cleanly with a `DragValue` readout.
pub fn filled_param_bar(
    ui: &mut egui::Ui,
    value: &mut f32,
    min: f32,
    max: f32,
    accent: Color32,
    width: f32,
) -> egui::Response {
    let (rect, mut response) = ui.allocate_exact_size(Vec2::new(width, 16.0), Sense::click_and_drag());
    let span = (max - min).max(f32::EPSILON);

    if response.dragged() {
        let dx = response.drag_delta().x;
        if dx != 0.0 {
            let sensitivity = if ui.input(|i| i.modifiers.shift) { 0.2 } else { 1.0 };
            let next = (*value + (dx / rect.width().max(1.0)) * span * sensitivity).clamp(min, max);
            if next != *value {
                *value = next;
                response.mark_changed();
            }
        }
    }

    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let norm = ((*value - min) / span).clamp(0.0, 1.0);
        p.rect_filled(rect, 3.0, ui_style::BG_WELL);
        let fill_w = (rect.width() - 2.0) * norm;
        if fill_w > 0.5 {
            let fill = Rect::from_min_size(
                Pos2::new(rect.left() + 1.0, rect.top() + 1.0),
                Vec2::new(fill_w, rect.height() - 2.0),
            );
            let bar_col = Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 145);
            p.rect_filled(fill, 2.0, bar_col);
            // Bright edge cap
            let cap_x = fill.right().min(rect.right() - 2.0);
            p.line_segment(
                [Pos2::new(cap_x, rect.top() + 2.0), Pos2::new(cap_x, rect.bottom() - 2.0)],
                Stroke::new(2.0_f32, accent),
            );
        }
        p.rect_stroke(
            rect,
            3.0,
            Stroke::new(
                1.0_f32,
                if response.hovered() || response.dragged() {
                    accent
                } else {
                    ui_style::BORDER_SUBTLE
                },
            ),
            StrokeKind::Inside,
        );
    }

    response
}

/// Matte-black hardware rotary pointer knob (System-100m / Voltage Lab 2 style)
/// with 270° radial tick ring, colored indicator line, vertical drag (Shift = fine),
/// and optional double-click reset. Never mutates `*value` unless dragged or reset.
pub fn rotary_knob(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f32,
    min: f32,
    max: f32,
    default_val: f32,
    accent: Color32,
    readout: &str,
) -> egui::Response {
    let diameter = 36.0_f32;
    let span = (max - min).max(f32::EPSILON);
    ui.vertical_centered(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.label(
            egui::RichText::new(label)
                .size(10.5)
                .color(ui_style::TEXT_MUTED),
        );
        let (rect, mut response) =
            ui.allocate_exact_size(Vec2::splat(diameter + 10.0), Sense::click_and_drag());
        if response.double_clicked() && (*value - default_val).abs() > 1e-6 {
            *value = default_val.clamp(min, max);
            response.mark_changed();
        } else if response.dragged() {
            let dy = response.drag_delta().y;
            if dy != 0.0 {
                let sens = if ui.input(|i| i.modifiers.shift) { 0.2 } else { 1.0 };
                let next = (*value - (dy / 110.0) * span * sens).clamp(min, max);
                if next != *value {
                    *value = next;
                    response.mark_changed();
                }
            }
        }

        if ui.is_rect_visible(rect) {
            let p = ui.painter();
            let c = rect.center();
            let r_outer = diameter * 0.5;
            let r_tick_in = r_outer + 2.0;
            let r_tick_out = r_outer + 5.0;

            // 270° sweep: -225° (7:30) clockwise to +45° (4:30) in screen coords (y down)
            let start_ang = std::f32::consts::FRAC_PI_4 * 3.0; // 135 deg = bottom-left
            let sweep = std::f32::consts::FRAC_PI_2 * 3.0; // 270 deg clockwise
            let norm = ((*value - min) / span).clamp(0.0, 1.0);
            let cur_ang = start_ang + norm * sweep;

            // Radial silkscreen ticks
            for i in 0..=10 {
                let t = i as f32 / 10.0;
                let a = start_ang + t * sweep;
                let dir = Vec2::new(a.cos(), a.sin());
                let lit = t <= norm + 0.001;
                let major = i == 0 || i == 5 || i == 10;
                let t_col = if lit {
                    accent
                } else if major {
                    Color32::from_rgb(102, 114, 128)
                } else {
                    Color32::from_rgb(54, 64, 76)
                };
                p.line_segment(
                    [c + dir * r_tick_in, c + dir * (r_tick_out + if major { 1.0 } else { 0.0 })],
                    Stroke::new(if major { 1.4_f32 } else { 1.0_f32 }, t_col),
                );
            }

            // Outer knurled shadow ring + matte black knob body
            p.circle_filled(c + Vec2::new(0.0, 1.5), r_outer, Color32::from_rgba_unmultiplied(0, 0, 0, 110));
            let body_col = if response.dragged() {
                Color32::from_rgb(30, 36, 44)
            } else if response.hovered() {
                Color32::from_rgb(26, 32, 40)
            } else {
                Color32::from_rgb(20, 24, 30)
            };
            p.circle_filled(c, r_outer - 0.5, body_col);
            p.circle_stroke(
                c,
                r_outer - 0.5,
                Stroke::new(
                    1.2_f32,
                    if response.hovered() || response.dragged() {
                        accent
                    } else {
                        Color32::from_rgb(68, 80, 94)
                    },
                ),
            );
            // Inner recessed cap bevel
            p.circle_filled(c, r_outer - 4.5, Color32::from_rgb(14, 17, 22));
            p.circle_stroke(c, r_outer - 4.5, Stroke::new(1.0_f32, Color32::from_rgb(42, 50, 60)));

            // Bright hardware pointer line
            let dir = Vec2::new(cur_ang.cos(), cur_ang.sin());
            p.line_segment(
                [c + dir * 3.5, c + dir * (r_outer - 2.0)],
                Stroke::new(2.2_f32, accent),
            );
        }

        ui.label(
            egui::RichText::new(readout)
                .monospace()
                .size(10.5)
                .color(ui_style::TEXT_PRIMARY),
        );
        response
    })
    .inner
}
