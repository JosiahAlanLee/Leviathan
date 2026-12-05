// SPDX-License-Identifier: BSD-3-Clause
//! Hardware-studio inspector & live interactive 3D Subterranean Cistern + Binaural
//! Probe OLED for the Particle-Physics Pulsar Swarm (`AquiferSwarm`), matching all
//! 25 non-Western tunings of Null Run.

use eframe::egui::{self, Color32, FontId, Pos2, Rect, Sense, Stroke, StrokeKind};
use leviathan_dsp::aquifer_swarm::{
    AquiferPreset, AquiferSwarmParams, PulsaretShape, SwarmForceMode, SwarmSnapshot, SwarmTuning,
    SWARM_PARTICLES,
};
use serde::{Deserialize, Serialize};

use crate::{audio_widgets, ui_style};

const AQUA_TEAL: Color32 = Color32::from_rgb(72, 224, 204);
const AQUA_TEAL_BG: Color32 = Color32::from_rgb(20, 56, 54);
const BEE_GOLD: Color32 = Color32::from_rgb(252, 204, 84);
const PROBE_R_CORAL: Color32 = Color32::from_rgb(244, 124, 88);

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StoredAquiferSwarm {
    pub base_hz: f32,
    pub tuning: u8,
    pub tuning_lock: f32,
    pub spread_octaves: f32,
    pub spatial_pitch: f32,
    pub force_mode: u8,
    pub pulsaret: u8,
    pub particle_count: u8,
    pub duty_cycle: f32,
    pub flight_speed: f32,
    pub cohesion: f32,
    pub swirl: f32,
    pub doppler: f32,
    pub probe_x: f32,
    pub probe_y: f32,
    pub probe_spread: f32,
    pub probe_aperture: f32,
    pub cistern_mix: f32,
    pub cistern_decay: f32,
}

impl Default for StoredAquiferSwarm {
    fn default() -> Self {
        Self::from(AquiferSwarmParams::default())
    }
}

impl From<AquiferSwarmParams> for StoredAquiferSwarm {
    fn from(p: AquiferSwarmParams) -> Self {
        Self {
            base_hz: p.base_hz,
            tuning: p.tuning.index(),
            tuning_lock: p.tuning_lock,
            spread_octaves: p.spread_octaves,
            spatial_pitch: p.spatial_pitch,
            force_mode: p.force_mode.index(),
            pulsaret: p.pulsaret.index(),
            particle_count: p.particle_count,
            duty_cycle: p.duty_cycle,
            flight_speed: p.flight_speed,
            cohesion: p.cohesion,
            swirl: p.swirl,
            doppler: p.doppler,
            probe_x: p.probe_x,
            probe_y: p.probe_y,
            probe_spread: p.probe_spread,
            probe_aperture: p.probe_aperture,
            cistern_mix: p.cistern_mix,
            cistern_decay: p.cistern_decay,
        }
    }
}

impl From<StoredAquiferSwarm> for AquiferSwarmParams {
    fn from(s: StoredAquiferSwarm) -> Self {
        Self {
            base_hz: s.base_hz,
            tuning: SwarmTuning::from_index(usize::from(s.tuning)),
            tuning_lock: s.tuning_lock,
            spread_octaves: s.spread_octaves,
            spatial_pitch: s.spatial_pitch,
            force_mode: SwarmForceMode::from_index(usize::from(s.force_mode)),
            pulsaret: PulsaretShape::from_index(usize::from(s.pulsaret)),
            particle_count: s.particle_count,
            duty_cycle: s.duty_cycle,
            flight_speed: s.flight_speed,
            cohesion: s.cohesion,
            swirl: s.swirl,
            doppler: s.doppler,
            probe_x: s.probe_x,
            probe_y: s.probe_y,
            probe_spread: s.probe_spread,
            probe_aperture: s.probe_aperture,
            cistern_mix: s.cistern_mix,
            cistern_decay: s.cistern_decay,
        }
        .sanitized()
    }
}

/// Projects a normalized 3D cistern point `(x, y, z)` in `[-1, 1]^3` onto `rect` with gentle camera orbit.
#[inline]
fn project_3d(rect: Rect, x: f32, y: f32, z: f32, yaw: f32) -> (Pos2, f32) {
    let (sy, cy) = yaw.sin_cos();
    let rx = x * cy - z * sy;
    let rz = x * sy + z * cy;
    // Tilt slightly downward (18 deg) so cylindrical floor & water rings read clearly in 3D
    let tilt = 0.31_f32;
    let (st, ct) = tilt.sin_cos();
    let ty = y * ct - rz * st;
    let tz = y * st + rz * ct;

    let cam_dist = 2.55_f32;
    let depth = (cam_dist + tz).max(0.75);
    let scale = (rect.width().min(rect.height()) * 0.88) / depth;
    let center = rect.center();
    (Pos2::new(center.x + rx * scale, center.y - ty * scale), depth)
}

fn draw_cylinder_ring(painter: &egui::Painter, rect: Rect, y: f32, radius: f32, yaw: f32, stroke: Stroke) {
    let segs = 28usize;
    let mut prev: Option<Pos2> = None;
    for s in 0..=segs {
        let ang = (s as f32 / segs as f32) * core::f32::consts::TAU;
        let (sa, ca) = ang.sin_cos();
        let (pt, _) = project_3d(rect, radius * ca, y, radius * sa, yaw);
        if let Some(p0) = prev {
            painter.line_segment([p0, pt], stroke);
        }
        prev = Some(pt);
    }
}

fn format_tuning_ratios(tuning: SwarmTuning) -> String {
    if tuning == SwarmTuning::FreeSwarm {
        return "Unquantized continuous pulsar cloud".to_string();
    }
    let mut parts = Vec::new();
    for &r in tuning.ratios() {
        let cents = 1200.0 * r.log2();
        parts.push(format!("{cents:.0}¢"));
    }
    let ombak = tuning.ombak_hz();
    if ombak > 0.0 {
        format!(
            "[{}] · Oct {:.3}x · Ombak ±{:.1}Hz",
            parts.join(" "),
            tuning.period_ratio(),
            ombak * 0.5
        )
    } else {
        format!("[{}]", parts.join(" · "))
    }
}

fn labeled_bar(
    ui: &mut egui::Ui,
    label: &str,
    val: &mut f32,
    min: f32,
    max: f32,
    accent: Color32,
    text: &str,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(label).size(10.5).color(ui_style::TEXT_MUTED));
        let mut norm = ((*val - min) / (max - min)).clamp(0.0, 1.0);
        if ui
            .add(
                egui::Slider::new(&mut norm, 0.0..=1.0)
                    .show_value(false)
                    .trailing_fill(true),
            )
            .changed()
        {
            *val = min + norm * (max - min);
            changed = true;
        }
        ui.label(egui::RichText::new(text).monospace().size(10.0).color(accent));
    });
    changed
}

/// Interactive recessed 3D Underground Cistern + Binaural Hydrophone Probe OLED.
/// Dragging steers `(probe_x, probe_y)` directly inside the 3D swarm chamber.
fn draw_aquifer_3d_oled(
    ui: &mut egui::Ui,
    params: &mut AquiferSwarmParams,
    snapshot: Option<SwarmSnapshot>,
    octant_word: Option<u8>,
    time_secs: f64,
) -> bool {
    let mut changed = false;
    let w = ui.available_width().clamp(140.0, 224.0);
    let h = (w * 0.88).clamp(124.0, 194.0);
    let (rect, response) = ui.allocate_exact_size(egui::vec2(w, h), Sense::click_and_drag());

    if response.clicked() || response.dragged() {
        if let Some(pos) = response.interact_pointer_pos() {
            let nx = (((pos.x - rect.left()) / rect.width()) * 2.0 - 1.0).clamp(-0.90, 0.90);
            let ny = (1.0 - ((pos.y - rect.top()) / rect.height()) * 2.0).clamp(-0.90, 0.90);
            if (nx - params.probe_x).abs() > 1e-4 || (ny - params.probe_y).abs() > 1e-4 {
                params.probe_x = nx;
                params.probe_y = ny;
                changed = true;
            }
        }
    }

    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, Color32::from_rgb(8, 13, 18));

    let yaw = (time_secs * 0.24) as f32;
    let inner = rect.shrink(6.0);

    // Cylindrical vault wireframe (top dome ring, water-level caustic ring, floor ring + 4 ribs)
    draw_cylinder_ring(
        &painter,
        inner,
        0.85,
        0.92,
        yaw,
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(54, 96, 118, 120)),
    );
    draw_cylinder_ring(
        &painter,
        inner,
        0.0,
        0.92,
        yaw,
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(72, 188, 196, 95)),
    );
    draw_cylinder_ring(
        &painter,
        inner,
        -0.85,
        0.92,
        yaw,
        Stroke::new(1.2_f32, Color32::from_rgba_unmultiplied(64, 126, 148, 155)),
    );
    for q in 0..4 {
        let ang = (q as f32) * core::f32::consts::FRAC_PI_2;
        let (sa, ca) = ang.sin_cos();
        let (top, _) = project_3d(inner, 0.92 * ca, 0.85, 0.92 * sa, yaw);
        let (bot, _) = project_3d(inner, 0.92 * ca, -0.85, 0.92 * sa, yaw);
        painter.line_segment(
            [top, bot],
            Stroke::new(0.8_f32, Color32::from_rgba_unmultiplied(44, 76, 94, 95)),
        );
    }

    // Left & Right Binaural Probes + Aperture Capture Spheres
    let half_sp = 0.5 * params.probe_spread;
    let (pl_pos, pl_d) = project_3d(
        inner,
        (params.probe_x - half_sp).clamp(-0.95, 0.95),
        params.probe_y,
        0.14,
        yaw,
    );
    let (pr_pos, pr_d) = project_3d(
        inner,
        (params.probe_x + half_sp).clamp(-0.95, 0.95),
        params.probe_y,
        -0.14,
        yaw,
    );
    let ap_rad_l = (params.probe_aperture * 42.0 / pl_d).clamp(5.0, 34.0);
    let ap_rad_r = (params.probe_aperture * 42.0 / pr_d).clamp(5.0, 34.0);

    painter.line_segment(
        [pl_pos, pr_pos],
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(150, 175, 195, 90)),
    );
    painter.circle(
        pl_pos,
        ap_rad_l,
        Color32::from_rgba_unmultiplied(72, 224, 204, 24),
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(72, 224, 204, 150)),
    );
    painter.circle(
        pr_pos,
        ap_rad_r,
        Color32::from_rgba_unmultiplied(244, 124, 88, 24),
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(244, 124, 88, 150)),
    );
    painter.circle_filled(pl_pos, 3.6, AQUA_TEAL);
    painter.circle_filled(pr_pos, 3.6, PROBE_R_CORAL);

    // Render live 3D bee particles (from lock-free SwarmSnapshot or animated preview fallback)
    let count = usize::from(params.particle_count).clamp(4, SWARM_PARTICLES);
    for i in 0..count {
        let (bx, by, bz) = if let Some(snap) = snapshot.filter(|s| s.count > 0) {
            let p = snap.xyz[i % usize::from(snap.count)];
            (
                f32::from(p[0]) / 120.0,
                f32::from(p[1]) / 120.0,
                f32::from(p[2]) / 120.0,
            )
        } else {
            let t = time_secs as f32 * (0.4 + 1.2 * params.flight_speed);
            let fi = i as f32;
            let a1 = t * (0.6 + 0.03 * fi) + fi * 2.399_96;
            let a2 = t * (0.45 + 0.02 * fi) + fi * 1.618_03;
            let rad = 0.56 * (1.0 - 0.35 * params.cohesion) + 0.18 * (a2 * 0.7).sin();
            (rad * a1.cos(), 0.52 * a2.sin(), rad * a1.sin())
        };
        let (pt, depth) = project_3d(inner, bx, by, bz, yaw);
        let size = (4.8 / depth).clamp(1.5, 3.4);
        let alpha = ((3.4 - depth) * 125.0).clamp(95.0, 250.0) as u8;
        let col = if i & 1 == 0 {
            Color32::from_rgba_unmultiplied(252, 206, 88, alpha)
        } else {
            Color32::from_rgba_unmultiplied(96, 238, 212, alpha)
        };
        painter.circle_filled(pt, size, col);
    }

    // HUD corner badges: tuning short tag & 8-bit 3D Octant Byte LEDs
    painter.text(
        Pos2::new(rect.left() + 6.0, rect.top() + 5.0),
        egui::Align2::LEFT_TOP,
        format!("{} · {} BEES", params.tuning.short_tag(), params.particle_count),
        FontId::monospace(9.5),
        BEE_GOLD,
    );
    let word = octant_word.unwrap_or(0);
    for b in 0..8 {
        let on = ((word >> b) & 1) != 0;
        let lx = rect.right() - 62.0 + (b as f32) * 7.2;
        let ly = rect.bottom() - 8.0;
        painter.circle_filled(
            Pos2::new(lx, ly),
            2.3,
            if on { AQUA_TEAL } else { Color32::from_rgb(30, 42, 50) },
        );
    }

    painter.rect_stroke(rect, 4.0, Stroke::new(1.0_f32, ui_style::BORDER_SUBTLE), StrokeKind::Inside);
    changed
}

pub fn draw_aquifer_swarm_editor(
    ui: &mut egui::Ui,
    params: &mut AquiferSwarmParams,
    snapshot: Option<SwarmSnapshot>,
    octant_word: Option<u8>,
    time_secs: f64,
) -> bool {
    let mut changed = false;

    // Preset bar
    ui.horizontal_wrapped(|ui| {
        ui.label(egui::RichText::new("Presets").small().color(ui_style::TEXT_MUTED));
        for preset in AquiferPreset::ALL {
            if ui.button(preset.label()).clicked() {
                *params = preset.params();
                changed = true;
            }
        }
    });

    let avail = ui.available_width();

    let draw_left_cistern = |ui: &mut egui::Ui, params: &mut AquiferSwarmParams, changed: &mut bool| {
        audio_widgets::section_card(ui, "3D Aquifer & Binaural Probes", AQUA_TEAL, |ui| {
            *changed |= draw_aquifer_3d_oled(ui, params, snapshot, octant_word, time_secs);
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                for mode in SwarmForceMode::ALL {
                    let active = params.force_mode == mode;
                    if audio_widgets::accent_button(
                        ui,
                        mode.short_tag(),
                        active,
                        AQUA_TEAL_BG,
                        AQUA_TEAL,
                        Color32::WHITE,
                    )
                    .on_hover_text(mode.label())
                    .clicked()
                        && !active
                    {
                        params.force_mode = mode;
                        *changed = true;
                    }
                }
            });
            ui.add_space(3.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                for shape in PulsaretShape::ALL {
                    let active = params.pulsaret == shape;
                    if audio_widgets::accent_button(
                        ui,
                        shape.label(),
                        active,
                        ui_style::ACCENT_AMBER_BG,
                        BEE_GOLD,
                        Color32::WHITE,
                    )
                    .clicked()
                        && !active
                    {
                        params.pulsaret = shape;
                        *changed = true;
                    }
                }
            });
        });
    };

    let draw_right_controls = |ui: &mut egui::Ui, params: &mut AquiferSwarmParams, changed: &mut bool| {
        // Card 1: Null Run 25 Non-Western Tunings + Pulsar Pitch & Duty
        audio_widgets::section_card(
            ui,
            "Non-Western Swarm Tuning & Pulsar Formants",
            BEE_GOLD,
            |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(egui::RichText::new("Scale").size(11.0).color(ui_style::TEXT_MUTED));
                    egui::ComboBox::from_id_salt("aquifer_swarm_tuning_combo")
                        .selected_text(params.tuning.label())
                        .width(210.0)
                        .show_ui(ui, |ui| {
                            for t in SwarmTuning::ALL {
                                if ui.selectable_value(&mut params.tuning, t, t.label()).changed() {
                                    *changed = true;
                                }
                            }
                        });
                    ui.label(
                        egui::RichText::new(format_tuning_ratios(params.tuning))
                            .monospace()
                            .size(9.5)
                            .color(AQUA_TEAL),
                    );
                });
                ui.add_space(4.0);

                if ui.available_width() >= 280.0 {
                    ui.columns(5, |cols| {
                        let hz_str = if params.base_hz < 20.0 {
                            format!("{:.1}Hz", params.base_hz)
                        } else {
                            format!("{:.0}Hz", params.base_hz)
                        };
                        let mut hz_norm =
                            ((params.base_hz / 2.0).log2() / (880.0_f32 / 2.0).log2()).clamp(0.0, 1.0);
                        if audio_widgets::rotary_knob(
                            &mut cols[0],
                            "ROOT SA",
                            &mut hz_norm,
                            0.0,
                            1.0,
                            0.68,
                            BEE_GOLD,
                            &hz_str,
                        )
                        .changed()
                        {
                            params.base_hz = (2.0 * (880.0_f32 / 2.0).powf(hz_norm)).clamp(2.0, 880.0);
                            *changed = true;
                        }

                        let lk_str = format!("{:.0}%", params.tuning_lock * 100.0);
                        if audio_widgets::rotary_knob(
                            &mut cols[1],
                            "TUNE LOCK",
                            &mut params.tuning_lock,
                            0.0,
                            1.0,
                            0.92,
                            BEE_GOLD,
                            &lk_str,
                        )
                        .changed()
                        {
                            *changed = true;
                        }

                        let sp_str = format!("{:.2}o", params.spread_octaves);
                        if audio_widgets::rotary_knob(
                            &mut cols[2],
                            "SPREAD",
                            &mut params.spread_octaves,
                            0.0,
                            3.0,
                            1.5,
                            AQUA_TEAL,
                            &sp_str,
                        )
                        .changed()
                        {
                            *changed = true;
                        }

                        let du_str = format!("{:.0}%", params.duty_cycle * 100.0);
                        if audio_widgets::rotary_knob(
                            &mut cols[3],
                            "DUTY d/p",
                            &mut params.duty_cycle,
                            0.04,
                            1.0,
                            0.32,
                            ui_style::ACCENT_CYAN,
                            &du_str,
                        )
                        .changed()
                        {
                            *changed = true;
                        }

                        let mut cnt_f = f32::from(params.particle_count);
                        let cnt_str = format!("{}", params.particle_count);
                        if audio_widgets::rotary_knob(
                            &mut cols[4],
                            "BEES",
                            &mut cnt_f,
                            4.0,
                            SWARM_PARTICLES as f32,
                            24.0,
                            BEE_GOLD,
                            &cnt_str,
                        )
                        .changed()
                        {
                            params.particle_count = (cnt_f.round() as u8).clamp(4, SWARM_PARTICLES as u8);
                            *changed = true;
                        }
                    });
                } else {
                    let hz_s = format!("{:.1}Hz", params.base_hz);
                    *changed |= labeled_bar(ui, "Root Hz", &mut params.base_hz, 2.0, 880.0, BEE_GOLD, &hz_s);
                    let lk_s = format!("{:.0}%", params.tuning_lock * 100.0);
                    *changed |= labeled_bar(ui, "Tune Lock", &mut params.tuning_lock, 0.0, 1.0, BEE_GOLD, &lk_s);
                    let du_s = format!("{:.0}%", params.duty_cycle * 100.0);
                    *changed |= labeled_bar(ui, "Duty d/p", &mut params.duty_cycle, 0.04, 1.0, AQUA_TEAL, &du_s);
                }
            },
        );

        ui.add_space(6.0);

        // Card 2: 3D Kinematics, Binaural Probes & Underground Cistern
        audio_widgets::section_card(
            ui,
            "Swarm Kinematics · Binaural Probes · Stone Cistern",
            AQUA_TEAL,
            |ui| {
                if ui.available_width() >= 280.0 {
                    ui.columns(5, |cols| {
                        let fl_str = format!("{:.0}%", params.flight_speed * 100.0);
                        if audio_widgets::rotary_knob(
                            &mut cols[0],
                            "SPEED",
                            &mut params.flight_speed,
                            0.0,
                            1.0,
                            0.44,
                            AQUA_TEAL,
                            &fl_str,
                        )
                        .changed()
                        {
                            *changed = true;
                        }

                        let sw_str = format!("{:.0}%", params.swirl * 100.0);
                        if audio_widgets::rotary_knob(
                            &mut cols[1],
                            "SWIRL",
                            &mut params.swirl,
                            0.0,
                            1.0,
                            0.62,
                            AQUA_TEAL,
                            &sw_str,
                        )
                        .changed()
                        {
                            *changed = true;
                        }

                        let dp_str = format!("{:.0}%", params.doppler * 100.0);
                        if audio_widgets::rotary_knob(
                            &mut cols[2],
                            "DOPPLER",
                            &mut params.doppler,
                            0.0,
                            1.0,
                            0.45,
                            PROBE_R_CORAL,
                            &dp_str,
                        )
                        .changed()
                        {
                            *changed = true;
                        }

                        let ap_str = format!("{:.0}%", params.probe_aperture * 100.0);
                        if audio_widgets::rotary_knob(
                            &mut cols[3],
                            "APERTURE",
                            &mut params.probe_aperture,
                            0.08,
                            1.0,
                            0.36,
                            PROBE_R_CORAL,
                            &ap_str,
                        )
                        .changed()
                        {
                            *changed = true;
                        }

                        let cm_str = format!("{:.0}%", params.cistern_mix * 100.0);
                        if audio_widgets::rotary_knob(
                            &mut cols[4],
                            "CISTERN",
                            &mut params.cistern_mix,
                            0.0,
                            1.0,
                            0.64,
                            ui_style::ACCENT_CYAN,
                            &cm_str,
                        )
                        .changed()
                        {
                            *changed = true;
                        }
                    });
                }
                ui.add_space(3.0);
                let coh_s = format!("{:.0}%", params.cohesion * 100.0);
                *changed |= labeled_bar(ui, "Queen Cohesion", &mut params.cohesion, 0.0, 1.0, BEE_GOLD, &coh_s);
                let psp_s = format!("{:.0}%", params.probe_spread * 100.0);
                *changed |= labeled_bar(
                    ui,
                    "Binaural Probe Spread",
                    &mut params.probe_spread,
                    0.05,
                    0.95,
                    PROBE_R_CORAL,
                    &psp_s,
                );
                let cdc_s = format!("{:.0}%", params.cistern_decay * 100.0);
                *changed |= labeled_bar(
                    ui,
                    "Aquifer Stone Decay & Elevation Pitch",
                    &mut params.cistern_decay,
                    0.0,
                    0.97,
                    AQUA_TEAL,
                    &cdc_s,
                );
            },
        );
    };

    if avail >= 540.0 {
        let gap = 8.0_f32;
        let left_w = 232.0_f32;
        let right_w = (avail - left_w - gap).max(280.0);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            ui.allocate_ui_with_layout(
                egui::vec2(left_w, 0.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_max_width(left_w);
                    draw_left_cistern(ui, params, &mut changed);
                },
            );
            ui.allocate_ui_with_layout(
                egui::vec2(right_w, 0.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_max_width(right_w);
                    draw_right_controls(ui, params, &mut changed);
                },
            );
        });
    } else {
        draw_left_cistern(ui, params, &mut changed);
        ui.add_space(6.0);
        draw_right_controls(ui, params, &mut changed);
    }

    changed
}

/// Miniature 3D subterranean cistern + glowing bee swarm OLED rendered directly on the Patchbay Node Card.
pub fn paint_mini_swarm_oled(
    painter: &egui::Painter,
    rect: Rect,
    params: &AquiferSwarmParams,
    snapshot: Option<SwarmSnapshot>,
    time_secs: f64,
) {
    painter.rect_filled(rect, 3.0, Color32::from_rgb(8, 13, 18));
    let inner = rect.shrink(2.0);
    let yaw = (time_secs * 0.30) as f32;

    draw_cylinder_ring(
        painter,
        inner,
        0.75,
        0.90,
        yaw,
        Stroke::new(0.8_f32, Color32::from_rgba_unmultiplied(58, 112, 132, 110)),
    );
    draw_cylinder_ring(
        painter,
        inner,
        -0.75,
        0.90,
        yaw,
        Stroke::new(0.9_f32, Color32::from_rgba_unmultiplied(72, 168, 184, 140)),
    );

    let half_sp = 0.5 * params.probe_spread;
    let (pl, _) = project_3d(inner, params.probe_x - half_sp, params.probe_y, 0.12, yaw);
    let (pr, _) = project_3d(inner, params.probe_x + half_sp, params.probe_y, -0.12, yaw);
    painter.circle_filled(pl, 2.3, AQUA_TEAL);
    painter.circle_filled(pr, 2.3, PROBE_R_CORAL);

    let n = usize::from(params.particle_count).clamp(4, SWARM_PARTICLES).min(20);
    for i in 0..n {
        let (bx, by, bz) = if let Some(snap) = snapshot.filter(|s| s.count > 0) {
            let p = snap.xyz[i % usize::from(snap.count)];
            (
                f32::from(p[0]) / 120.0,
                f32::from(p[1]) / 120.0,
                f32::from(p[2]) / 120.0,
            )
        } else {
            let t = time_secs as f32 * 0.8;
            let fi = i as f32;
            let a = t + fi * 2.399_96;
            (0.6 * a.cos(), 0.45 * (t * 0.7 + fi).sin(), 0.6 * a.sin())
        };
        let (pt, d) = project_3d(inner, bx, by, bz, yaw);
        painter.circle_filled(pt, (3.2 / d).clamp(1.1, 2.2), BEE_GOLD);
    }

    painter.rect_stroke(
        rect,
        3.0,
        Stroke::new(0.8_f32, Color32::from_rgb(42, 74, 86)),
        StrokeKind::Inside,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_aquifer_swarm_roundtrips_all_presets_and_tunings() {
        for preset in AquiferPreset::ALL {
            let orig = preset.params();
            let stored = StoredAquiferSwarm::from(orig);
            let json = serde_json::to_string(&stored).expect("serialize");
            let back: StoredAquiferSwarm = serde_json::from_str(&json).expect("deserialize");
            assert_eq!(AquiferSwarmParams::from(back), orig);
        }
        for tuning in SwarmTuning::ALL {
            let mut p = AquiferSwarmParams::default();
            p.tuning = tuning;
            let back = AquiferSwarmParams::from(StoredAquiferSwarm::from(p));
            assert_eq!(back.tuning, tuning);
        }
    }
}
