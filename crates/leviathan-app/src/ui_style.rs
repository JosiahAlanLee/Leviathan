//! Shared presentation for the tracker, inspectors, and native patch window.
use eframe::egui::{self, Color32, FontId, Stroke, TextStyle};

pub fn configure(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    style.text_styles.insert(TextStyle::Body, FontId::proportional(14.0));
    style.text_styles.insert(TextStyle::Button, FontId::proportional(13.0));
    style.text_styles.insert(TextStyle::Monospace, FontId::monospace(13.0));
    style.text_styles.insert(TextStyle::Small, FontId::proportional(11.0));
    style.text_styles.insert(TextStyle::Heading, FontId::proportional(18.0));
    style.spacing.item_spacing = egui::vec2(8.0, 5.0);
    style.spacing.button_padding = egui::vec2(7.0, 3.0);
    style.spacing.interact_size.y = 22.0;
    style.spacing.text_edit_width = 180.0;
    style.spacing.slider_width = 96.0;

    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = Color32::from_rgb(22, 27, 33);
    visuals.window_fill = Color32::from_rgb(27, 33, 41);
    visuals.extreme_bg_color = Color32::from_rgb(14, 19, 25);
    visuals.faint_bg_color = Color32::from_rgb(29, 36, 44);
    visuals.code_bg_color = Color32::from_rgb(29, 36, 44);
    visuals.window_stroke = Stroke::new(1.0_f32, Color32::from_rgb(66, 80, 96));
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(202, 213, 226));
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(48, 60, 73));
    visuals.widgets.noninteractive.weak_bg_fill = visuals.panel_fill;
    visuals.widgets.inactive.bg_fill = Color32::from_rgb(43, 53, 65);
    visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(35, 44, 55);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(216, 227, 238));
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(48, 72, 91);
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(42, 62, 80);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.active.bg_fill = Color32::from_rgb(35, 98, 123);
    visuals.widgets.active.weak_bg_fill = Color32::from_rgb(32, 83, 105);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.selection.bg_fill = Color32::from_rgb(25, 91, 119);
    visuals.selection.stroke = Stroke::new(1.0_f32, Color32::from_rgb(155, 230, 244));
    visuals.hyperlink_color = Color32::from_rgb(125, 211, 231);
    visuals.warn_fg_color = Color32::from_rgb(246, 200, 111);
    visuals.error_fg_color = Color32::from_rgb(255, 150, 145);
    style.visuals = visuals;
    ctx.set_style(style);
}
