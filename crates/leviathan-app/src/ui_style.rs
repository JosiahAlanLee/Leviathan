//! Shared hardware-studio presentation for the tracker, inspectors, and native patch window.
use eframe::egui::{self, Color32, CornerRadius, FontId, Margin, Stroke, TextStyle};
use leviathan_core::NUM_LANES;
#[cfg(not(target_os = "android"))]
use eframe::egui::{FontData, FontDefinitions, FontFamily};

pub const BG_CHASSIS: Color32 = Color32::from_rgb(17, 21, 26);
pub const BG_WELL: Color32 = Color32::from_rgb(11, 14, 18);
pub const BG_SURFACE: Color32 = Color32::from_rgb(23, 29, 36);
pub const BG_CONTROL: Color32 = Color32::from_rgb(33, 41, 51);
pub const BG_CONTROL_HOVER: Color32 = Color32::from_rgb(42, 56, 70);
pub const BORDER_SUBTLE: Color32 = Color32::from_rgb(40, 50, 62);
pub const BORDER_STRONG: Color32 = Color32::from_rgb(60, 75, 92);

pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(224, 232, 240);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(138, 152, 168);
pub const TEXT_DIM: Color32 = Color32::from_rgb(86, 98, 112);

pub const ACCENT_CYAN: Color32 = Color32::from_rgb(76, 208, 232);
pub const ACCENT_CYAN_DIM: Color32 = Color32::from_rgb(24, 82, 102);
pub const ACCENT_AMBER: Color32 = Color32::from_rgb(242, 174, 68);
pub const ACCENT_AMBER_BG: Color32 = Color32::from_rgb(82, 54, 18);
pub const ACCENT_EMERALD: Color32 = Color32::from_rgb(64, 212, 142);
pub const ACCENT_EMERALD_BG: Color32 = Color32::from_rgb(20, 74, 52);
pub const ACCENT_RED: Color32 = Color32::from_rgb(242, 92, 92);

/// Per-lane identity colors.
pub const LANE_COLORS: [Color32; NUM_LANES] = [
    Color32::from_rgb(236, 126, 86),  // L1 KICK  - warm rust/coral
    Color32::from_rgb(76, 204, 232),  // L2 FM4   - cyan
    Color32::from_rgb(126, 152, 242), // L3 SUB   - indigo
    Color32::from_rgb(96, 214, 178),  // L4 AIR   - seafoam
    Color32::from_rgb(240, 186, 78),  // L5 SMPL  - amber gold
    Color32::from_rgb(164, 222, 92),  // L6 ACID  - acid lime
    Color32::from_rgb(226, 136, 193), // L7      - rose
    Color32::from_rgb(166, 145, 234), // L8      - violet
];

pub fn lane_color(lane: usize) -> Color32 {
    LANE_COLORS[lane % LANE_COLORS.len()]
}

pub fn panel_frame() -> egui::Frame {
    egui::Frame::NONE
        .fill(BG_CHASSIS)
        .inner_margin(Margin::symmetric(8, 5))
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
}

/// Append a system fallback font when present so mathematical/musical symbols
/// like `→`, `▶`, `♯`, `♭`, `−`, and `×` render cleanly instead of tofu boxes.
#[cfg(not(target_os = "android"))]
fn install_symbol_fallback_font(ctx: &egui::Context) {
    let candidates = [
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/liberation2/LiberationSans-Regular.ttf",
        "/usr/share/fonts/truetype/ubuntu/Ubuntu-R.ttf",
        "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
    ];
    let Some(bytes) = candidates.iter().find_map(|path| std::fs::read(path).ok()) else {
        return;
    };
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        "system_symbols".to_owned(),
        FontData::from_owned(bytes).into(),
    );
    if let Some(prop) = fonts.families.get_mut(&FontFamily::Proportional) {
        prop.push("system_symbols".to_owned());
    }
    if let Some(mono) = fonts.families.get_mut(&FontFamily::Monospace) {
        mono.push("system_symbols".to_owned());
    }
    ctx.set_fonts(fonts);
}

#[cfg(target_os = "android")]
fn install_symbol_fallback_font(_ctx: &egui::Context) {}

pub fn configure(ctx: &egui::Context) {
    install_symbol_fallback_font(ctx);

    let mut style = (*ctx.style()).clone();
    style.text_styles.insert(TextStyle::Body, FontId::proportional(13.5));
    style.text_styles.insert(TextStyle::Button, FontId::proportional(12.5));
    style.text_styles.insert(TextStyle::Monospace, FontId::monospace(13.0));
    style.text_styles.insert(TextStyle::Small, FontId::proportional(11.0));
    style.text_styles.insert(TextStyle::Heading, FontId::proportional(16.0));
    style.spacing.item_spacing = egui::vec2(6.0, 5.0);
    style.spacing.button_padding = egui::vec2(7.0, 3.0);
    style.spacing.interact_size.y = 22.0;
    style.spacing.text_edit_width = 160.0;
    style.spacing.slider_width = 92.0;

    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG_CHASSIS;
    visuals.window_fill = BG_SURFACE;
    visuals.extreme_bg_color = BG_WELL;
    visuals.faint_bg_color = Color32::from_rgb(21, 27, 34);
    visuals.code_bg_color = BG_SURFACE;
    visuals.window_stroke = Stroke::new(1.0_f32, BORDER_STRONG);
    visuals.window_corner_radius = CornerRadius::same(4);
    visuals.menu_corner_radius = CornerRadius::same(4);

    let r = CornerRadius::same(3);
    visuals.widgets.noninteractive.corner_radius = r;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.widgets.noninteractive.weak_bg_fill = BG_CHASSIS;

    visuals.widgets.inactive.corner_radius = r;
    visuals.widgets.inactive.bg_fill = BG_CONTROL;
    visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(26, 33, 41);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);

    visuals.widgets.hovered.corner_radius = r;
    visuals.widgets.hovered.bg_fill = BG_CONTROL_HOVER;
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(35, 48, 62);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, ACCENT_CYAN);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);

    visuals.widgets.active.corner_radius = r;
    visuals.widgets.active.bg_fill = ACCENT_CYAN_DIM;
    visuals.widgets.active.weak_bg_fill = Color32::from_rgb(22, 68, 86);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, ACCENT_CYAN);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);

    visuals.selection.bg_fill = ACCENT_CYAN_DIM;
    visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT_CYAN);
    visuals.hyperlink_color = ACCENT_CYAN;
    visuals.warn_fg_color = ACCENT_AMBER;
    visuals.error_fg_color = ACCENT_RED;

    style.visuals = visuals;
    ctx.set_style(style);
}
