// SPDX-License-Identifier: BSD-3-Clause
use crate::ui_style;
use eframe::egui::{self, pos2, vec2, Align2, FontId, Rect, Sense, Stroke};
use leviathan_dsp::audio_analysis::{ProbeReading, PROBE_BAND_HZ};
use leviathan_dsp::eq::{EqSettings, EQ_NAMES};

fn db(value: f32) -> String {
    if value <= -180.0 {
        "−∞".into()
    } else {
        format!("{value:.1}")
    }
}

pub(crate) fn gain_readout(reading: &ProbeReading) -> String {
    format!(
        "{} dBFS  ·  {} dBTP",
        db(reading.peak_dbfs[0].max(reading.peak_dbfs[1])),
        db(reading.true_peak_dbtp[0].max(reading.true_peak_dbtp[1]))
    )
}

pub(crate) fn meter(ui: &mut egui::Ui, reading: Option<&ProbeReading>, master: bool) {
    let (rect, response) = ui.allocate_exact_size(
        vec2(ui.available_width().clamp(52.0, 132.0), 16.0),
        Sense::hover(),
    );
    let painter = ui.painter();
    painter.rect_filled(rect, 2.0, ui_style::BG_WELL);
    if let Some(reading) = reading {
        let x = |db: f32| rect.left() + rect.width() * ((db + 60.0) / 60.0).clamp(0.0, 1.0);
        for ch in 0..2 {
            let y = rect.top() + ch as f32 * 8.0;
            painter.rect_filled(
                Rect::from_min_max(
                    pos2(rect.left(), y),
                    pos2(x(reading.fast_peak_dbfs[ch]), y + 7.0),
                ),
                1.0,
                ui_style::ACCENT_CYAN.gamma_multiply(0.45),
            );
            painter.rect_filled(
                Rect::from_min_max(
                    pos2(rect.left(), y + 1.0),
                    pos2(x(reading.vu_dbfs[ch]), y + 6.0),
                ),
                1.0,
                ui_style::ACCENT_EMERALD,
            );
            let hold = x(reading.hold_dbfs[ch]);
            painter.line_segment(
                [pos2(hold, y), pos2(hold, y + 7.0)],
                Stroke::new(1.0_f32, ui_style::TEXT_PRIMARY),
            );
        }
        if reading.clipped.iter().any(|clip| *clip) {
            painter.circle_filled(
                pos2(rect.right() - 3.0, rect.top() + 3.0),
                2.5,
                ui_style::ACCENT_AMBER,
            );
        }
        let title = gain_readout(reading);
        ui.label(egui::RichText::new(title).monospace().size(9.0))
            .on_hover_text(format!(
                "L: {} dBFS / {} dBTP\nR: {} dBFS / {} dBTP",
                db(reading.peak_dbfs[0]),
                db(reading.true_peak_dbtp[0]),
                db(reading.peak_dbfs[1]),
                db(reading.true_peak_dbtp[1])
            ));
        if master {
            let lufs = |value: Option<f32>| value.map_or_else(|| "–".into(), db);
            ui.small(format!(
                "LUFS  M {}  S {}  I {}",
                lufs(reading.momentary_lufs),
                lufs(reading.short_term_lufs),
                lufs(reading.integrated_lufs)
            ));
        }
    } else {
        ui.small("— dBFS  ·  — dBTP");
    }
    response
        .on_hover_text("Stereo peak and VU · white marker is peak hold · amber indicates clipping");
}

pub(crate) fn spectrum_eq(
    ui: &mut egui::Ui,
    eq: &mut EqSettings,
    reading: Option<&ProbeReading>,
    rate: u32,
) -> bool {
    let previous = *eq;
    ui.horizontal(|ui| {
        ui.checkbox(&mut eq.enabled, "Enable EQ");
        ui.small("Spectrum −90 to 0 dBFS · EQ ±24 dB");
    });
    let (rect, _) =
        ui.allocate_exact_size(vec2(ui.available_width().max(160.0), 178.0), Sense::hover());
    let plot = rect.shrink2(vec2(10.0, 15.0));
    let x = |hz: f32| plot.left() + plot.width() * ((hz / 10.0).ln() / 2200.0_f32.ln());
    let y = |gain: f32| plot.top() + plot.height() * (0.5 - gain.clamp(-24.0, 24.0) / 48.0);
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(rect, 4.0, ui_style::BG_WELL);
    for (hz, label) in [
        (20.0, "20"),
        (100.0, "100"),
        (1000.0, "1k"),
        (10000.0, "10k"),
    ] {
        let x = x(hz);
        painter.line_segment(
            [pos2(x, plot.top()), pos2(x, plot.bottom())],
            Stroke::new(1.0_f32, ui_style::TEXT_DIM.gamma_multiply(0.25)),
        );
        painter.text(
            pos2(x, plot.bottom() + 3.0),
            Align2::CENTER_TOP,
            label,
            FontId::monospace(10.0),
            ui_style::TEXT_MUTED,
        );
    }
    painter.line_segment(
        [pos2(plot.left(), y(0.0)), pos2(plot.right(), y(0.0))],
        Stroke::new(1.0_f32, ui_style::TEXT_DIM.gamma_multiply(0.5)),
    );
    if let Some(reading) = reading {
        let half = plot.width() / 80.0;
        for (hz, dbfs) in PROBE_BAND_HZ.into_iter().zip(reading.spectrum_dbfs) {
            let height = plot.height() * ((dbfs + 90.0) / 90.0).clamp(0.0, 1.0);
            painter.rect_filled(
                Rect::from_min_max(
                    pos2(x(hz) - half, plot.bottom() - height),
                    pos2(x(hz) + half, plot.bottom()),
                ),
                1.0,
                ui_style::ACCENT_CYAN.gamma_multiply(0.38),
            );
        }
    }
    let curve = eq.response(rate.max(8_000) as f32);
    let points = PROBE_BAND_HZ
        .into_iter()
        .zip(curve)
        .map(|(hz, db)| pos2(x(hz), y(db)))
        .collect();
    painter.add(egui::Shape::line(
        points,
        Stroke::new(1.5_f32, ui_style::ACCENT_AMBER),
    ));
    for (i, band) in eq.bands.iter_mut().enumerate() {
        if !band.enabled {
            continue;
        }
        let center = pos2(x(band.hz), y(band.gain_db));
        let hit = ui.interact(
            Rect::from_center_size(center, vec2(24.0, 24.0)),
            ui.id().with(("eq_point", i)),
            Sense::drag(),
        );
        painter.circle_filled(
            center,
            if hit.hovered() || hit.dragged() {
                6.0
            } else {
                4.0
            },
            ui_style::ACCENT_AMBER,
        );
        if hit.dragged() {
            if let Some(pointer) = hit.interact_pointer_pos() {
                let x = ((pointer.x - plot.left()) / plot.width()).clamp(0.0, 1.0);
                let y = ((pointer.y - plot.top()) / plot.height()).clamp(0.0, 1.0);
                band.hz = (10.0 * 2200.0_f32.powf(x)).min(22000.0);
                band.gain_db = (0.5 - y) * 48.0;
            }
        }
        hit.on_hover_text(EQ_NAMES[i]);
    }
    egui::Grid::new(ui.id().with("eq_fields")).show(ui, |ui| {
        for (i, band) in eq.bands.iter_mut().enumerate() {
            ui.checkbox(&mut band.enabled, EQ_NAMES[i]);
            ui.add(
                egui::DragValue::new(&mut band.hz)
                    .range(10.0..=22000.0)
                    .speed(2.0)
                    .suffix(" Hz"),
            );
            ui.add(
                egui::DragValue::new(&mut band.gain_db)
                    .range(-24.0..=24.0)
                    .speed(0.1)
                    .suffix(" dB"),
            );
            ui.add(
                egui::DragValue::new(&mut band.q)
                    .range(0.25..=8.0)
                    .speed(0.01)
                    .prefix("Q "),
            );
            if i == 0 || i == 5 {
                let slope = if band.steep { "24 dB/oct" } else { "12 dB/oct" };
                ui.toggle_value(&mut band.steep, slope);
            }
            ui.end_row();
        }
    });
    previous != *eq
}
