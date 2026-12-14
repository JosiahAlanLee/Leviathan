// SPDX-License-Identifier: BSD-3-Clause
use eframe::egui;
use leviathan_dsp::aggregate::{centre, Params, BANDS, MIXED, NAMES};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(remote = "Params")]
pub(crate) struct ParamDef {
    #[serde(default)]
    moving: bool,
    a: [u8; BANDS],
    b: [u8; BANDS],
    morph: f32,
    root_hz: f32,
    harmonic: f32,
    release_ms: f32,
    ring_ms: f32,
    mix: f32,
    gain: f32,
}

pub(crate) fn editor(ui: &mut egui::Ui, p: &mut Params, levels: Option<&[f32; BANDS]>) -> bool {
    let before = *p;
    ui.checkbox(&mut p.moving, "Track moving partials")
        .on_hover_text("Follow up to 32 peaks. Switching modes clears held audio and tails.");
    if p.moving {
        ui.small("Meters follow pitch. Each partial keeps its starting map cell and ByteBus bit.");
    }
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width().min(480.0), 40.0), egui::Sense::hover(),
    );
    let width = rect.width() / BANDS as f32;
    ui.painter().rect_filled(rect, 2.0, ui.visuals().extreme_bg_color);
    if let Some(levels) = levels {
        for (i, level) in levels.iter().enumerate() {
            let h = (level.sqrt() * 1.6).min(1.0) * rect.height();
            let bar = egui::Rect::from_min_size(
                egui::pos2(rect.left() + width * i as f32, rect.bottom() - h),
                egui::vec2((width - 1.0).max(0.0), h),
            );
            ui.painter().rect_filled(bar, 0.0, crate::ui_style::ACCENT_CYAN);
        }
    }
    ui.add(egui::Slider::new(&mut p.morph, 0.0..=1.0).text("A → B"));
    ui.add(egui::Slider::new(&mut p.harmonic, 0.0..=1.0).text("Harmonic"));
    ui.add(egui::Slider::new(&mut p.root_hz, 20.0..=1000.0).logarithmic(true).text("Root Hz"));
    ui.add(egui::Slider::new(&mut p.release_ms, 2.0..=2000.0).logarithmic(true).text("Release ms"));
    ui.add(egui::Slider::new(&mut p.ring_ms, 10.0..=4000.0).logarithmic(true).text("Bell ms"));
    ui.add(egui::Slider::new(&mut p.mix, 0.0..=1.0).text("Wet"));
    ui.add(egui::Slider::new(&mut p.gain, 0.0..=4.0).text("Wet gain"));

    ui.small("Choose a sound, then click a band. Each row follows one ByteBus bit.");
    let key = ui.make_persistent_id("aggregate_brush");
    let mut brush = ui.data(|d| d.get_temp::<u8>(key)).unwrap_or(0);
    ui.horizontal_wrapped(|ui| {
        for (id, name) in NAMES.iter().enumerate() {
            ui.selectable_value(&mut brush, id as u8, *name);
        }
    });
    ui.data_mut(|d| d.insert_temp(key, brush));
    ui.horizontal_wrapped(|ui| {
        if ui.small_button("Fill A").clicked() { p.a.fill(brush); }
        if ui.small_button("Fill B").clicked() { p.b.fill(brush); }
        if ui.small_button("A → B").clicked() { p.b = p.a; }
        if ui.small_button("Mixed B").clicked() { p.b = MIXED; }
    });
    let tags = ["S", "W", "B", "Br", "G", "C", "–"];
    for octave in 0..8 {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.monospace(format!("{octave}"));
            for (label, map) in [("A", &mut p.a), ("B", &mut p.b)] {
                ui.label(label);
                for i in octave * 4..octave * 4 + 4 {
                    let id = map[i] as usize;
                    let mut button = egui::Button::new(tags[id]).small();
                    if map[i] == brush { button = button.fill(ui.visuals().selection.bg_fill); }
                    if ui.add_sized([22.0, 18.0], button)
                        .on_hover_text(format!("{} · {:.1} Hz · {}", label, centre(i), NAMES[id]))
                        .clicked()
                    {
                        map[i] = brush;
                    }
                }
            }
        });
    }
    *p != before
}
