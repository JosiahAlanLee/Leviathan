//! Compact audition surface in the existing lane and step editors.
use super::*;

impl LeviathanApp {
    pub(super) fn prism_strip(&mut self, ui: &mut egui::Ui, lane: usize) {
        ui.horizontal_wrapped(|ui| {
            ui.strong("Prism Harp · D Dorian");
            if ui
                .button("Load harp shader")
                .on_hover_text("Replace the active Scene shader. Open Visuals to see the strings.")
                .clicked()
            {
                self.viewport.load_prism();
            }
        });
        let play = !self.playing && self.offline_player.is_none();
        let (rect, response) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), 68.),
            egui::Sense::click_and_drag(),
        );
        let painter = ui.painter_at(rect);
        let w = rect.width() / 7.;
        let colors = [
            [255, 68, 84],
            [255, 147, 40],
            [255, 216, 52],
            [80, 230, 135],
            [60, 178, 255],
            [130, 119, 255],
            [210, 114, 255],
        ];
        for (i, rgb) in colors.iter().enumerate() {
            let color = egui::Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
            let x = rect.left() + (i as f32 + 0.5) * w;
            let power = self.latest_scope.prism[i][0];
            let box_rect = egui::Rect::from_center_size(
                egui::pos2(x, rect.center().y),
                egui::vec2((w - 2.).max(1.), rect.height()),
            );
            painter.rect_filled(box_rect, 3., color.gamma_multiply(0.09 + 0.42 * power));
            painter.vline(
                x,
                rect.top() + 4.0..=rect.bottom() - 22.,
                egui::Stroke::new(1.5 + power * 4., color),
            );
            painter.text(
                egui::pos2(x, rect.bottom() - 12.),
                egui::Align2::CENTER_CENTER,
                ["D", "E", "F", "G", "A", "B", "C"][i],
                egui::FontId::monospace(13.),
                color,
            );
        }
        if !play {
            ui.small("Pause to audition the strings.");
            return;
        }
        ui.small("Tap or drag across strings. Pluck near either end for brighter notes.");
        let id = response.id.with("last_string");
        if response.is_pointer_button_down_on() {
            if let Some(pos) = response
                .interact_pointer_pos()
                .filter(|p| rect.contains(*p))
            {
                let i = (((pos.x - rect.left()) / w) as usize).min(6);
                if !response.clicked() && ui.data(|d| d.get_temp::<usize>(id)) == Some(i) {
                    return;
                }
                ui.data_mut(|d| d.insert_temp(id, i));
                self.pluck(lane, i, rect, pos);
            }
        } else {
            if response.clicked() && ui.data(|d| d.get_temp::<usize>(id)).is_none() {
                if let Some(pos) = response.interact_pointer_pos() {
                    self.pluck(
                        lane,
                        (((pos.x - rect.left()) / w) as usize).min(6),
                        rect,
                        pos,
                    );
                }
            }
            ui.data_mut(|d| d.remove::<usize>(id));
        }
    }

    fn pluck(&mut self, lane: usize, i: usize, rect: egui::Rect, pos: egui::Pos2) {
        let mut cell = NoteCell {
            active: true,
            midi: [50, 52, 53, 55, 57, 59, 60][i],
            ..Default::default()
        };
        if !self.edit_lane_patch {
            cell.lock = self.patterns[self.selected_pattern].lanes[lane][self.cursor.row].lock;
        }
        cell.lock.mask |= 1;
        cell.lock.values[0] = ((pos.y - rect.top()) / rect.height()).clamp(0., 1.);
        self.send_audio(AudioCommand::PreviewStep { lane, cell });
    }
}
