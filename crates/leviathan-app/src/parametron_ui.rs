// SPDX-License-Identifier: BSD-3-Clause
//! Saved controls, editor and node readout for the parametron ring.
use eframe::egui;
use leviathan_dsp::parametron::{Params, CORES};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StoredParametron {
    pub base_hz: f32,
    pub drive: f32,
    pub ring: f32,
    pub spread: f32,
    pub pairs: bool,
    pub vote: f32,
    pub memory: f32,
    pub rest_ms: f32,
    pub bite: f32,
    pub tilt: f32,
    pub width: f32,
    pub gain: f32,
}

impl Default for StoredParametron {
    fn default() -> Self {
        Params::default().into()
    }
}

impl From<Params> for StoredParametron {
    fn from(p: Params) -> Self {
        let Params { base_hz, drive, ring, spread, pairs, vote, memory, rest_ms, bite, tilt, width, gain } = p;
        Self { base_hz, drive, ring, spread, pairs, vote, memory, rest_ms, bite, tilt, width, gain }
    }
}

impl From<StoredParametron> for Params {
    fn from(p: StoredParametron) -> Self {
        let StoredParametron { base_hz, drive, ring, spread, pairs, vote, memory, rest_ms, bite, tilt, width, gain } = p;
        Self { base_hz, drive, ring, spread, pairs, vote, memory, rest_ms, bite, tilt, width, gain }
    }
}

pub(crate) fn editor(
    ui: &mut egui::Ui, p: &mut Params, slider: impl Fn(&mut egui::Ui, egui::Slider<'_>) -> egui::Response,
) -> bool {
    let mut changed = ui.checkbox(&mut p.pairs, "Pairs")
        .on_hover_text("Two cores per harmonic: equal bits sound and opposite bits cancel, so the byte shapes the tone. Off gives each core its own harmonic.").changed();
    let mut add = |ui: &mut egui::Ui, value: &mut f32, range: std::ops::RangeInclusive<f32>, log: bool, name: &str, tip: &str| {
        let control = egui::Slider::new(value, range).logarithmic(log)
            .clamping(egui::SliderClamping::Edits).text(name);
        changed |= slider(ui, control).on_hover_text(tip).changed();
    };
    add(ui, &mut p.base_hz, 20.0..=2000.0, true, "Base Hz", "Pitch of the first core at 0 V.");
    add(ui, &mut p.drive, 0.0..=1.0, false, "Drive", "Depth of the pump. More starts the cores faster and brighter.");
    add(ui, &mut p.ring, 4.0..=400.0, true, "Ring", "How long a core rings on. Longer rings need less Drive.");
    add(ui, &mut p.spread, 0.0..=1.0, false, "Spread", "0 tunes every core alike, so opposite bits cancel. 1 tunes them to harmonics.");
    add(ui, &mut p.vote, -1.0..=1.0, false, "Vote", "Pull of both neighbours on the next bit. Negative makes neighbours disagree.");
    add(ui, &mut p.memory, 0.0..=1.0, false, "Memory", "Pull of the core's own last bit.");
    add(ui, &mut p.rest_ms, 1.0..=250.0, true, "Rest ms", "Gap between bits. The cores restart in three groups, half a rest apart.");
    add(ui, &mut p.bite, 0.0..=1.0, false, "Bite", "0 is round. 1 hears the saturated coil current.");
    add(ui, &mut p.tilt, 0.0..=1.0, false, "Tilt", "Fades the upper cores.");
    add(ui, &mut p.width, 0.0..=1.0, false, "Width", "Spreads the cores left and right. At 0, opposite pairs cancel completely.");
    add(ui, &mut p.gain, 0.0..=1.0, false, "Gain", "Output level.");
    if !p.rings() {
        ui.small(format!("Below threshold: the cores only echo what you play in. Raise Drive past {:.2}.", 2.0 / p.ring));
    }
    changed
}

/// One bead per core: up for the reference phase, down for the opposite.
pub(crate) fn paint_mini(painter: &egui::Painter, rect: egui::Rect, p: &Params, word: Option<u8>) {
    let y = rect.center().y;
    let gap = 7.0;
    let x0 = rect.left() + 9.0;
    let line = egui::Stroke::new(1.0_f32, crate::ui_style::ACCENT_CYAN.gamma_multiply(0.35));
    painter.line_segment([egui::pos2(x0 - 3.0, y), egui::pos2(x0 + gap * (CORES - 1) as f32 + 3.0, y)], line);
    for k in 0..CORES {
        let up = word.is_some_and(|w| w >> k & 1 != 0);
        let at = egui::pos2(x0 + gap * k as f32, if up { y - 4.0 } else { y + 4.0 });
        let color = if up { crate::ui_style::ACCENT_AMBER } else { crate::ui_style::ACCENT_CYAN };
        painter.circle_filled(at, 2.2, if word.is_some() && p.rings() { color } else { color.gamma_multiply(0.35) });
    }
    painter.text(
        egui::pos2(x0 + gap * CORES as f32 + 4.0, y), egui::Align2::LEFT_CENTER,
        format!("{:.0}Hz", p.base_hz), egui::FontId::monospace(8.5), crate::ui_style::ACCENT_CYAN,
    );
}
