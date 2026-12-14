// SPDX-License-Identifier: BSD-3-Clause
// Copyright (c) 2026, Josiah Alan Lee

//! Saved project controls and Patch Studio editor for the 8x time-stretched
//! sperm whale Kirchhoff distal air-sac shunt, spermaceti IPI waveguide, and
//! Zimmer (2005) shaded-horn off-axis radiation module.

use eframe::egui;
use leviathan_dsp::coda_vowel::{
    CodaPreset, CodaRhythm, CodaVowelParams, WhaleProfile, CODA_VOWEL_PARITY_NOTICE,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoredWhaleProfile {
    #[default]
    Ec1Corpus,
    Atwood,
    Fork,
    Pinchy,
    Tbb,
    Jocasta,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoredCodaRhythm {
    SingleClick,
    #[default]
    Coda113,
    Regular5R,
    Increasing9i,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StoredCodaVowel {
    pub profile: StoredWhaleProfile,
    pub rhythm: StoredCodaRhythm,
    pub time_stretch: f32,
    pub sac_length_cm: f32,
    pub diphthong_cm: f32,
    pub vowel_morph: f32,
    pub coarticulation: f32,
    pub ipi_ms: f32,
    pub echo_decay: f32,
    pub first_pulse_gate: f32,
    pub formant_q: f32,
    pub coda_duration_s: f32,
    pub input_gain: f32,
    pub stereo_spread: f32,
    pub strike_level: f32,
    pub off_axis: f32,
    pub valve_shunt: f32,
}

impl Default for StoredCodaVowel {
    fn default() -> Self {
        CodaVowelParams::default().into()
    }
}

impl From<CodaVowelParams> for StoredCodaVowel {
    fn from(p: CodaVowelParams) -> Self {
        Self {
            profile: match p.profile {
                WhaleProfile::Ec1Corpus => StoredWhaleProfile::Ec1Corpus,
                WhaleProfile::Atwood => StoredWhaleProfile::Atwood,
                WhaleProfile::Fork => StoredWhaleProfile::Fork,
                WhaleProfile::Pinchy => StoredWhaleProfile::Pinchy,
                WhaleProfile::Tbb => StoredWhaleProfile::Tbb,
                WhaleProfile::Jocasta => StoredWhaleProfile::Jocasta,
            },
            rhythm: match p.rhythm {
                CodaRhythm::SingleClick => StoredCodaRhythm::SingleClick,
                CodaRhythm::Coda113 => StoredCodaRhythm::Coda113,
                CodaRhythm::Regular5R => StoredCodaRhythm::Regular5R,
                CodaRhythm::Increasing9i => StoredCodaRhythm::Increasing9i,
            },
            time_stretch: p.time_stretch,
            sac_length_cm: p.sac_length_cm,
            diphthong_cm: p.diphthong_cm,
            vowel_morph: p.vowel_morph,
            coarticulation: p.coarticulation,
            ipi_ms: p.ipi_ms,
            echo_decay: p.echo_decay,
            first_pulse_gate: p.first_pulse_gate,
            formant_q: p.formant_q,
            coda_duration_s: p.coda_duration_s,
            input_gain: p.input_gain,
            stereo_spread: p.stereo_spread,
            strike_level: p.strike_level,
            off_axis: p.off_axis,
            valve_shunt: p.valve_shunt,
        }
    }
}

impl From<StoredCodaVowel> for CodaVowelParams {
    fn from(p: StoredCodaVowel) -> Self {
        // Preserve out-of-range values during conversion so project validation
        // rejects malformed files instead of silently altering authored patches.
        Self {
            profile: match p.profile {
                StoredWhaleProfile::Ec1Corpus => WhaleProfile::Ec1Corpus,
                StoredWhaleProfile::Atwood => WhaleProfile::Atwood,
                StoredWhaleProfile::Fork => WhaleProfile::Fork,
                StoredWhaleProfile::Pinchy => WhaleProfile::Pinchy,
                StoredWhaleProfile::Tbb => WhaleProfile::Tbb,
                StoredWhaleProfile::Jocasta => WhaleProfile::Jocasta,
            },
            rhythm: match p.rhythm {
                StoredCodaRhythm::SingleClick => CodaRhythm::SingleClick,
                StoredCodaRhythm::Coda113 => CodaRhythm::Coda113,
                StoredCodaRhythm::Regular5R => CodaRhythm::Regular5R,
                StoredCodaRhythm::Increasing9i => CodaRhythm::Increasing9i,
            },
            time_stretch: p.time_stretch,
            sac_length_cm: p.sac_length_cm,
            diphthong_cm: p.diphthong_cm,
            vowel_morph: p.vowel_morph,
            coarticulation: p.coarticulation,
            ipi_ms: p.ipi_ms,
            echo_decay: p.echo_decay,
            first_pulse_gate: p.first_pulse_gate,
            formant_q: p.formant_q,
            coda_duration_s: p.coda_duration_s,
            input_gain: p.input_gain,
            stereo_spread: p.stereo_spread,
            strike_level: p.strike_level,
            off_axis: p.off_axis,
            valve_shunt: p.valve_shunt,
        }
    }
}

pub(crate) fn editor(ui: &mut egui::Ui, params: &mut CodaVowelParams) -> bool {
    let mut changed = false;

    ui.horizontal_wrapped(|ui| {
        egui::ComboBox::from_id_salt("coda_whale_profile")
            .selected_text(format!("Whale: {}", params.profile.name()))
            .show_ui(ui, |ui| {
                for profile in WhaleProfile::ALL {
                    changed |= ui
                        .selectable_value(&mut params.profile, profile, profile.name())
                        .changed();
                }
            });

        egui::ComboBox::from_id_salt("coda_rhythm_pattern")
            .selected_text(params.rhythm.name())
            .show_ui(ui, |ui| {
                for rhythm in CodaRhythm::ALL {
                    changed |= ui
                        .selectable_value(&mut params.rhythm, rhythm, rhythm.name())
                        .changed();
                }
            });

        ui.menu_button("Presets", |ui| {
            for preset in CodaPreset::ALL {
                if ui.button(preset.name()).clicked() {
                    *params = preset.params();
                    changed = true;
                    ui.close_menu();
                }
            }
        });
    });

    changed |= ui
        .add(
            egui::Slider::new(&mut params.time_stretch, 1.0..=16.0)
                .clamping(egui::SliderClamping::Edits)
                .text("Time stretch (8x = human vocal band)"),
        )
        .changed();
    if params.rhythm != CodaRhythm::SingleClick {
        changed |= ui
            .add(
                egui::Slider::new(&mut params.coda_duration_s, 0.08..=4.0)
                    .logarithmic(true)
                    .clamping(egui::SliderClamping::Edits)
                    .text("Coda duration / s"),
            )
            .changed();
    }

    ui.separator();
    ui.strong("Kirchhoff distal air-sac valve & cavity");
    changed |= ui
        .add(
            egui::Slider::new(&mut params.sac_length_cm, 2.0..=5.0)
                .clamping(egui::SliderClamping::Edits)
                .text("Cavity length L / cm"),
        )
        .changed();
    changed |= ui
        .add(
            egui::Slider::new(&mut params.diphthong_cm, -1.5..=1.5)
                .clamping(egui::SliderClamping::Edits)
                .text("Diphthong ΔL / cm"),
        )
        .changed();
    changed |= ui
        .add(
            egui::Slider::new(&mut params.vowel_morph, 0.0..=1.0)
                .clamping(egui::SliderClamping::Edits)
                .text("Distal valve g (0 = a · 1 = i)"),
        )
        .changed();
    changed |= ui
        .add(
            egui::Slider::new(&mut params.valve_shunt, 0.0..=1.0)
                .clamping(egui::SliderClamping::Edits)
                .text("Kirchhoff HF muffler shunt"),
        )
        .changed();
    changed |= ui
        .add(
            egui::Slider::new(&mut params.formant_q, 3.0..=16.0)
                .clamping(egui::SliderClamping::Edits)
                .text("Resonance Q"),
        )
        .changed();
    changed |= ui
        .add(
            egui::Slider::new(&mut params.coarticulation, 0.0..=1.0)
                .clamping(egui::SliderClamping::Edits)
                .text("Coarticulation inertia"),
        )
        .changed();

    ui.separator();
    ui.strong("Spermaceti IPI waveguide & Zimmer shaded-horn beam");
    changed |= ui
        .add(
            egui::Slider::new(&mut params.ipi_ms, 1.5..=6.0)
                .clamping(egui::SliderClamping::Edits)
                .text("Native IPI / ms (3.104 = invariant oil column)"),
        )
        .changed();
    changed |= ui
        .add(
            egui::Slider::new(&mut params.echo_decay, 0.0..=0.88)
                .clamping(egui::SliderClamping::Edits)
                .text("Spermaceti echo decay α"),
        )
        .changed();
    changed |= ui
        .add(
            egui::Slider::new(&mut params.first_pulse_gate, 0.0..=1.0)
                .clamping(egui::SliderClamping::Edits)
                .text("First-pulse gate (suppress IPI comb)"),
        )
        .changed();
    changed |= ui
        .add(
            egui::Slider::new(&mut params.off_axis, 0.0..=1.0)
                .clamping(egui::SliderClamping::Edits)
                .text("Zimmer off-axis θ (0=0° · 0.61=110° DTAG)"),
        )
        .changed();
    changed |= ui
        .add(
            egui::Slider::new(&mut params.strike_level, 0.0..=1.0)
                .clamping(egui::SliderClamping::Edits)
                .text("Phonic lip strike"),
        )
        .changed();
    changed |= ui
        .add(
            egui::Slider::new(&mut params.input_gain, 0.0..=2.0)
                .clamping(egui::SliderClamping::Edits)
                .text("Excite L/R input gain"),
        )
        .changed();
    changed |= ui
        .add(
            egui::Slider::new(&mut params.stereo_spread, 0.0..=1.0)
                .clamping(egui::SliderClamping::Edits)
                .text("Junk stereo spread & parallax"),
        )
        .changed();

    let (f1_start, f2_start, amp2, eff_ipi_ms) =
        params.effective_acoustics(params.sac_length_cm, 1.0);
    let (f1_end, _, _, _) =
        params.effective_acoustics(params.sac_length_cm + params.diphthong_cm, 1.0);
    let comb_hz = 1000.0 / eff_ipi_ms.max(0.1);
    let hf_db = 20.0 * params.kirchhoff_hf_gain(params.vowel_morph).max(1.0e-4).log10();
    let angle_deg = params.off_axis.clamp(0.0, 1.0) * 180.0;

    let available = ui.available_width().max(140.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(available, 108.0), egui::Sense::hover());
    paint_coda_display(ui.painter(), rect, params, f1_start, f1_end, f2_start, amp2);

    ui.monospace(format!(
        "C4: F1 {f1_start:.0}->{f1_end:.0} Hz · F2 {f2_start:.0} Hz ({:.0}%) · HF {hf_db:+.1} dB · θ {angle_deg:.0}° · IPI {eff_ipi_ms:.1} ms ({comb_hz:.1} Hz)",
        amp2 * 100.0
    ));
    ui.small(CODA_VOWEL_PARITY_NOTICE);
    changed
}

fn paint_coda_display(
    painter: &egui::Painter,
    rect: egui::Rect,
    p: &CodaVowelParams,
    f1_start: f32,
    f1_end: f32,
    f2_start: f32,
    amp2: f32,
) {
    painter.rect_filled(rect, 4.0, crate::ui_style::BG_WELL);
    let inner = rect.shrink(10.0);
    let mid_x = inner.left() + inner.width() * 0.54;

    // Left pane: Scaled F1 -> F1_end diphthong trajectory & F2 bar (80..9000 Hz log map)
    let left_rect = egui::Rect::from_min_max(inner.min, egui::pos2(mid_x - 8.0, inner.max.y));
    let map_hz_x = |hz: f32| -> f32 {
        let norm = ((hz.clamp(80.0, 9000.0).ln() - 80.0_f32.ln())
            / (9000.0_f32.ln() - 80.0_f32.ln()))
        .clamp(0.0, 1.0);
        left_rect.left() + norm * left_rect.width()
    };

    let x_f1_a = map_hz_x(f1_start);
    let x_f1_b = map_hz_x(f1_end);
    let x_f2 = map_hz_x(f2_start);
    let y_top = left_rect.top() + 14.0;
    let y_bot = left_rect.bottom() - 12.0;

    painter.line_segment(
        [egui::pos2(x_f1_a, y_top), egui::pos2(x_f1_b, y_bot)],
        egui::Stroke::new(2.2_f32, crate::ui_style::ACCENT_CYAN),
    );
    painter.circle_filled(egui::pos2(x_f1_a, y_top), 3.2, crate::ui_style::ACCENT_CYAN);
    painter.circle_filled(egui::pos2(x_f1_b, y_bot), 3.2, crate::ui_style::ACCENT_EMERALD);

    let f2_height = (y_bot - y_top) * (amp2 / 1.35).clamp(0.15, 1.0);
    painter.line_segment(
        [
            egui::pos2(x_f2, y_bot),
            egui::pos2(x_f2, y_bot - f2_height),
        ],
        egui::Stroke::new(1.8_f32, crate::ui_style::ACCENT_AMBER),
    );

    // Kirchhoff HF pneumatic shunt indicator bar along right edge of left pane
    let hf_gain = p.kirchhoff_hf_gain(p.vowel_morph).clamp(0.0, 1.0);
    let x_hf = left_rect.right() - 3.0;
    let hf_h = (y_bot - y_top) * hf_gain;
    painter.line_segment(
        [egui::pos2(x_hf, y_bot), egui::pos2(x_hf, y_bot - hf_h)],
        egui::Stroke::new(1.4_f32, crate::ui_style::ACCENT_EMERALD),
    );

    // Divider
    painter.line_segment(
        [
            egui::pos2(mid_x, inner.top()),
            egui::pos2(mid_x, inner.bottom()),
        ],
        egui::Stroke::new(1.0_f32, crate::ui_style::BORDER_SUBTLE),
    );

    // Right pane: Rhythm click markers & asymmetric spermaceti IPI echo train
    let right_rect = egui::Rect::from_min_max(egui::pos2(mid_x + 8.0, inner.min.y), inner.max);
    let eff_g = (p.vowel_morph * p.valve_shunt).clamp(0.0, 1.0);
    let r_coda = 1.0 - 0.50 * eff_g;
    let fb = (p.echo_decay * (1.0 - p.first_pulse_gate) * r_coda).clamp(0.0, 0.88);
    let tempo_scale = if p.rhythm == CodaRhythm::Coda113 {
        1.0 - 0.028 * p.vowel_morph.clamp(0.0, 1.0)
    } else {
        1.0
    };
    let onsets = p.rhythm.onsets();
    for &onset in onsets {
        let x_click = right_rect.left() + (onset * tempo_scale) * (right_rect.width() * 0.78);
        painter.line_segment(
            [
                egui::pos2(x_click, y_bot),
                egui::pos2(x_click, y_top + 4.0),
            ],
            egui::Stroke::new(1.6_f32, crate::ui_style::ACCENT_CYAN),
        );
        for echo in 1..=3 {
            let gain = fb.powi(echo);
            if gain < 0.04 {
                break;
            }
            let x_echo = (x_click + (echo as f32) * 5.5).min(right_rect.right());
            let h = (y_bot - y_top - 4.0) * gain;
            painter.line_segment(
                [egui::pos2(x_echo, y_bot), egui::pos2(x_echo, y_bot - h)],
                egui::Stroke::new(1.0_f32, crate::ui_style::ACCENT_AMBER),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serialization_preserves_every_coda_control_and_rejects_unknown_enums() {
        for profile in WhaleProfile::ALL {
            for rhythm in CodaRhythm::ALL {
                let original = CodaVowelParams {
                    profile,
                    rhythm,
                    time_stretch: 12.5,
                    sac_length_cm: 3.125,
                    diphthong_cm: -0.75,
                    vowel_morph: 0.625,
                    coarticulation: 0.5,
                    ipi_ms: 3.104,
                    echo_decay: 0.5,
                    first_pulse_gate: 0.25,
                    formant_q: 8.5,
                    coda_duration_s: 1.5,
                    input_gain: 1.25,
                    stereo_spread: 0.75,
                    strike_level: 0.625,
                    off_axis: 0.61,
                    valve_shunt: 0.85,
                };
                let encoded = serde_json::to_vec(&StoredCodaVowel::from(original)).unwrap();
                let decoded: StoredCodaVowel = serde_json::from_slice(&encoded).unwrap();
                assert_eq!(CodaVowelParams::from(decoded), original);
            }
        }
        let default: StoredCodaVowel = serde_json::from_str("{}").unwrap();
        assert_eq!(CodaVowelParams::from(default), CodaVowelParams::default());
        assert!(serde_json::from_str::<StoredCodaVowel>(r#"{"profile":"orca"}"#).is_err());
        let invalid: StoredCodaVowel =
            serde_json::from_str(r#"{"time_stretch":0.25}"#).unwrap();
        assert!(!CodaVowelParams::from(invalid).is_valid());
    }
}
