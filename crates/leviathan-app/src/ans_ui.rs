// SPDX-License-Identifier: BSD-3-Clause
//! Hardware-studio inspector & drawable black-mastic glass plate OLED for
//! the Evgeny Murzin 1957 Soviet ANS Photosynth (`MurzinAns`).

use eframe::egui::{self, Color32, FontId, Pos2, Rect, Sense, Stroke, StrokeKind};
use leviathan_dsp::murzin_ans::{
    rasterize_ans_plate, AnsDiskScale, AnsParams, AnsPreset, AnsStroke, ANS_COLS, ANS_PARTIALS,
    ANS_PIXELS, MAX_ANS_STROKES,
};
use serde::{Deserialize, Serialize};

use crate::{audio_widgets, ui_style};

const FIELD_VIOLET: Color32 = Color32::from_rgb(198, 120, 255);
const FIELD_VIOLET_BG: Color32 = Color32::from_rgb(54, 30, 74);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StoredAnsStroke {
    pub x0: u8,
    pub y0: u8,
    pub x1: u8,
    pub y1: u8,
    pub width: u8,
    pub intensity: u8,
}

impl From<AnsStroke> for StoredAnsStroke {
    fn from(s: AnsStroke) -> Self {
        Self {
            x0: s.x0,
            y0: s.y0,
            x1: s.x1,
            y1: s.y1,
            width: s.width,
            intensity: s.intensity,
        }
    }
}

impl From<StoredAnsStroke> for AnsStroke {
    fn from(s: StoredAnsStroke) -> Self {
        Self {
            x0: s.x0,
            y0: s.y0,
            x1: s.x1,
            y1: s.y1,
            width: s.width,
            intensity: s.intensity,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StoredAns {
    pub base_hz: f32,
    pub scale: u8,
    pub scan_speed: f32,
    pub scan_pos: f32,
    pub stereo_slit: f32,
    pub cell_slew: f32,
    pub lamp_drive: f32,
    pub output_gain: f32,
    pub field_mask_mix: f32,
    pub mirror_y: bool,
    pub strokes: Vec<StoredAnsStroke>,
}

impl Default for StoredAns {
    fn default() -> Self {
        Self::from(AnsParams::default())
    }
}

impl From<AnsParams> for StoredAns {
    fn from(p: AnsParams) -> Self {
        let count = usize::from(p.stroke_count).min(MAX_ANS_STROKES);
        Self {
            base_hz: p.base_hz,
            scale: p.scale.index(),
            scan_speed: p.scan_speed,
            scan_pos: p.scan_pos,
            stereo_slit: p.stereo_slit,
            cell_slew: p.cell_slew,
            lamp_drive: p.lamp_drive,
            output_gain: p.output_gain,
            field_mask_mix: p.field_mask_mix,
            mirror_y: p.mirror_y,
            strokes: p.strokes[..count].iter().copied().map(Into::into).collect(),
        }
    }
}

impl From<StoredAns> for AnsParams {
    fn from(s: StoredAns) -> Self {
        let mut strokes = [AnsStroke::default(); MAX_ANS_STROKES];
        let count = s.strokes.len().min(MAX_ANS_STROKES);
        for (dst, src) in strokes[..count].iter_mut().zip(&s.strokes[..count]) {
            *dst = (*src).into();
        }
        Self {
            base_hz: s.base_hz,
            scale: AnsDiskScale::from_index(usize::from(s.scale)),
            scan_speed: s.scan_speed,
            scan_pos: s.scan_pos,
            stereo_slit: s.stereo_slit,
            cell_slew: s.cell_slew,
            lamp_drive: s.lamp_drive,
            output_gain: s.output_gain,
            field_mask_mix: s.field_mask_mix,
            mirror_y: s.mirror_y,
            stroke_count: count as u8,
            strokes,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct AnsToolState {
    erase: bool,
    brush_width: u8,
    drag_start: Option<(u8, u8)>,
    drag_cur: Option<(u8, u8)>,
}

impl Default for AnsToolState {
    fn default() -> Self {
        Self {
            erase: false,
            brush_width: 5,
            drag_start: None,
            drag_cur: None,
        }
    }
}

fn labeled_bar(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f32,
    min: f32,
    max: f32,
    accent: Color32,
    readout: &str,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(label).size(11.0).color(ui_style::TEXT_MUTED));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(egui::RichText::new(readout).monospace().size(11.0).color(ui_style::TEXT_PRIMARY));
        });
    });
    let w = ui.available_width().max(80.0);
    if audio_widgets::filled_param_bar(ui, value, min, max, accent, w).changed() {
        changed = true;
    }
    changed
}

/// Interactive black-mastic glass plate OLED: drag to scratch luminous optical filaments,
/// right-click (or toggle Erase) to paint black mastic back over scratches.
fn draw_mastic_plate_oled(
    ui: &mut egui::Ui,
    node_id: u16,
    params: &mut AnsParams,
    spec_word: Option<u8>,
    time_secs: f64,
    tool: &mut AnsToolState,
) -> bool {
    let mut changed = false;
    let width = ui.available_width().clamp(160.0, 360.0);
    let height = (width * 0.56).clamp(112.0, 176.0);
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, height), Sense::click_and_drag());

    let inner = rect.shrink(3.0);
    let pos_to_plate = |pos: Pos2| -> (u8, u8) {
        let nx = ((pos.x - inner.left()) / inner.width().max(1.0)).clamp(0.0, 1.0);
        // Y=0 is low pitch at bottom, Y=255 is high pitch at top
        let ny = (1.0 - (pos.y - inner.top()) / inner.height().max(1.0)).clamp(0.0, 1.0);
        ((nx * 255.0).round() as u8, (ny * 255.0).round() as u8)
    };
    let plate_to_pos = |px: u8, py: u8| -> Pos2 {
        Pos2::new(
            inner.left() + (f32::from(px) / 255.0) * inner.width(),
            inner.bottom() - (f32::from(py) / 255.0) * inner.height(),
        )
    };

    let secondary_drag = ui.input(|i| i.pointer.secondary_down());
    let active_erase = tool.erase || secondary_drag;

    if response.drag_started() {
        if let Some(pos) = response.interact_pointer_pos() {
            let pt = pos_to_plate(pos);
            tool.drag_start = Some(pt);
            tool.drag_cur = Some(pt);
        }
    } else if response.dragged() {
        if let Some(pos) = response.interact_pointer_pos() {
            tool.drag_cur = Some(pos_to_plate(pos));
        }
    } else if response.drag_stopped() {
        if let (Some((x0, y0)), Some((x1, y1))) = (tool.drag_start.take(), tool.drag_cur.take()) {
            let intensity = if active_erase { 0 } else { 235 };
            params.push_stroke(AnsStroke::new(x0, y0, x1, y1, tool.brush_width, intensity));
            changed = true;
        }
    } else if response.clicked() {
        if let Some(pos) = response.interact_pointer_pos() {
            let (x, y) = pos_to_plate(pos);
            let intensity = if active_erase { 0 } else { 235 };
            let x1 = x.saturating_add(12).min(255);
            params.push_stroke(AnsStroke::new(x, y, x1, y, tool.brush_width, intensity));
            changed = true;
        }
    }

    // Rasterize the actual 64x72 plate and paint at crisp sub-sampled 32x24 blocks for speed
    let mut plate = [0u8; ANS_PIXELS];
    rasterize_ans_plate(params, &mut plate);

    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, Color32::from_rgb(7, 9, 12));

    let disp_cols = 32usize;
    let disp_rows = 24usize;
    let cw = inner.width() / disp_cols as f32;
    let ch = inner.height() / disp_rows as f32;

    for r in 0..disp_rows {
        // Flip Y so low frequencies are at bottom, high frequencies at top
        let src_y = ((disp_rows - 1 - r) * (ANS_PARTIALS - 1)) / (disp_rows - 1);
        let py = inner.top() + r as f32 * ch;
        let row_off = src_y * ANS_COLS;
        for c in 0..disp_cols {
            let src_x = (c * (ANS_COLS - 1)) / (disp_cols - 1);
            let v = plate[row_off + src_x];
            if v > 4 {
                let n = f32::from(v) / 255.0;
                // Warm Soviet tungsten lamp / phosphor-gold scratch glow over black mastic
                let cr = (14.0 + 240.0 * n.powf(0.75)).clamp(0.0, 255.0) as u8;
                let cg = (12.0 + 210.0 * n.powf(1.05)).clamp(0.0, 255.0) as u8;
                let cb = (10.0 + 130.0 * n * n).clamp(0.0, 255.0) as u8;
                painter.rect_filled(
                    Rect::from_min_size(Pos2::new(inner.left() + c as f32 * cw, py), egui::vec2(cw + 0.5, ch + 0.5)),
                    0.0,
                    Color32::from_rgb(cr, cg, cb),
                );
            }
        }
    }

    // 8 spectral zone divider lines (matching the 8 Field Bus / Spec Byte octave zones)
    for z in 1..8 {
        let zy = inner.bottom() - (z as f32 / 8.0) * inner.height();
        painter.line_segment(
            [Pos2::new(inner.left(), zy), Pos2::new(inner.right(), zy)],
            Stroke::new(0.6_f32, Color32::from_rgba_unmultiplied(110, 128, 150, 38)),
        );
    }

    // Highlight active Spec Byte spectral zones along the right bezel edge
    let word = spec_word.unwrap_or(0);
    for z in 0..8 {
        if ((word >> z) & 1) != 0 {
            let y1 = inner.bottom() - (z as f32 / 8.0) * inner.height();
            let y0 = inner.bottom() - ((z + 1) as f32 / 8.0) * inner.height();
            painter.rect_filled(
                Rect::from_min_max(Pos2::new(inner.right() - 4.0, y0 + 1.0), Pos2::new(inner.right(), y1 - 1.0)),
                1.0,
                FIELD_VIOLET,
            );
        }
    }

    // Live stereo photocell scan slits (L = amber, R = cyan)
    let phase = (time_secs * f64::from(params.scan_speed) * 0.42 + f64::from(params.scan_pos)).rem_euclid(1.0) as f32;
    let phase_r = (phase + params.stereo_slit * 0.18).rem_euclid(1.0);
    let slit_l_x = inner.left() + phase * inner.width();
    let slit_r_x = inner.left() + phase_r * inner.width();

    painter.line_segment(
        [Pos2::new(slit_r_x, inner.top()), Pos2::new(slit_r_x, inner.bottom())],
        Stroke::new(1.4_f32, Color32::from_rgba_unmultiplied(76, 208, 232, 165)),
    );
    painter.line_segment(
        [Pos2::new(slit_l_x, inner.top()), Pos2::new(slit_l_x, inner.bottom())],
        Stroke::new(1.8_f32, ui_style::ACCENT_AMBER),
    );

    // Rubber-band live preview while scratching a new filament
    if let (Some((x0, y0)), Some((x1, y1))) = (tool.drag_start, tool.drag_cur) {
        let p0 = plate_to_pos(x0, y0);
        let p1 = plate_to_pos(x1, y1);
        let col = if active_erase { ui_style::ACCENT_RED } else { Color32::WHITE };
        painter.line_segment([p0, p1], Stroke::new(2.0_f32, col));
        if params.mirror_y {
            let m0 = plate_to_pos(x0, 255 - y0);
            let m1 = plate_to_pos(x1, 255 - y1);
            painter.line_segment([m0, m1], Stroke::new(1.4_f32, FIELD_VIOLET));
        }
    }

    // Top HUD overlay
    let hud = Rect::from_min_size(Pos2::new(inner.left() + 2.0, inner.top() + 2.0), egui::vec2(inner.width() - 8.0, 14.0));
    painter.rect_filled(hud, 2.0, Color32::from_rgba_unmultiplied(8, 10, 14, 185));
    let word_txt = spec_word.map(|w| format!("0x{w:02X}")).unwrap_or_else(|| "72-TRACK".into());
    painter.text(
        Pos2::new(hud.left() + 4.0, hud.center().y),
        egui::Align2::LEFT_CENTER,
        format!(
            "ANS {}  {:.0}Hz  {}/{}  {word_txt}",
            params.scale.short_tag(),
            params.base_hz,
            params.stroke_count,
            MAX_ANS_STROKES
        ),
        FontId::monospace(9.2),
        ui_style::ACCENT_AMBER,
    );

    painter.rect_stroke(
        rect,
        4.0,
        Stroke::new(
            1.2_f32,
            if response.hovered() || response.dragged() {
                ui_style::ACCENT_AMBER
            } else {
                ui_style::BORDER_STRONG
            },
        ),
        StrokeKind::Inside,
    );

    let _ = node_id;
    response.on_hover_text(
        "Black-mastic optical glass plate · Drag to scratch luminous filaments (right-drag or Erase to paint black mastic back)",
    );

    changed
}

pub fn draw_ans_editor(
    ui: &mut egui::Ui,
    node_id: u16,
    params: &mut AnsParams,
    spec_word: Option<u8>,
    time_secs: f64,
) -> bool {
    let mut changed = false;

    let state_id = ui.id().with(("ans_tool_state", node_id));
    let mut tool = ui
        .ctx()
        .data(|d| d.get_temp::<AnsToolState>(state_id))
        .unwrap_or_default();

    // Preset strip
    ui.horizontal_wrapped(|ui| {
        ui.label(egui::RichText::new("Plates").small().color(ui_style::TEXT_MUTED));
        for preset in AnsPreset::ALL {
            if ui.button(preset.label()).clicked() {
                *params = preset.params();
                changed = true;
            }
        }
    });

    let avail = ui.available_width();
    let draw_plate_card = |ui: &mut egui::Ui, params: &mut AnsParams, tool: &mut AnsToolState, changed: &mut bool| {
        audio_widgets::section_card(ui, "Murzin Mastic Glass Plate OLED", ui_style::ACCENT_AMBER, |ui| {
            *changed |= draw_mastic_plate_oled(ui, node_id, params, spec_word, time_secs, tool);
            ui.add_space(4.0);
            // Scratch / Erase + brush size + Mirror Y + Undo / Clear toolbar
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                if audio_widgets::accent_button(
                    ui, "Scratch", !tool.erase, ui_style::ACCENT_AMBER_BG, ui_style::ACCENT_AMBER, Color32::WHITE,
                ).clicked() {
                    tool.erase = false;
                }
                if audio_widgets::accent_button(
                    ui, "Erase", tool.erase, Color32::from_rgb(72, 24, 28), ui_style::ACCENT_RED, Color32::WHITE,
                ).clicked() {
                    tool.erase = true;
                }
                for (lbl, w) in [("Razor", 2u8), ("Stylus", 5), ("Band", 11)] {
                    if audio_widgets::accent_button(
                        ui, lbl, tool.brush_width == w, ui_style::ACCENT_CYAN_DIM, ui_style::ACCENT_CYAN, Color32::WHITE,
                    ).clicked() {
                        tool.brush_width = w;
                    }
                }
                if audio_widgets::accent_button(
                    ui, "Mirror Y", params.mirror_y, FIELD_VIOLET_BG, FIELD_VIOLET, Color32::WHITE,
                ).clicked() {
                    params.mirror_y = !params.mirror_y;
                    *changed = true;
                }
                if ui.button("Remove last stroke")
                    .on_hover_text("Remove one stroke; Undo patch can restore it").clicked() && params.pop_stroke() {
                    *changed = true;
                }
                if ui.button("Clear").clicked() && params.stroke_count > 0 {
                    params.clear_plate();
                    *changed = true;
                }
            });
        });
    };

    let draw_controls_col = |ui: &mut egui::Ui, params: &mut AnsParams, changed: &mut bool| {
        audio_widgets::section_card(ui, "Optical Disk & Transport", ui_style::ACCENT_CYAN, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                for scale in AnsDiskScale::ALL {
                    let active = params.scale == scale;
                    if audio_widgets::accent_button(
                        ui, scale.label(), active, ui_style::ACCENT_CYAN_DIM, ui_style::ACCENT_CYAN, Color32::WHITE,
                    ).clicked() && !active {
                        params.scale = scale;
                        *changed = true;
                    }
                }
            });
            ui.add_space(4.0);
            if ui.available_width() >= 250.0 {
                ui.columns(4, |cols| {
                    let hz_s = format!("{:.0}Hz", params.base_hz);
                    let mut hz_n = ((params.base_hz / 32.0).log2() / (520.0_f32 / 32.0).log2()).clamp(0.0, 1.0);
                    if audio_widgets::rotary_knob(
                        &mut cols[0], "BASE HZ", &mut hz_n, 0.0, 1.0, 0.44, ui_style::ACCENT_CYAN, &hz_s,
                    ).changed() {
                        params.base_hz = (32.0 * (520.0_f32 / 32.0).powf(hz_n)).clamp(32.0, 520.0);
                        *changed = true;
                    }
                    let spd_s = format!("{:+.0}%", params.scan_speed * 100.0);
                    if audio_widgets::rotary_knob(
                        &mut cols[1], "SCAN SPD", &mut params.scan_speed, -1.0, 1.0, 0.14, ui_style::ACCENT_AMBER, &spd_s,
                    ).changed() {
                        *changed = true;
                    }
                    let pos_s = format!("{:.0}%", params.scan_pos * 100.0);
                    if audio_widgets::rotary_knob(
                        &mut cols[2], "SCAN POS", &mut params.scan_pos, 0.0, 1.0, 0.0, ui_style::ACCENT_CYAN, &pos_s,
                    ).changed() {
                        *changed = true;
                    }
                    let slt_s = format!("{:.0}%", params.stereo_slit * 100.0);
                    if audio_widgets::rotary_knob(
                        &mut cols[3], "SLIT W", &mut params.stereo_slit, 0.0, 1.0, 0.28, ui_style::ACCENT_CYAN, &slt_s,
                    ).changed() {
                        *changed = true;
                    }
                });
            } else {
                let hz_s = format!("{:.0}Hz", params.base_hz);
                *changed |= labeled_bar(ui, "Base Hz", &mut params.base_hz, 32.0, 520.0, ui_style::ACCENT_CYAN, &hz_s);
                let spd_s = format!("{:+.0}%", params.scan_speed * 100.0);
                *changed |= labeled_bar(ui, "Scan speed", &mut params.scan_speed, -1.0, 1.0, ui_style::ACCENT_AMBER, &spd_s);
                let pos_s = format!("{:.0}%", params.scan_pos * 100.0);
                *changed |= labeled_bar(ui, "Scan position", &mut params.scan_pos, 0.0, 1.0, ui_style::ACCENT_CYAN, &pos_s);
                let slt_s = format!("{:.0}%", params.stereo_slit * 100.0);
                *changed |= labeled_bar(ui, "Stereo slit offset", &mut params.stereo_slit, 0.0, 1.0, ui_style::ACCENT_CYAN, &slt_s);
            }
        });

        ui.add_space(6.0);

        audio_widgets::section_card(ui, "CdS Photocells & Optical Mask", FIELD_VIOLET, |ui| {
            if ui.available_width() >= 220.0 {
                ui.columns(3, |cols| {
                    let slew_ms = 12.0 + params.cell_slew * params.cell_slew * 540.0;
                    let slw_s = format!("{:.0}ms", slew_ms);
                    if audio_widgets::rotary_knob(
                        &mut cols[0], "CELL SLEW", &mut params.cell_slew, 0.0, 1.0, 0.58, ui_style::ACCENT_AMBER, &slw_s,
                    ).changed() {
                        *changed = true;
                    }
                    let lmp_s = format!("{:.0}%", params.lamp_drive * 100.0);
                    if audio_widgets::rotary_knob(
                        &mut cols[1], "LAMP DRV", &mut params.lamp_drive, 0.0, 1.0, 0.65, ui_style::ACCENT_AMBER, &lmp_s,
                    ).changed() {
                        *changed = true;
                    }
                    let msk_s = format!("{:.0}%", params.field_mask_mix * 100.0);
                    if audio_widgets::rotary_knob(
                        &mut cols[2], "FIELD MSK", &mut params.field_mask_mix, 0.0, 1.0, 0.45, FIELD_VIOLET, &msk_s,
                    ).changed() {
                        *changed = true;
                    }
                });
            } else {
                let slew_ms = 12.0 + params.cell_slew * params.cell_slew * 540.0;
                let slw_s = format!("{:.0}ms", slew_ms);
                *changed |= labeled_bar(ui, "CdS cell slew", &mut params.cell_slew, 0.0, 1.0, ui_style::ACCENT_AMBER, &slw_s);
                let lmp_s = format!("{:.0}%", params.lamp_drive * 100.0);
                *changed |= labeled_bar(ui, "Tungsten lamp drive", &mut params.lamp_drive, 0.0, 1.0, ui_style::ACCENT_AMBER, &lmp_s);
                let msk_s = format!("{:.0}%", params.field_mask_mix * 100.0);
                *changed |= labeled_bar(ui, "Field Bus optical mask", &mut params.field_mask_mix, 0.0, 1.0, FIELD_VIOLET, &msk_s);
            }
            let gain = format!("{:.2}×", params.output_gain);
            *changed |= labeled_bar(ui, "Output gain", &mut params.output_gain, 0.0, 2.0, ui_style::ACCENT_AMBER, &gain);
        });
    };

    if avail >= 560.0 {
        let gap = 8.0_f32;
        let left_w = (avail * 0.46).clamp(240.0, 320.0);
        let right_w = (avail - left_w - gap).max(250.0);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            ui.allocate_ui_with_layout(egui::vec2(left_w, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_max_width(left_w);
                draw_plate_card(ui, params, &mut tool, &mut changed);
            });
            ui.allocate_ui_with_layout(egui::vec2(right_w, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_max_width(right_w);
                draw_controls_col(ui, params, &mut changed);
            });
        });
    } else {
        draw_plate_card(ui, params, &mut tool, &mut changed);
        ui.add_space(6.0);
        draw_controls_col(ui, params, &mut changed);
    }

    ui.ctx().data_mut(|d| d.insert_temp(state_id, tool));
    changed
}

/// Renders a miniature glowing ANS mastic glass plate preview directly inside a Patch Studio module OLED.
pub fn paint_mini_ans_oled(
    painter: &egui::Painter,
    rect: Rect,
    params: &AnsParams,
    spec_word: Option<u8>,
) {
    let strip_w = 50.0_f32.min((rect.width() * 0.36).max(28.0));
    let strip_h = (rect.height() - 4.0).clamp(12.0, 19.0);
    let strip = Rect::from_min_size(
        Pos2::new(rect.left() + 4.0, rect.center().y - strip_h * 0.5),
        egui::vec2(strip_w, strip_h),
    );
    painter.rect_filled(strip, 1.5, Color32::from_rgb(7, 9, 12));

    let count = usize::from(params.stroke_count).min(MAX_ANS_STROKES);
    for s in &params.strokes[..count] {
        if s.intensity == 0 {
            continue;
        }
        let p0 = Pos2::new(
            strip.left() + (f32::from(s.x0) / 255.0) * strip.width(),
            strip.bottom() - (f32::from(s.y0) / 255.0) * strip.height(),
        );
        let p1 = Pos2::new(
            strip.left() + (f32::from(s.x1) / 255.0) * strip.width(),
            strip.bottom() - (f32::from(s.y1) / 255.0) * strip.height(),
        );
        painter.line_segment([p0, p1], Stroke::new(1.1_f32, ui_style::ACCENT_AMBER));
    }
    // Miniature cyan photocell slit indicator
    let slit_x = strip.left() + params.scan_pos.clamp(0.0, 1.0) * strip.width();
    painter.line_segment(
        [Pos2::new(slit_x, strip.top() + 1.0), Pos2::new(slit_x, strip.bottom() - 1.0)],
        Stroke::new(1.0_f32, ui_style::ACCENT_CYAN),
    );
    painter.rect_stroke(strip, 1.5, Stroke::new(0.8_f32, ui_style::ACCENT_AMBER), StrokeKind::Inside);

    let word_txt = spec_word
        .map(|w| format!("0x{w:02X}"))
        .unwrap_or_else(|| format!("{}s", params.stroke_count));
    painter.text(
        Pos2::new(strip.right() + 6.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        format!("{} {:.0}Hz {word_txt}", params.scale.short_tag(), params.base_hz),
        FontId::monospace(8.4),
        ui_style::TEXT_PRIMARY,
    );
}

const KB3_LABELS: [&str; 9] = ["16'", "5⅓'", "8'", "4'", "2⅔'", "2'", "1⅗'", "1⅓'", "1'"];

fn kb3_drawbar_color(idx: usize) -> Color32 {
    match idx {
        0 | 1 => Color32::from_rgb(184, 118, 68), // brown sub-octave drawbars
        2 | 3 | 5 | 8 => Color32::from_rgb(226, 222, 210), // ivory octave drawbars
        _ => Color32::from_rgb(112, 138, 162),    // slate/black mutation drawbars
    }
}

/// Miniature 9-drawbar OLED for `K2600Kb3` module faceplates.
pub fn paint_mini_kb3_oled(painter: &egui::Painter, rect: Rect, drawbars: &[u8; 9], percussion: bool) {
    let x0 = rect.left() + 6.0;
    let bar_w = 6.0_f32;
    let gap = 2.5_f32;
    let top = rect.top() + 3.0;
    let max_h = (rect.height() - 6.0).max(8.0);
    for (i, &stop) in drawbars.iter().enumerate() {
        let bx = x0 + i as f32 * (bar_w + gap);
        let h = ((f32::from(stop.min(8)) / 8.0) * max_h).max(1.5);
        let col = kb3_drawbar_color(i);
        painter.rect_filled(
            Rect::from_min_size(Pos2::new(bx, top), egui::vec2(bar_w, h)),
            1.0,
            col,
        );
    }
    painter.text(
        Pos2::new(x0 + 9.0 * (bar_w + gap) + 6.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        if percussion { "79W PERC" } else { "79W ORGAN" },
        FontId::monospace(8.4),
        ui_style::ACCENT_AMBER,
    );
}

/// Hardware-studio 9-drawbar inspector for Kurzweil K2600 KB3 Electromagnetic Tonewheel Organ.
pub fn draw_kb3_editor(
    ui: &mut egui::Ui,
    drawbars: &mut [u8; 9],
    percussion: &mut bool,
    percussion_high: &mut bool,
    percussion_fast: &mut bool,
    keyclick: &mut u8,
    gain: &mut f32,
) -> bool {
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        ui.label(egui::RichText::new("Registrations").small().color(ui_style::TEXT_MUTED));
        for (name, bars, perc, hi, fast) in [
            ("Coil Ghost", [8, 0, 8, 6, 0, 4, 0, 5, 7], true, true, false),
            ("Cathedral Full", [8, 8, 8, 8, 8, 8, 8, 8, 8], false, false, true),
            ("Jazz 888", [8, 8, 8, 0, 0, 0, 0, 0, 0], true, false, true),
            ("Glass Flute", [0, 0, 8, 8, 0, 4, 0, 2, 0], true, true, true),
            ("Sub Pedal", [8, 4, 6, 0, 0, 0, 0, 0, 2], false, false, false),
        ] {
            if ui.button(name).clicked() {
                *drawbars = bars;
                *percussion = perc;
                *percussion_high = hi;
                *percussion_fast = fast;
                changed = true;
            }
        }
    });

    audio_widgets::section_card(ui, "K2600 KB3 Tonewheel Drawbars (79 Wheels)", ui_style::ACCENT_AMBER, |ui| {
        ui.columns(9, |cols| {
            for i in 0..9 {
                let col = kb3_drawbar_color(i);
                cols[i].vertical_centered(|ui| {
                    ui.label(egui::RichText::new(KB3_LABELS[i]).monospace().size(9.5).color(ui_style::TEXT_MUTED));
                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(18.0, 68.0), Sense::click_and_drag());
                    if resp.clicked() || resp.dragged() {
                        if let Some(p) = resp.interact_pointer_pos() {
                            let norm = ((p.y - rect.top()) / rect.height()).clamp(0.0, 1.0);
                            let next = (norm * 8.0).round() as u8;
                            if next != drawbars[i] {
                                drawbars[i] = next;
                                changed = true;
                            }
                        }
                    }
                    let painter = ui.painter_at(rect);
                    painter.rect_filled(rect, 2.0, ui_style::BG_WELL);
                    let pull_h = (f32::from(drawbars[i].min(8)) / 8.0) * (rect.height() - 10.0) + 8.0;
                    let shaft = Rect::from_min_size(Pos2::new(rect.left() + 5.0, rect.top() + 1.0), egui::vec2(8.0, pull_h - 6.0));
                    painter.rect_filled(shaft, 1.0, Color32::from_rgb(76, 84, 94));
                    let cap = Rect::from_min_size(Pos2::new(rect.left() + 2.0, rect.top() + pull_h - 8.0), egui::vec2(14.0, 9.0));
                    painter.rect_filled(cap, 2.0, col);
                    painter.rect_stroke(rect, 2.0, Stroke::new(1.0_f32, ui_style::BORDER_SUBTLE), StrokeKind::Inside);
                    ui.label(egui::RichText::new(format!("{}", drawbars[i])).monospace().size(10.0).color(ui_style::TEXT_PRIMARY));
                });
            }
        });
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            if audio_widgets::accent_button(ui, "Percussion", *percussion, ui_style::ACCENT_AMBER_BG, ui_style::ACCENT_AMBER, Color32::WHITE).clicked() {
                *percussion = !*percussion;
                changed = true;
            }
            if audio_widgets::accent_button(ui, if *percussion_high { "3rd Harm" } else { "2nd Harm" }, *percussion_high, ui_style::ACCENT_CYAN_DIM, ui_style::ACCENT_CYAN, Color32::WHITE).clicked() {
                *percussion_high = !*percussion_high;
                changed = true;
            }
            if audio_widgets::accent_button(ui, if *percussion_fast { "Fast Decay" } else { "Slow Decay" }, *percussion_fast, ui_style::ACCENT_CYAN_DIM, ui_style::ACCENT_CYAN, Color32::WHITE).clicked() {
                *percussion_fast = !*percussion_fast;
                changed = true;
            }
            let mut kc = f32::from(*keyclick);
            if ui.add(egui::Slider::new(&mut kc, 0.0..=127.0).fixed_decimals(0).text("Keyclick")).changed() {
                *keyclick = kc.round() as u8;
                changed = true;
            }
            if ui.add(egui::Slider::new(gain, 0.1..=2.0).text("Gain")).changed() {
                changed = true;
            }
        });
    });

    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_ans_roundtrips_all_presets() {
        for preset in AnsPreset::ALL {
            let orig = preset.params();
            let stored = StoredAns::from(orig);
            let json = serde_json::to_string(&stored).expect("serialize");
            let back: StoredAns = serde_json::from_str(&json).expect("deserialize");
            let decoded = AnsParams::from(back);
            assert_eq!(orig, decoded);
            assert!(decoded.is_valid());
        }
    }

    #[test]
    fn ans_editor_fits_narrow_and_wide_panes_without_mutating() {
        let ctx = egui::Context::default();
        for width in [280.0_f32, 440.0, 640.0] {
            let mut params = AnsPreset::CoilAnsDrone.params();
            let before = params;
            let mut changed = false;
            let mut overflow = 0.0_f32;
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.allocate_ui(egui::vec2(width, 600.0), |ui| {
                        let right = ui.max_rect().right();
                        changed = draw_ans_editor(ui, 2, &mut params, Some(0x6D), 2.5);
                        overflow = ui.min_rect().right() - right;
                    });
                });
            });
            assert!(!changed, "untouched ANS editor mutated at width {width}");
            assert_eq!(params, before);
            assert!(overflow <= 2.0, "ANS editor overflowed width {width} by {overflow}");
        }
    }
}
