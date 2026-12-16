//! The lane header shares horizontal scrolling with the pattern, while rows
//! scroll vertically beneath it. Keeping both in one horizontal coordinate
//! system avoids a one-frame header/body offset during wheel or cursor scrolling.

use super::*;
mod indicators;

fn column<R>(
    ui: &mut egui::Ui,
    width: f32,
    height: f32,
    contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    ui.allocate_ui_with_layout(
        egui::vec2(width, height),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_min_width(width);
            contents(ui)
        },
    )
    .inner
}

impl LeviathanApp {
    pub(super) fn control_catalog(&self, selected: usize) -> control_ui::TargetCatalog {
        let mut base_cv = self.latest_cv;
        let base_row = self.control_editor.selection.map_or(self.cursor.row, |selection| selection.row);
        let automation = self.patterns[selected].automation[base_row];
        base_cv.z_v = automation.z * 10.0;
        base_cv.roll_v = automation.roll * 5.0;
        base_cv.feedback_v = automation.feedback * 10.0;
        let mut control_catalog = control_ui::TargetCatalog::new(
            &self.patch_studio_ui.graph, &self.instruments, &self.lane_patches, &base_cv);
        let visual_base = leviathan_gpu::VisualUniforms::from_cv(&base_cv, 0, 1, 1);
        control_catalog.add_performance_targets(&morph_ui::LiveMorphSnapshot {
            buses: self.lane_mix.mix_buses.settings().automation(),
            lane_patches: &self.lane_patches,
            cz: &self.instruments.cz,
            lane_channels: self.lane_mix.dsp_channels(),
            lane_inserts: &self.instruments.lane_inserts,
            mixer_eq: self.instruments.mixer_eq,
                mixer_drive: self.instruments.mixer_drive,
            master_send: self.master_send,
            space_level: self.instruments.echo.space_level,
            bender_params: self.bender_params,
            optical: self.instruments.optical_reader,
            shader_return_centre: self.instruments.shader_bus.keying().centre_norm(),
            visual: visual_base,
        }, self.instruments.performance_morph.live_morph);
        control_catalog
    }

    pub(super) fn draw_tracker_grid(
        &mut self,
        ui: &mut egui::Ui,
        selected: usize,
        portrait: bool,
        follow_row: Option<usize>,
    ) {
        editing_history::mark_interaction(ui, editing_history::Scope::Pattern);
        let clip_lanes = self.instruments.clip_lanes.clone();
        if let Some(clips) = &clip_lanes {
            if let Some((_, warning)) = clips.tempo_warnings(self.bpm).next() {
                ui.colored_label(crate::ui_style::ACCENT_AMBER, warning);
            }
        }
        self.cursor.clamp_to_pattern(self.patterns[selected].length);
        tracker_focus::register(ui);
        if let Some(selection) = &mut self.control_editor.selection {
            let last = self.patterns[selected].length.saturating_sub(1);
            selection.row = selection.row.min(last);
            selection.anchor = selection.anchor.min(last);
        }
        let control_catalog = self.control_catalog(selected);
        if self.control_editor.selection.is_some_and(|selection|
            matches!(self.patterns[selected].controls.lanes[selection.lane].target,
                leviathan_core::control::ControlTarget::Visual { .. })) {
            self.draw_visual_run_mode(ui);
        }
        if let Some(selection) = self.control_editor.selection {
            if crate::phrase_ui::editor(ui, &mut self.patterns, selected, selection.lane,
                &mut self.histories[selected], &control_catalog) {
                self.push_full_pattern(selected);
            }
        }
        if self.control_editor.inspector(ui, &mut self.patterns[selected],
            &mut self.histories[selected], &control_catalog) {
            self.push_full_pattern(selected);
        }
        if self.control_editor.toolbar(ui, &mut self.patterns[selected], &mut self.histories[selected]) {
            self.push_full_pattern(selected);
        }
        let control_moved = std::mem::take(&mut self.control_editor.moved);
        let controls_selected = self.control_editor.selection.is_some();
        let cur_lane = self.cursor.lane;
        let cur_row = self.cursor.row;
        let cur_col = self.cursor.column;
        let indicators = self.step_strip(ui, selected);
        let scroll_to_cursor = std::mem::take(&mut self.cursor.moved_this_frame);
        let sel_rect = self.cursor.active_rect();
        let pat_len = self.patterns[selected].length;
        let font = egui::TextStyle::Monospace.resolve(ui.style());
        let glyph_width = ui.fonts(|fonts| fonts.glyph_width(&font, '0'));
        let row_width = (glyph_width * 4.0 + 4.0).ceil();
        let column_gap = 4.0;
        let cell_padding = 2.0;
        let lane_width = if portrait {
            ((ui.available_width() - row_width - column_gap * NUM_LANES as f32) / NUM_LANES as f32)
                .floor()
                .max((glyph_width * 5.0 + cell_padding * 2.0).ceil())
        } else {
            // Five note/marker characters (including octave -1), two velocity
            // characters, and the two selectable labels' horizontal padding.
            (glyph_width * 7.0 + cell_padding * 4.0 + 2.0).ceil()
        };
        let control_width = if portrait { 116.0 } else { 136.0 };
        let total_width = row_width + (lane_width + column_gap) * NUM_LANES as f32
            + (control_width + column_gap) * leviathan_core::control::MAX_CONTROL_LANES as f32;
        let row_height = if portrait {
            30.0
        } else {
            ui.spacing().interact_size.y
        };
        let header_height = if portrait {
            42.0
        } else {
            ui.text_style_height(&egui::TextStyle::Monospace) + 30.0
        };
        let active_row = self.transport_position.1;
        ui.scope(|ui| {
            // Each nested scroller owns just its axis. In particular, Shift+wheel
            // must reach the horizontal parent instead of moving the row scroller.
            ui.style_mut().always_scroll_the_only_direction = false;
            egui::ScrollArea::horizontal()
                .id_salt("tracker_horizontal")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.set_min_width(total_width);
                    ui.spacing_mut().item_spacing.x = column_gap;
                    ui.allocate_ui_with_layout(
                        egui::vec2(total_width, header_height),
                        egui::Layout::left_to_right(egui::Align::TOP),
                        |ui| {
                            column(ui, row_width, header_height, |ui| ui.monospace("ROW"));
                            for (lane, patch) in self.lane_patches.iter().enumerate() {
                                let is_clip = clip_lanes.as_ref().is_some_and(|clips| clips.has_lane(lane));
                                let sounding = self.clips_sounding[lane];
                                let name = if is_clip {
                                    if let Some(index) = sounding.into_iter().flatten().next() {
                                        format!("{} C{index:02}", lane + 1)
                                    } else {
                                        format!("{} CLIP", lane + 1)
                                    }
                                } else {
                                    format!("{} {}", lane + 1, patch.machine.short_name())
                                };
                                let tooltip = if let Some(clips) = clip_lanes.as_ref().filter(|_| is_clip) {
                                    let playing = sounding.into_iter().flatten().filter_map(|index| {
                                        clips.name(lane, index).map(|file| format!("#{index} {file}"))
                                    }).collect::<Vec<_>>();
                                    if playing.is_empty() { "Clip lane".into() } else { playing.join("\n") }
                                } else {
                                    name.clone()
                                };
                                column(ui, lane_width, header_height, |ui| {
                                    if portrait {
                                        let button = egui::Button::new(
                                            egui::RichText::new(&name).monospace(),
                                        )
                                        .truncate()
                                        .selected(lane == cur_lane);
                                        ui.spacing_mut().button_padding.x = cell_padding;
                                        if ui
                                            .add_sized([lane_width, 28.0], button)
                                            .on_hover_text(&tooltip)
                                            .clicked()
                                        {
                                            tracker_focus::acquire(ui.ctx());
                                            self.control_editor.clear_selection();
                                            self.cursor.select(
                                                lane,
                                                cur_row,
                                                SubColumn::Note,
                                                false,
                                            );
                                        }
                                    } else {
                                        if is_clip {
                                            ui.scope(|ui| self.lane_mix.header(ui, &name, lane))
                                                .response.on_hover_text(&tooltip);
                                        } else {
                                            self.lane_mix.header(ui, &name, lane);
                                        }
                                    }
                                });
                            }
                            for lane in 0..leviathan_core::control::MAX_CONTROL_LANES {
                                column(ui, control_width, header_height, |ui| {
                                    self.control_editor.header(ui, lane, &self.patterns[selected].controls.lanes[lane],
                                        &control_catalog, cur_row, control_width, header_height);
                                });
                            }
                        },
                    );
                    ui.separator();
                    let mut horizontal_cursor_target = None;
                    egui::ScrollArea::vertical()
                        .id_salt("tracker_scroll")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.set_min_width(total_width);
                            let gap = if indicators { 10. } else { ui.spacing().item_spacing.y };
                            ui.spacing_mut().item_spacing.y = gap;
                            let grid_origin = ui.next_widget_position();
                            let grid_full = egui::Rect::from_min_size(
                                grid_origin,
                                egui::vec2(total_width, (row_height + gap) * ROWS_PER_PATTERN as f32 - gap),
                            );
                            ui.painter().rect_filled(grid_full, 2.0, crate::ui_style::BG_WELL);

                            // Subtle active-lane column highlight + vertical lane dividers
                            let cur_lane_x = grid_origin.x
                                + row_width
                                + column_gap
                                + cur_lane as f32 * (lane_width + column_gap);
                            let active_col_rect = egui::Rect::from_min_size(
                                egui::pos2(cur_lane_x - 2.0, grid_origin.y),
                                egui::vec2(lane_width + 4.0, grid_full.height()),
                            );
                            if !controls_selected {
                                ui.painter().rect_filled(active_col_rect, 0.0,
                                    egui::Color32::from_rgba_unmultiplied(76, 208, 232, 10));
                            }
                            for lane in 0..NUM_LANES {
                                let sep_x = grid_origin.x
                                    + row_width
                                    + column_gap * 0.5
                                    + lane as f32 * (lane_width + column_gap);
                                ui.painter().line_segment(
                                    [
                                        egui::pos2(sep_x, grid_origin.y),
                                        egui::pos2(sep_x, grid_full.bottom()),
                                    ],
                                    egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(24, 30, 38)),
                                );
                            }

                            for row in 0..ROWS_PER_PATTERN {
                                let row_rect = egui::Rect::from_min_size(
                                    ui.next_widget_position(),
                                    egui::vec2(total_width, row_height),
                                );
                                let is_playhead = self.playing
                                    && self.latest_song.pattern == selected
                                    && row == active_row;
                                if is_playhead {
                                    ui.painter().rect_filled(
                                        row_rect,
                                        2.0,
                                        egui::Color32::from_rgba_unmultiplied(64, 212, 142, 34),
                                    );
                                } else if row % 16 == 0 {
                                    ui.painter().rect_filled(
                                        row_rect,
                                        1.0,
                                        egui::Color32::from_rgb(24, 31, 40),
                                    );
                                    if row > 0 {
                                        ui.painter().line_segment(
                                            [row_rect.left_top(), row_rect.right_top()],
                                            egui::Stroke::new(1.0_f32, crate::ui_style::BORDER_SUBTLE),
                                        );
                                    }
                                } else if row % 4 == 0 {
                                    ui.painter().rect_filled(
                                        row_rect,
                                        1.0,
                                        egui::Color32::from_rgb(17, 22, 29),
                                    );
                                }
                                ui.allocate_ui_with_layout(
                                    egui::vec2(total_width, row_height),
                                    egui::Layout::left_to_right(egui::Align::Center),
                                    |ui| {
                                        let row_prefix = if is_playhead {
                                            format!("> {:02X}", row)
                                        } else {
                                            format!("  {:02X}", row)
                                        };
                                        let mut row_rt =
                                            egui::RichText::new(row_prefix).monospace();
                                        if row >= pat_len {
                                            row_rt = row_rt.color(crate::ui_style::TEXT_DIM);
                                        } else if is_playhead {
                                            row_rt = row_rt.strong().color(crate::ui_style::ACCENT_EMERALD);
                                        } else if row % 16 == 0 {
                                            row_rt = row_rt.strong().color(crate::ui_style::ACCENT_CYAN);
                                        } else if row % 4 == 0 {
                                            row_rt = row_rt.color(crate::ui_style::TEXT_PRIMARY);
                                        } else {
                                            row_rt = row_rt.color(crate::ui_style::TEXT_MUTED);
                                        }
                                        let row_label = column(ui, row_width, row_height, |ui| {
                                            ui.label(row_rt)
                                        });
                                        if !scroll_to_cursor && follow_row == Some(row) {
                                            let x = ui.clip_rect().center().x;
                                            ui.scroll_to_rect(
                                                egui::Rect::from_min_max(
                                                    egui::pos2(x, row_label.rect.top()),
                                                    egui::pos2(x, row_label.rect.bottom()),
                                                ),
                                                None,
                                            );
                                        }

                                        for lane in 0..NUM_LANES {
                                            column(ui, lane_width, row_height, |ui| {
                                                let lane_rect = ui.max_rect();
                                                let cell = self.patterns[selected].lanes[lane][row];
                                                if indicators && row < pat_len {
                                                    let marks_rect = egui::Rect::from_min_size(
                                                        egui::pos2(lane_rect.left(), row_rect.bottom()),
                                                        egui::vec2(lane_width, gap),
                                                    );
                                                    if let Some(response) = indicators::paint(ui, marks_rect, &cell) {
                                                        response.on_hover_ui(|ui| self.step_details(ui, lane, row, &cell));
                                                    }
                                                }
                                                let mark = inspector_ui::step_marker(&cell);
                                                let note_str = if cell.active {
                                                    if cell.air {
                                                        format!("AIR{mark}")
                                                    } else if clip_lanes.as_ref().is_some_and(|clips| clips.has_lane(lane)) {
                                                        format!("#{:02}{mark}", cell.midi)
                                                    } else {
                                                        format!("{}{mark}", midi_label(cell.midi))
                                                    }
                                                } else {
                                                    format!("---{mark}")
                                                };
                                                if portrait {
                                                    ui.spacing_mut().button_padding.x = cell_padding;
                                                    let here = !controls_selected && cur_lane == lane && cur_row == row;
                                                    let tone = if row >= pat_len || !cell.active {
                                                        egui::Color32::from_rgb(125, 130, 140)
                                                    } else {
                                                        egui::Color32::from_rgb(220, 235, 255)
                                                    };
                                                    let button = egui::Button::new(
                                                        egui::RichText::new(note_str)
                                                            .monospace()
                                                            .color(tone),
                                                    )
                                                    .truncate()
                                                    .selected(
                                                        here || (sel_rect.is_multi_cell()
                                                            && sel_rect.contains(lane, row)),
                                                    );
                                                    let response = ui.add_enabled_ui(row < pat_len, |ui| {
                                                        ui.add_sized([lane_width, 30.0], button)
                                                    }).inner.on_disabled_hover_text("Increase Rows to edit this inactive row")
                                                        .on_hover_ui(|ui| self.step_details(ui, lane, row, &cell));
                                                    if response.clicked() {
                                                        tracker_focus::acquire(ui.ctx());
                                                        self.control_editor.clear_selection();
                                                        self.cursor.select(
                                                            lane,
                                                            row,
                                                            SubColumn::Note,
                                                            ui.input(|i| i.modifiers.shift),
                                                        );
                                                    }
                                                    if response.double_clicked() && row < pat_len {
                                                        self.histories[selected]
                                                            .record_before_edit(
                                                                &self.patterns[selected],
                                                            );
                                                        let note = &mut self.patterns[selected]
                                                            .lanes[lane][row];
                                                        note.active = !note.active;
                                                        let cell = *note;
                                                        self.send_audio(AudioCommand::SetCell {
                                                            pattern: selected,
                                                            lane,
                                                            row,
                                                            cell,
                                                        });
                                                    }
                                                    if here && scroll_to_cursor {
                                                        response.scroll_to_me(None);
                                                        horizontal_cursor_target = Some(lane_rect);
                                                    }
                                                    return;
                                                }
                                                let vel_str = if cell.active {
                                                    format!("{:02X}", cell.velocity)
                                                } else {
                                                    "--".to_string()
                                                };

                                                let is_note_cur = !controls_selected && cur_lane == lane
                                                    && cur_row == row
                                                    && cur_col == SubColumn::Note;
                                                let is_vel_cur = !controls_selected && cur_lane == lane
                                                    && cur_row == row
                                                    && cur_col == SubColumn::Velocity;
                                                let in_block = sel_rect.is_multi_cell()
                                                    && sel_rect.contains(lane, row);

                                                let mut note_rt = egui::RichText::new(note_str)
                                                    .monospace()
                                                    .color(if in_block {
                                                        egui::Color32::from_rgb(245, 250, 255)
                                                    } else if row >= pat_len {
                                                        crate::ui_style::TEXT_DIM
                                                    } else if cell.active {
                                                        if mark == '*' {
                                                            crate::ui_style::ACCENT_AMBER
                                                        } else if mark == '?' {
                                                            crate::ui_style::ACCENT_CYAN
                                                        } else if cell.air {
                                                            egui::Color32::from_rgb(138, 226, 200)
                                                        } else {
                                                            egui::Color32::from_rgb(228, 238, 250)
                                                        }
                                                    } else if mark == '*' {
                                                        egui::Color32::from_rgb(175, 130, 62)
                                                    } else {
                                                        egui::Color32::from_rgb(82, 92, 106)
                                                    });
                                                let mut vel_rt = egui::RichText::new(vel_str)
                                                    .monospace()
                                                    .color(if in_block {
                                                        egui::Color32::from_rgb(175, 240, 205)
                                                    } else if row >= pat_len {
                                                        crate::ui_style::TEXT_DIM
                                                    } else if cell.active {
                                                        egui::Color32::from_rgb(112, 208, 166)
                                                    } else {
                                                        egui::Color32::from_rgb(66, 74, 86)
                                                    });
                                                if in_block {
                                                    let block_bg =
                                                        egui::Color32::from_rgba_unmultiplied(
                                                            45, 105, 180, 110,
                                                        );
                                                    note_rt = note_rt.background_color(block_bg);
                                                    vel_rt = vel_rt.background_color(block_bg);
                                                }

                                                ui.horizontal(|ui| {
                                                    ui.spacing_mut().item_spacing.x = 2.0_f32;
                                                    ui.spacing_mut().button_padding.x = cell_padding;
                                                    let shift_held =
                                                        ui.input(|i| i.modifiers.shift);
                                                    let r_note = ui.add_enabled(
                                                        row < pat_len,
                                                        egui::SelectableLabel::new(is_note_cur, note_rt),
                                                    ).on_disabled_hover_text("Increase Rows to edit this inactive row")
                                                        .on_hover_ui(|ui| self.step_details(ui, lane, row, &cell));
                                                    if r_note.clicked() {
                                                        tracker_focus::acquire(ui.ctx());
                                                        self.control_editor.clear_selection();
                                                        self.cursor.select(
                                                            lane,
                                                            row,
                                                            SubColumn::Note,
                                                            shift_held,
                                                        );
                                                    }
                                                    if r_note.double_clicked() {
                                                        self.histories[selected]
                                                            .record_before_edit(
                                                                &self.patterns[selected],
                                                            );
                                                        let target = &mut self.patterns[selected]
                                                            .lanes[lane][row];
                                                        target.active = !target.active;
                                                        let updated = *target;
                                                        self.send_audio(AudioCommand::SetCell {
                                                            pattern: selected,
                                                            lane,
                                                            row,
                                                            cell: updated,
                                                        });
                                                    }
                                                    if is_note_cur && scroll_to_cursor {
                                                        r_note.scroll_to_me(None);
                                                        horizontal_cursor_target = Some(lane_rect);
                                                    }

                                                    let r_vel = ui.add_enabled(
                                                        row < pat_len,
                                                        egui::SelectableLabel::new(is_vel_cur, vel_rt),
                                                    ).on_disabled_hover_text("Increase Rows to edit this inactive row")
                                                        .on_hover_ui(|ui| self.step_details(ui, lane, row, &cell));
                                                    if r_vel.clicked() {
                                                        tracker_focus::acquire(ui.ctx());
                                                        self.control_editor.clear_selection();
                                                        self.cursor.select(
                                                            lane,
                                                            row,
                                                            SubColumn::Velocity,
                                                            shift_held,
                                                        );
                                                    }
                                                    if is_vel_cur && scroll_to_cursor {
                                                        r_vel.scroll_to_me(None);
                                                        horizontal_cursor_target = Some(lane_rect);
                                                    }
                                                });
                                            });
                                        }
                                        for lane in 0..leviathan_core::control::MAX_CONTROL_LANES {
                                            column(ui, control_width, row_height, |ui| {
                                                let rect = ui.max_rect();
                                                let mut control = self.patterns[selected].controls.lanes[lane];
                                                if control.phrase.is_some() {
                                                    control.cells[row] = control.event_at(&self.patterns, row);
                                                }
                                                let (response, edit) = ui.add_enabled_ui(row < pat_len, |ui| {
                                                    self.control_editor.cell(ui, lane, row, &control, &control_catalog, control_width, row_height)
                                                }).inner;
                                                if response.clicked() { self.cursor.row = row; }
                                                if let Some(cell) = edit {
                                                    if self.histories[selected].edit(&mut self.patterns[selected], |pattern| {
                                                        let previous = pattern.controls.lanes[lane].cells[row];
                                                        pattern.controls.lanes[lane].cells[row] = cell;
                                                        previous != cell
                                                    }) { self.push_full_pattern(selected); }
                                                }
                                                if control_moved && self.control_editor.selection.is_some_and(|selection| selection.lane == lane && selection.row == row) {
                                                    response.scroll_to_me(None);
                                                    horizontal_cursor_target = Some(rect);
                                                }
                                            });
                                        }
                                    },
                                );
                            }
                            if indicators { ui.add_space(gap); }
                        });
                    // The vertical ScrollArea consumes scroll_to_me targets on
                    // both axes. Reissue the selected cell's rectangle here so
                    // keyboard navigation also reveals its horizontal column.
                    if let Some(rect) = horizontal_cursor_target {
                        ui.scroll_to_rect(rect, None);
                    }
                });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers, MouseWheelUnit};

    fn app(ctx: &egui::Context) -> LeviathanApp {
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = LeviathanApp::with_audio(&cc, |_, _, _, _, _| Err("UI test".into()));
        app.cursor.select(0, 0, SubColumn::Note, false);
        app.cursor.moved_this_frame = false;
        app
    }

    fn frame(
        ctx: &egui::Context,
        app: &mut LeviathanApp,
        width: f32,
        events: Vec<Event>,
    ) -> egui::FullOutput {
        frame_layout(ctx, app, width, false, events)
    }

    fn frame_layout(
        ctx: &egui::Context,
        app: &mut LeviathanApp,
        width: f32,
        portrait: bool,
        events: Vec<Event>,
    ) -> egui::FullOutput {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 300.0),
                )),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    app.draw_tracker_grid(ui, 0, portrait, None);
                });
            },
        )
    }

    fn visible_text(output: &egui::FullOutput, label: &str) -> Vec<egui::Rect> {
        output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text)
                    if text.galley.text() == label
                        && shape.clip_rect.contains_rect(text.visual_bounding_rect()) =>
                {
                    Some(text.visual_bounding_rect())
                }
                _ => None,
            })
            .collect()
    }

    fn bounds(output: &egui::FullOutput, label: &str) -> egui::Rect {
        *visible_text(output, label).first().unwrap_or_else(|| {
            let matches: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == label => {
                        Some((text.visual_bounding_rect(), shape.clip_rect))
                    }
                    _ => None,
                })
                .collect();
            panic!("Missing visible {label:?}; text/clip: {matches:?}")
        })
    }

    fn scroll(
        ctx: &egui::Context,
        app: &mut LeviathanApp,
        width: f32,
        delta: egui::Vec2,
    ) -> egui::FullOutput {
        let _ = frame(
            ctx,
            app,
            width,
            vec![
                Event::PointerMoved(egui::pos2(width / 2.0, 180.0)),
                Event::MouseWheel {
                    unit: MouseWheelUnit::Point,
                    delta,
                    modifiers: Modifiers::NONE,
                },
            ],
        );
        let mut output = frame(ctx, app, width, vec![]);
        for _ in 0..20 {
            output = frame(ctx, app, width, vec![]);
        }
        output
    }

    #[test]
    fn lane_headers_and_mute_solo_stay_visible_when_rows_scroll() {
        let ctx = egui::Context::default();
        let mut app = app(&ctx);
        let _ = frame(&ctx, &mut app, 610.0, vec![]);
        let initial = frame(&ctx, &mut app, 610.0, vec![]);
        let first_header = bounds(&initial, "1 KICK");
        let last_header = bounds(&initial, "8 KICK");
        assert!(
            last_header.right() < 610.0,
            "All eight lanes fit at laptop split width"
        );
        let first_row = bounds(&initial, "  00");
        assert!(first_header.bottom() < first_row.top());

        let output = scroll(&ctx, &mut app, 610.0, egui::vec2(0.0, -750.0));
        assert_eq!(bounds(&output, "1 KICK"), first_header);
        assert_eq!(bounds(&output, "8 KICK"), last_header);
        assert!(
            visible_text(&output, "  00").is_empty(),
            "Pattern rows actually scrolled"
        );
        assert_eq!(visible_text(&output, "M").len(), NUM_LANES);
        assert_eq!(visible_text(&output, "S").len(), NUM_LANES);

        let mute = bounds(&output, "M").center();
        let pointer = |pressed| Event::PointerButton {
            pos: mute,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let _ = frame(
            &ctx,
            &mut app,
            610.0,
            vec![Event::PointerMoved(mute), pointer(true)],
        );
        let _ = frame(&ctx, &mut app, 610.0, vec![pointer(false)]);
        assert_eq!(app.lane_mix.mute_mask, 1, "Pinned mute remains interactive");
    }

    #[test]
    fn horizontal_scroll_keeps_headers_and_note_columns_aligned() {
        let ctx = egui::Context::default();
        let mut app = app(&ctx);
        let _ = frame(&ctx, &mut app, 330.0, vec![]);
        let initial = frame(&ctx, &mut app, 330.0, vec![]);
        let header_before = bounds(&initial, "3 SUB");
        let note_before = bounds(&initial, "F#2 ");
        let output = scroll(&ctx, &mut app, 330.0, egui::vec2(-150.0, 0.0));
        let header_after = bounds(&output, "3 SUB");
        let note_after = bounds(&output, "F#2 ");
        assert!(header_after.left() < header_before.left() - 50.0);
        assert!(
            (header_before.left() - header_after.left() - (note_before.left() - note_after.left()))
                .abs()
                < 0.1
        );
        assert!(
            (note_after.top() - note_before.top()).abs() < 0.1,
            "Horizontal input must not move the vertical scroller"
        );
    }

    #[test]
    fn control_columns_share_note_rows_and_keep_header_alignment_while_scrolling() {
        use leviathan_core::control::{ControlCell, ControlOp, ControlTarget};
        let ctx = egui::Context::default();
        let mut app = app(&ctx);
        app.patterns[0].controls.lanes[0].enabled = true;
        app.patterns[0].controls.lanes[0].target = ControlTarget::Visual { parameter: 1 };
        app.patterns[0].controls.lanes[0].cells[0] = ControlCell { op: ControlOp::Set, value: 0.73, beats: 1.0, ..Default::default() };
        let _ = frame(&ctx, &mut app, 900.0, vec![]);
        let initial = frame(&ctx, &mut app, 900.0, vec![]);
        let header_before = bounds(&initial, "Zoom");
        let control_before = bounds(&initial, "= 0.73");
        let note = bounds(&initial, "C-2 ");
        assert!((note.center().y - control_before.center().y).abs() < 1.0, "Audio and control events must align on the same row");
        let output = scroll(&ctx, &mut app, 900.0, egui::vec2(-150.0, 0.0));
        let header_after = bounds(&output, "Zoom");
        let control_after = bounds(&output, "= 0.73");
        assert!(header_after.left() < header_before.left() - 50.0);
        assert!((header_before.left() - header_after.left() - (control_before.left() - control_after.left())).abs() < 0.1);
    }

    #[test]
    fn cursor_navigation_reveals_lower_rows_and_the_selected_lane() {
        let ctx = egui::Context::default();
        let mut app = app(&ctx);
        let cell = &mut app.patterns[0].lanes[7][60];
        cell.active = true;
        cell.midi = 126;
        cell.lock = SoundLock::default();
        let label = format!(
            "{}{}",
            midi_label(cell.midi),
            inspector_ui::step_marker(cell)
        );
        let _ = frame(&ctx, &mut app, 330.0, vec![]);
        app.cursor.select(7, 60, SubColumn::Note, false);
        app.cursor.moved_this_frame = true; // Keyboard navigation requests reveal; pointer selection does not.
        let mut output = frame(&ctx, &mut app, 330.0, vec![]);
        for _ in 0..30 {
            output = frame(&ctx, &mut app, 330.0, vec![]);
        }
        let header = bounds(&output, "8 KICK");
        let note = bounds(&output, &label);
        assert!(header.bottom() < note.top());
        assert!(
            (header.left() - note.left()).abs() < 10.0,
            "Selected lane header and note must share the horizontal offset"
        );
        assert_eq!((app.cursor.lane, app.cursor.row), (7, 60));
    }

    #[test]
    fn indicator_summary_opens_on_touch_and_describes_the_selected_step() {
        let ctx = egui::Context::default();
        let mut app = app(&ctx);
        let c = &mut app.patterns[0].lanes[0][0];
        c.active = true;
        c.probability = 65;
        c.fill = leviathan_core::FillCondition::WhenFill;
        c.retrig = 3;
        c.micro_offset = -4;
        c.mix.pan = Some(-0.25);
        let before = *c;
        let render = |app: &mut LeviathanApp, events| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(420., 760.),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default()
                        .show(ctx, |ui| app.draw_tracker_grid(ui, 0, true, None));
                },
            )
        };
        let _ = render(&mut app, vec![]);
        let output = render(&mut app, vec![]);
        let pos = output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text().starts_with("Lane 1 · Row 00") => {
                    assert!(t.galley.text().contains("65% chance"));
                    assert!(t.galley.text().contains("3 hits"));
                    assert!(t.galley.text().contains("4 ticks early"));
                    assert!(t.galley.text().contains("Fill only"));
                    assert!(t.visual_bounding_rect().right() <= 420.);
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            })
            .expect("current step summary");
        for pressed in [true, false] {
            let _ = render(
                &mut app,
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ],
            );
        }
        let _ = render(&mut app, vec![]);
        let output = render(&mut app, vec![]);
        assert!(!visible_text(&output, "Indicator key").is_empty());
        assert!(!visible_text(&output, "Pan · 25% left").is_empty());
        assert_eq!(app.patterns[0].lanes[0][0], before);
    }

    #[test]
    fn inactive_rows_do_not_take_the_cursor_in_either_layout() {
        for (width, portrait) in [(610.0, false), (420.0, true)] {
            let ctx = egui::Context::default();
            let mut app = app(&ctx);
            app.patterns[0].length = 1;
            for (row, midi) in [(0, 125), (1, 126)] {
                let cell = &mut app.patterns[0].lanes[0][row];
                cell.active = true;
                cell.midi = midi;
                cell.lock = SoundLock::default();
            }
            app.cursor.select(2, 0, SubColumn::Note, false);
            let _ = frame_layout(&ctx, &mut app, width, portrait, vec![]);
            let mut output = frame_layout(&ctx, &mut app, width, portrait, vec![]);
            for (midi, expected_lane) in [(126, 2), (125, 0)] {
                let label = format!("{} ", midi_label(midi));
                let pos = bounds(&output, &label).center();
                let pointer = |pressed| Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                };
                let _ = frame_layout(
                    &ctx, &mut app, width, portrait,
                    vec![Event::PointerMoved(pos), pointer(true)],
                );
                output = frame_layout(&ctx, &mut app, width, portrait, vec![pointer(false)]);
                assert_eq!((app.cursor.lane, app.cursor.row), (expected_lane, 0));
            }
            assert!(tracker_focus::owns_keyboard(&ctx));
        }
    }
}
