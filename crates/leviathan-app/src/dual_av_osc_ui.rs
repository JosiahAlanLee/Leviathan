// SPDX-License-Identifier: BSD-3-Clause
//! Hardware-studio inspector & live interactive Chladni Optical Plate OLED for
//! the Fischinger / HydraPy / Chladni Dual A/V Oscillator (`DualAvOsc`).

use eframe::egui::{self, Color32, FontId, Pos2, Rect, Sense, Stroke, StrokeKind};
use leviathan_dsp::dual_av_osc::{
    eval_plate_sample, DualAvOscParams, DualAvOscPreset, OscShape, PlateMode,
};
use serde::{Deserialize, Serialize};

use crate::{audio_widgets, ui_style};

const FIELD_VIOLET: Color32 = Color32::from_rgb(198, 120, 255);
const FIELD_VIOLET_BG: Color32 = Color32::from_rgb(54, 30, 74);

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StoredDualAvOsc {
    pub base_hz: f32,
    pub ratio_b: f32,
    pub shape_a: u8,
    pub shape_b: u8,
    pub plate_mode: u8,
    pub spatial_m: f32,
    pub spatial_n: f32,
    pub cross_mod: f32,
    pub optic_fb: f32,
    pub plate_persist: f32,
    pub fb_warp: f32,
    pub kaleid: u8,
    pub probe_x: f32,
    pub probe_y: f32,
    pub scan_orbit: f32,
    pub plate_mix: f32,
}

impl Default for StoredDualAvOsc {
    fn default() -> Self {
        Self::from(DualAvOscParams::default())
    }
}

impl From<DualAvOscParams> for StoredDualAvOsc {
    fn from(p: DualAvOscParams) -> Self {
        Self {
            base_hz: p.base_hz,
            ratio_b: p.ratio_b,
            shape_a: p.shape_a.index(),
            shape_b: p.shape_b.index(),
            plate_mode: p.plate_mode.index(),
            spatial_m: p.spatial_m,
            spatial_n: p.spatial_n,
            cross_mod: p.cross_mod,
            optic_fb: p.optic_fb,
            plate_persist: p.plate_persist,
            fb_warp: p.fb_warp,
            kaleid: p.kaleid,
            probe_x: p.probe_x,
            probe_y: p.probe_y,
            scan_orbit: p.scan_orbit,
            plate_mix: p.plate_mix,
        }
    }
}

impl From<StoredDualAvOsc> for DualAvOscParams {
    fn from(s: StoredDualAvOsc) -> Self {
        Self {
            base_hz: s.base_hz,
            ratio_b: s.ratio_b,
            shape_a: OscShape::from_index(usize::from(s.shape_a)),
            shape_b: OscShape::from_index(usize::from(s.shape_b)),
            plate_mode: PlateMode::from_index(usize::from(s.plate_mode)),
            spatial_m: s.spatial_m,
            spatial_n: s.spatial_n,
            cross_mod: s.cross_mod,
            optic_fb: s.optic_fb,
            plate_persist: s.plate_persist,
            fb_warp: s.fb_warp,
            kaleid: s.kaleid,
            probe_x: s.probe_x,
            probe_y: s.probe_y,
            scan_orbit: s.scan_orbit,
            plate_mix: s.plate_mix,
        }
    }
}

/// Interactive recessed 2D Chladni / Hydra optical plate OLED.
/// Dragging anywhere on the plate steers `(probe_x, probe_y)` directly inside the feedback loop.
fn draw_chladni_plate_oled(
    ui: &mut egui::Ui,
    params: &mut DualAvOscParams,
    optic_word: Option<u8>,
    time_secs: f64,
) -> bool {
    let mut changed = false;
    let side = ui.available_width().clamp(112.0, 176.0);
    let (rect, response) = ui.allocate_exact_size(egui::vec2(side, side), Sense::click_and_drag());

    if response.clicked() || response.dragged() {
        if let Some(pos) = response.interact_pointer_pos() {
            let nx = (((pos.x - rect.left()) / rect.width()) * 2.0 - 1.0).clamp(-0.95, 0.95);
            let ny = (((pos.y - rect.top()) / rect.height()) * 2.0 - 1.0).clamp(-0.95, 0.95);
            if (nx - params.probe_x).abs() > 1e-4 || (ny - params.probe_y).abs() > 1e-4 {
                params.probe_x = nx;
                params.probe_y = ny;
                changed = true;
            }
        }
    }

    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, ui_style::BG_WELL);

    // Live 26x26 Chladni / Hydra standing-wave nodal sand rendering
    let grid_n = 26usize;
    let inner = rect.shrink(3.0);
    let cell_w = inner.width() / grid_n as f32;
    let cell_h = inner.height() / grid_n as f32;

    let drift = (time_secs * (0.14 + 0.30 * f64::from(params.optic_fb))) as f32;
    let phase_a = drift.fract();
    let phase_b = (drift * 0.67 + 0.25).fract();
    let persist_glow = 0.25 + 0.75 * params.plate_persist;

    for gy in 0..grid_n {
        let y = (gy as f32 + 0.5) / grid_n as f32 * 2.0 - 1.0;
        let py = inner.top() + gy as f32 * cell_h;
        for gx in 0..grid_n {
            let x = (gx as f32 + 0.5) / grid_n as f32 * 2.0 - 1.0;
            let px = inner.left() + gx as f32 * cell_w;
            let (wave, nodal) = eval_plate_sample(
                params,
                phase_a,
                phase_b,
                params.spatial_m,
                params.spatial_n,
                x,
                y,
            );
            // Map nodal sand ridge (bright amber-gold + cyan halo) over deep obsidian well
            let sand = nodal * nodal;
            let halo = nodal * (0.4 + 0.6 * persist_glow);
            let pos_w = wave.max(0.0);
            let neg_w = (-wave).max(0.0);

            let r = (10.0 + 235.0 * sand + 45.0 * halo * params.optic_fb + 28.0 * pos_w)
                .clamp(0.0, 255.0) as u8;
            let g = (14.0 + 195.0 * sand + 95.0 * halo + 22.0 * neg_w)
                .clamp(0.0, 255.0) as u8;
            let b = (20.0 + 110.0 * sand + 135.0 * halo + 65.0 * neg_w * params.plate_persist)
                .clamp(0.0, 255.0) as u8;

            let cell_rect = Rect::from_min_size(Pos2::new(px, py), egui::vec2(cell_w + 0.5, cell_h + 0.5));
            painter.rect_filled(cell_rect, 0.0, Color32::from_rgb(r, g, b));
        }
    }

    // Subtle calibration crosshairs
    let mid = inner.center();
    let hair = Color32::from_rgba_unmultiplied(120, 150, 180, 55);
    painter.line_segment([Pos2::new(inner.left(), mid.y), Pos2::new(inner.right(), mid.y)], Stroke::new(0.8_f32, hair));
    painter.line_segment([Pos2::new(mid.x, inner.top()), Pos2::new(mid.x, inner.bottom())], Stroke::new(0.8_f32, hair));

    // Probe L & R positions + Lissajous scan orbit ring
    let to_screen = |nx: f32, ny: f32| -> Pos2 {
        Pos2::new(
            inner.left() + (nx * 0.5 + 0.5) * inner.width(),
            inner.top() + (ny * 0.5 + 0.5) * inner.height(),
        )
    };
    let probe_l = to_screen(params.probe_x, params.probe_y);
    let probe_r = to_screen(
        (params.probe_x + 0.14).clamp(-0.95, 0.95),
        (params.probe_y - 0.10).clamp(-0.95, 0.95),
    );

    let orbit_r = params.scan_orbit * 0.29 * inner.width();
    if orbit_r > 2.0 {
        painter.circle_stroke(
            probe_l,
            orbit_r,
            Stroke::new(
                1.0_f32,
                Color32::from_rgba_unmultiplied(198, 120, 255, 165),
            ),
        );
    }

    // Stereo optical slit link & reticles
    painter.line_segment(
        [probe_l, probe_r],
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(242, 174, 68, 150)),
    );
    // Right pickup reticle (cyan)
    painter.circle_filled(probe_r, 3.2, ui_style::ACCENT_CYAN);
    painter.circle_stroke(probe_r, 6.0, Stroke::new(1.0_f32, ui_style::ACCENT_CYAN));
    // Left primary pickup reticle (amber)
    painter.circle_filled(probe_l, 4.0, ui_style::ACCENT_AMBER);
    painter.circle_stroke(probe_l, 8.0, Stroke::new(1.3_f32, Color32::WHITE));

    // Top-left and bottom-left OLED HUD pills
    let top_hud = Rect::from_min_size(Pos2::new(inner.left() + 2.0, inner.top() + 2.0), egui::vec2(inner.width() - 4.0, 14.0));
    painter.rect_filled(top_hud, 2.0, Color32::from_rgba_unmultiplied(9, 12, 16, 185));
    painter.text(
        Pos2::new(top_hud.left() + 4.0, top_hud.center().y),
        egui::Align2::LEFT_CENTER,
        format!(
            "{}  m={:.1} n={:.1}  K{}",
            params.plate_mode.short_tag(),
            params.spatial_m,
            params.spatial_n,
            params.kaleid
        ),
        FontId::monospace(9.5),
        ui_style::ACCENT_CYAN,
    );

    let bot_hud = Rect::from_min_size(Pos2::new(inner.left() + 2.0, inner.bottom() - 16.0), egui::vec2(inner.width() - 4.0, 14.0));
    painter.rect_filled(bot_hud, 2.0, Color32::from_rgba_unmultiplied(9, 12, 16, 185));
    // No optical word yet: show the probe position alone, not a made-up rate.
    let word_str = optic_word.map(|w| format!(" · 0x{w:02X}")).unwrap_or_default();
    painter.text(
        Pos2::new(bot_hud.left() + 4.0, bot_hud.center().y),
        egui::Align2::LEFT_CENTER,
        format!("P({:+.2},{:+.2}){word_str}", params.probe_x, params.probe_y),
        FontId::monospace(9.0),
        ui_style::ACCENT_AMBER,
    );

    // Recessed bezel stroke
    painter.rect_stroke(
        rect,
        4.0,
        Stroke::new(
            1.2_f32,
            if response.hovered() || response.dragged() {
                FIELD_VIOLET
            } else {
                ui_style::BORDER_STRONG
            },
        ),
        StrokeKind::Inside,
    );
    response.on_hover_text("Drag on the Chladni plate to steer the stereo optical pickup probes inside the feedback loop");

    changed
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

fn shape_selector_row(ui: &mut egui::Ui, label: &str, shape: &mut OscShape, accent: Color32, accent_bg: Color32) -> bool {
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.label(egui::RichText::new(label).monospace().size(10.5).color(ui_style::TEXT_MUTED));
        for opt in OscShape::ALL {
            let active = *shape == opt;
            if audio_widgets::accent_button(
                ui,
                opt.label(),
                active,
                accent_bg,
                accent,
                Color32::WHITE,
            )
            .clicked()
                && !active
            {
                *shape = opt;
                changed = true;
            }
        }
    });
    changed
}

pub fn draw_dual_av_osc_editor(
    ui: &mut egui::Ui,
    params: &mut DualAvOscParams,
    optic_word: Option<u8>,
    time_secs: f64,
) -> bool {
    let mut changed = false;

    // Preset selector strip
    ui.horizontal_wrapped(|ui| {
        ui.label(egui::RichText::new("Presets").small().color(ui_style::TEXT_MUTED));
        for preset in DualAvOscPreset::ALL {
            if ui.button(preset.label()).clicked() {
                *params = preset.params();
                changed = true;
            }
        }
    });

    let avail = ui.available_width();
    let draw_plate_card = |ui: &mut egui::Ui, params: &mut DualAvOscParams, changed: &mut bool| {
        audio_widgets::section_card(ui, "Chladni Optical Plate OLED", ui_style::ACCENT_AMBER, |ui| {
            *changed |= draw_chladni_plate_oled(ui, params, optic_word, time_secs);
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                for mode in PlateMode::ALL {
                    let active = params.plate_mode == mode;
                    if audio_widgets::accent_button(
                        ui,
                        mode.label(),
                        active,
                        ui_style::ACCENT_CYAN_DIM,
                        ui_style::ACCENT_CYAN,
                        Color32::WHITE,
                    )
                    .clicked()
                        && !active
                    {
                        params.plate_mode = mode;
                        *changed = true;
                    }
                }
            });
            ui.add_space(2.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                ui.label(egui::RichText::new("Kaleid").monospace().size(10.0).color(ui_style::TEXT_MUTED));
                for k in 1u8..=8 {
                    let active = params.kaleid == k;
                    if audio_widgets::accent_button(
                        ui,
                        &format!("{k}x"),
                        active,
                        FIELD_VIOLET_BG,
                        FIELD_VIOLET,
                        Color32::WHITE,
                    )
                    .clicked()
                        && !active
                    {
                        params.kaleid = k;
                        *changed = true;
                    }
                }
            });
        });
    };

    let draw_controls_col = |ui: &mut egui::Ui, params: &mut DualAvOscParams, changed: &mut bool| {
        // Card 1: Dual Fischinger / Hydra Oscillators
        audio_widgets::section_card(ui, "Dual Fischinger / Hydra Oscillators", ui_style::ACCENT_CYAN, |ui| {
            *changed |= shape_selector_row(ui, "Osc A", &mut params.shape_a, ui_style::ACCENT_CYAN, ui_style::ACCENT_CYAN_DIM);
            *changed |= shape_selector_row(ui, "Osc B", &mut params.shape_b, ui_style::ACCENT_AMBER, ui_style::ACCENT_AMBER_BG);
            ui.add_space(4.0);

            if ui.available_width() >= 250.0 {
                ui.columns(4, |cols| {
                    let hz_str = format!("{:.0}Hz", params.base_hz);
                    let mut hz_norm = ((params.base_hz / 20.0).log2() / (2000.0_f32 / 20.0).log2()).clamp(0.0, 1.0);
                    if audio_widgets::rotary_knob(
                        &mut cols[0], "BASE HZ", &mut hz_norm, 0.0, 1.0, 0.37, ui_style::ACCENT_CYAN, &hz_str,
                    ).changed() {
                        params.base_hz = (20.0 * (2000.0_f32 / 20.0).powf(hz_norm)).clamp(20.0, 2000.0);
                        *changed = true;
                    }
                    let ratio_str = format!("{:.2}x", params.ratio_b);
                    if audio_widgets::rotary_knob(
                        &mut cols[1], "RATIO B", &mut params.ratio_b, 0.125, 8.0, 1.5, ui_style::ACCENT_CYAN, &ratio_str,
                    ).changed() {
                        *changed = true;
                    }
                    let m_str = format!("{:.1}", params.spatial_m);
                    if audio_widgets::rotary_knob(
                        &mut cols[2], "MODE M", &mut params.spatial_m, 1.0, 12.0, 3.0, ui_style::ACCENT_AMBER, &m_str,
                    ).changed() {
                        *changed = true;
                    }
                    let n_str = format!("{:.1}", params.spatial_n);
                    if audio_widgets::rotary_knob(
                        &mut cols[3], "MODE N", &mut params.spatial_n, 1.0, 12.0, 5.0, ui_style::ACCENT_AMBER, &n_str,
                    ).changed() {
                        *changed = true;
                    }
                });
            } else {
                let hz_s = format!("{:.0}Hz", params.base_hz);
                *changed |= labeled_bar(ui, "Base Hz", &mut params.base_hz, 20.0, 2000.0, ui_style::ACCENT_CYAN, &hz_s);
                let rat_s = format!("{:.2}x", params.ratio_b);
                *changed |= labeled_bar(ui, "Ratio B", &mut params.ratio_b, 0.125, 8.0, ui_style::ACCENT_CYAN, &rat_s);
                let m_s = format!("{:.1}", params.spatial_m);
                *changed |= labeled_bar(ui, "Mode M", &mut params.spatial_m, 1.0, 12.0, ui_style::ACCENT_AMBER, &m_s);
                let n_s = format!("{:.1}", params.spatial_n);
                *changed |= labeled_bar(ui, "Mode N", &mut params.spatial_n, 1.0, 12.0, ui_style::ACCENT_AMBER, &n_s);
            }
        });

        ui.add_space(6.0);

        // Card 2: Optical Chladni Feedback Loop
        audio_widgets::section_card(ui, "Chladni Optical Feedback Loop", FIELD_VIOLET, |ui| {
            if ui.available_width() >= 250.0 {
                ui.columns(4, |cols| {
                    let ofb_str = format!("{:.0}%", params.optic_fb * 100.0);
                    if audio_widgets::rotary_knob(
                        &mut cols[0], "OPTIC FB", &mut params.optic_fb, 0.0, 1.0, 0.58, FIELD_VIOLET, &ofb_str,
                    ).changed() {
                        *changed = true;
                    }
                    let per_str = format!("{:.0}%", params.plate_persist * 100.0);
                    if audio_widgets::rotary_knob(
                        &mut cols[1], "PERSIST", &mut params.plate_persist, 0.0, 0.96, 0.80, FIELD_VIOLET, &per_str,
                    ).changed() {
                        *changed = true;
                    }
                    let warp_str = format!("{:+.0}%", params.fb_warp * 100.0);
                    if audio_widgets::rotary_knob(
                        &mut cols[2], "FB WARP", &mut params.fb_warp, -1.0, 1.0, 0.22, ui_style::ACCENT_AMBER, &warp_str,
                    ).changed() {
                        *changed = true;
                    }
                    let pm_str = format!("{:.0}%", params.cross_mod * 100.0);
                    if audio_widgets::rotary_knob(
                        &mut cols[3], "CROSS PM", &mut params.cross_mod, 0.0, 1.0, 0.30, ui_style::ACCENT_CYAN, &pm_str,
                    ).changed() {
                        *changed = true;
                    }
                });
            } else {
                let ofb_s = format!("{:.0}%", params.optic_fb * 100.0);
                *changed |= labeled_bar(ui, "Optic FB", &mut params.optic_fb, 0.0, 1.0, FIELD_VIOLET, &ofb_s);
                let per_s = format!("{:.0}%", params.plate_persist * 100.0);
                *changed |= labeled_bar(ui, "Persist", &mut params.plate_persist, 0.0, 0.96, FIELD_VIOLET, &per_s);
                let wrp_s = format!("{:+.0}%", params.fb_warp * 100.0);
                *changed |= labeled_bar(ui, "FB Warp", &mut params.fb_warp, -1.0, 1.0, ui_style::ACCENT_AMBER, &wrp_s);
                let xmd_s = format!("{:.0}%", params.cross_mod * 100.0);
                *changed |= labeled_bar(ui, "Cross PM", &mut params.cross_mod, 0.0, 1.0, ui_style::ACCENT_CYAN, &xmd_s);
            }
            ui.add_space(4.0);
            let orb_s = format!("{:.0}%", params.scan_orbit * 100.0);
            *changed |= labeled_bar(
                ui, "Lissajous scan orbit", &mut params.scan_orbit, 0.0, 1.0, FIELD_VIOLET, &orb_s,
            );
            let mix_s = format!("{:.0}%", params.plate_mix * 100.0);
            *changed |= labeled_bar(
                ui, "Chladni optical pickup mix", &mut params.plate_mix, 0.0, 1.0, ui_style::ACCENT_AMBER, &mix_s,
            );
        });
    };

    if avail >= 520.0 {
        let gap = 8.0_f32;
        let left_w = 216.0_f32;
        let right_w = (avail - left_w - gap).max(260.0);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            ui.allocate_ui_with_layout(egui::vec2(left_w, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_max_width(left_w);
                draw_plate_card(ui, params, &mut changed);
            });
            ui.allocate_ui_with_layout(egui::vec2(right_w, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_max_width(right_w);
                draw_controls_col(ui, params, &mut changed);
            });
        });
    } else {
        draw_plate_card(ui, params, &mut changed);
        ui.add_space(6.0);
        draw_controls_col(ui, params, &mut changed);
    }

    changed
}

/// Renders a miniature Chladni nodal plate preview directly inside a Patch Studio module faceplate OLED.
pub fn paint_mini_chladni_oled(
    painter: &egui::Painter,
    rect: Rect,
    params: &DualAvOscParams,
    optic_word: Option<u8>,
) {
    // 10x10 miniature glowing Chladni nodal figure on left side of module OLED
    let box_sz = (rect.height() - 4.0).clamp(12.0, 20.0);
    let box_rect = Rect::from_min_size(
        Pos2::new(rect.left() + 4.0, rect.center().y - box_sz * 0.5),
        egui::vec2(box_sz, box_sz),
    );
    let cells = 8usize;
    let cw = box_rect.width() / cells as f32;
    let ch = box_rect.height() / cells as f32;
    for gy in 0..cells {
        let y = (gy as f32 + 0.5) / cells as f32 * 2.0 - 1.0;
        for gx in 0..cells {
            let x = (gx as f32 + 0.5) / cells as f32 * 2.0 - 1.0;
            let (_, nodal) = eval_plate_sample(
                params,
                0.08,
                0.22,
                params.spatial_m,
                params.spatial_n,
                x,
                y,
            );
            let s = nodal * nodal;
            let col = Color32::from_rgb(
                (14.0 + 230.0 * s) as u8,
                (18.0 + 195.0 * s + 60.0 * nodal) as u8,
                (26.0 + 130.0 * nodal) as u8,
            );
            painter.rect_filled(
                Rect::from_min_size(
                    Pos2::new(box_rect.left() + gx as f32 * cw, box_rect.top() + gy as f32 * ch),
                    egui::vec2(cw + 0.4, ch + 0.4),
                ),
                0.0,
                col,
            );
        }
    }
    painter.rect_stroke(box_rect, 1.5, Stroke::new(0.8_f32, FIELD_VIOLET), StrokeKind::Inside);

    let word_txt = optic_word
        .map(|w| format!("0x{w:02X}"))
        .unwrap_or_else(|| params.plate_mode.short_tag().into());
    painter.text(
        Pos2::new(box_rect.right() + 6.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        format!(
            "{:.0}Hz  {:.0}:{:.0}  FB{:.0}%  {word_txt}",
            params.base_hz,
            params.spatial_m,
            params.spatial_n,
            params.optic_fb * 100.0
        ),
        FontId::monospace(8.4),
        ui_style::TEXT_PRIMARY,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_dual_av_osc_roundtrips_cleanly() {
        for preset in DualAvOscPreset::ALL {
            let orig = preset.params();
            let stored = StoredDualAvOsc::from(orig);
            let json = serde_json::to_string(&stored).expect("serialize");
            let back: StoredDualAvOsc = serde_json::from_str(&json).expect("deserialize");
            let decoded = DualAvOscParams::from(back);
            assert_eq!(orig, decoded);
            assert!(decoded.is_valid());
        }
    }

    #[test]
    fn dual_av_osc_editor_fits_narrow_and_wide_panes_without_mutating() {
        let ctx = egui::Context::default();
        for width in [280.0_f32, 420.0, 620.0] {
            let mut params = DualAvOscPreset::HydraKaleidWarp.params();
            let before = params;
            let mut changed = false;
            let mut overflow = 0.0_f32;
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.allocate_ui(egui::vec2(width, 600.0), |ui| {
                        let right = ui.max_rect().right();
                        changed = draw_dual_av_osc_editor(ui, &mut params, Some(0xA5), 1.5);
                        overflow = ui.min_rect().right() - right;
                    });
                });
            });
            assert!(!changed, "untouched editor mutated at width {width}");
            assert_eq!(params, before);
            assert!(overflow <= 2.0, "editor overflowed width {width} by {overflow}");
        }
    }
}
