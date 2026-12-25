// SPDX-License-Identifier: BSD-3-Clause
//! Inspector and node readout for the Shield module.
use crate::ui_style::{ACCENT_AMBER, ACCENT_CYAN};
use eframe::egui;
use leviathan_dsp::shield::{FIGURES, NAMES};

const ROLES: [&str; FIGURES] = [
    "Mother 1", "Mother 2", "Mother 3", "Mother 4", "Daughter 1", "Daughter 2", "Daughter 3",
    "Daughter 4", "Niece 1", "Niece 2", "Niece 3", "Niece 4", "Right witness", "Left witness",
    "Judge", "Reconciler",
];
const LINE: f32 = 7.0;
const ROW: f32 = 4.0 * LINE + 12.0;

/// Middle of a figure in eighths of the width and in rows, right to left as charts are written.
fn place(i: usize) -> (f32, f32) {
    match i {
        0..=7 => (7.5 - i as f32, 0.0),
        8..=11 => (7.0 - 2.0 * (i - 8) as f32, 1.0),
        12..=13 => (6.0 - 4.0 * (i - 12) as f32, 2.0),
        14 => (4.0, 3.0),
        _ => (1.0, 3.0),
    }
}

fn pits(middle: egui::Pos2, single: bool, radius: f32, paint: impl Fn(egui::Pos2, f32)) {
    if single {
        paint(middle, radius);
    } else {
        paint(middle - egui::vec2(LINE * 0.55, 0.0), radius);
        paint(middle + egui::vec2(LINE * 0.55, 0.0), radius);
    }
}

pub(crate) fn editor(ui: &mut egui::Ui, root: &mut u8, flaw: &mut u8, word: Option<u8>) -> bool {
    let mut changed = ui.add(egui::Slider::new(root, 24..=72).text("Root MIDI"))
        .on_hover_text("Pitch of the lowest figure.").changed();
    ui.small("Click a line to choose what the Flaw gate flips. Mothers cannot be wrong, only different.");
    changed |= chart(ui, flaw, word).0;
    let line = usize::from(*flaw);
    ui.small(match word {
        Some(w) => format!("Reading {}: {} · Flaw: {}, line {}", ROLES[usize::from(w >> 4)],
            NAMES[usize::from(w & 15)], ROLES[4 + line / 4], line % 4 + 1),
        None => format!("Listening for sixteen points · Flaw: {}, line {}", ROLES[4 + line / 4], line % 4 + 1),
    });
    changed
}

fn line_at(rect: egui::Rect, figure: usize, line: u8) -> egui::Pos2 {
    let (x, row) = place(figure);
    rect.min + egui::vec2(x * rect.width() / 8.0, (row + 0.5) * ROW + (f32::from(line) - 1.5) * LINE)
}

/// The chart as a tree of lines. The figure being read shows its points. A click on any
/// line below the mothers makes it the one a Flaw gate flips.
fn chart(ui: &mut egui::Ui, flaw: &mut u8, word: Option<u8>) -> (bool, egui::Rect) {
    let mut changed = false;
    let width = ui.available_width().clamp(200.0, 380.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 4.0 * ROW), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 3.0, egui::Color32::from_rgb(24, 20, 20));
    for (i, role) in ROLES.iter().enumerate() {
        let reading = word.filter(|w| usize::from(w >> 4) == i).map(|w| w & 15);
        for line in 0..4_u8 {
            let at = line_at(rect, i, line);
            let id = i as i32 * 4 + i32::from(line) - 16;
            let chosen = id == i32::from(*flaw);
            let mut hovered = false;
            if (0..i32::from(leviathan_dsp::shield::FLAWS)).contains(&id) {
                let hit = egui::Rect::from_center_size(at, egui::vec2((width / 8.0).min(26.0), LINE));
                let response = ui.interact(hit, ui.id().with(("shield line", id)), egui::Sense::click())
                    .on_hover_text(format!("{role}, line {}", line + 1));
                hovered = response.hovered();
                if response.clicked() && !chosen {
                    *flaw = id as u8;
                    changed = true;
                }
            }
            let color = if chosen { egui::Color32::from_rgb(70, 230, 160) }
                else if reading.is_some() { ACCENT_AMBER }
                else { ACCENT_CYAN.gamma_multiply(if hovered { 0.9 } else { 0.35 }) };
            match reading {
                Some(f) => pits(at, f >> line & 1 == 1, 2.4, |p, r| { painter.circle_filled(p, r, color); }),
                None => { painter.line_segment(
                    [at - egui::vec2(5.0, 0.0), at + egui::vec2(5.0, 0.0)],
                    egui::Stroke::new(if chosen { 2.5_f32 } else { 1.5_f32 }, color),
                ); }
            }
        }
    }
    (changed, rect)
}

/// The figure being read and its name.
pub(crate) fn paint_mini(painter: &egui::Painter, rect: egui::Rect, word: Option<u8>) {
    let x = rect.left() + 12.0;
    let step = (rect.height() - 4.0) / 4.0;
    for line in 0..4_u8 {
        let at = egui::pos2(x, rect.top() + 2.0 + (f32::from(line) + 0.5) * step);
        let color = if word.is_some() { ACCENT_AMBER } else { ACCENT_CYAN.gamma_multiply(0.35) };
        pits(at, word.is_some_and(|w| w >> line & 1 == 1), 1.6, |p, r| { painter.circle_filled(p, r, color); });
    }
    painter.text(
        egui::pos2(x + 12.0, rect.center().y), egui::Align2::LEFT_CENTER,
        word.map_or("listening", |w| NAMES[usize::from(w & 15)]),
        egui::FontId::monospace(8.5), ACCENT_CYAN,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_on_a_derived_line_moves_the_flaw_and_mothers_ignore_it() {
        let ctx = egui::Context::default();
        let mut flaw = 5;
        let frame = |events: Vec<egui::Event>, flaw: &mut u8| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(500.0, 500.0))),
                events, ..Default::default()
            };
            let mut out = (false, egui::Rect::NOTHING);
            let _ = ctx.run(input, |ctx| { egui::CentralPanel::default().show(ctx, |ui| {
                out = chart(ui, flaw, Some(0x46));
            }); });
            out
        };
        frame(vec![], &mut flaw);
        let (_, rect) = frame(vec![], &mut flaw);
        for (figure, line, expected) in [(14, 3, 43), (0, 1, 43), (4, 0, 0), (15, 2, 0), (12, 2, 34)] {
            let pos = line_at(rect, figure, line);
            let button = |pressed| egui::Event::PointerButton {
                pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default(),
            };
            let before = flaw;
            frame(vec![egui::Event::PointerMoved(pos)], &mut flaw);
            frame(vec![button(true)], &mut flaw);
            let (changed, _) = frame(vec![button(false)], &mut flaw);
            assert_eq!(flaw, expected, "figure {figure} line {line}");
            assert_eq!(changed, flaw != before);
        }
    }
}
