// SPDX-License-Identifier: BSD-3-Clause
//! Score view. Only scheduled inputs are drawn, never inferred process output.
mod clips;
use super::Bank;
use crate::{chain_edit::Edit, session_ui::ArrangementAction as Action};
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Rect, Stroke};
use leviathan_core::{
    control::{ControlOp, ControlSource, ControlTarget},
    Pattern, PatternChain, SongStatus, MAX_CHAIN_ENTRIES, NUM_LANES,
};
use leviathan_dsp::{
    patchbay::{PatchDest, PatchGraph, PatchNodeDef, PatchSource},
    LanePatch,
};

pub(crate) struct Sources<'a> {
    pub patches: &'a [LanePatch; NUM_LANES],
    pub graph: &'a PatchGraph,
    pub gestures: &'a crate::gestures::Bank,
}
#[derive(Default)]
pub(crate) struct State {
    pub selected: usize,
    through: usize,
    zoom: u8,
    node: u16,
    drag: Option<usize>,
    cursor: clips::Cursor,
}
const GOLD: Color32 = Color32::from_rgb(255, 193, 92);
const AQUA: Color32 = Color32::from_rgb(83, 220, 202);
const PINK: Color32 = Color32::from_rgb(244, 126, 158);
const GUTTER: f32 = 78.;
const HEADER: f32 = 40.;
const ROW: f32 = 13.;
const SCENE: f32 = HEADER + ROW * NUM_LANES as f32;
const TAKE: f32 = SCENE + 26.;
const PROCESS: f32 = TAKE + 24.;

struct Scale(Vec<f64>);
impl Scale {
    fn new(patterns: &[Pattern], chain: &PatternChain, bpm: f64) -> Self {
        let mut edges = vec![0.];
        for (i, &id) in chain.as_slice().iter().enumerate() {
            let passes = chain.entry_overrides(i).unwrap_or_default().repeats;
            let seconds = patterns[id as usize].duration_beats() * f64::from(passes) * 60. / bpm;
            edges.push(edges[i] + seconds);
        }
        Self(edges)
    }
    fn total(&self) -> f64 {
        *self.0.last().unwrap()
    }
    fn hit(&self, fraction: f32) -> usize {
        self.0
            .partition_point(|&t| t <= self.total() * f64::from(fraction))
            .saturating_sub(1)
            .min(self.0.len() - 2)
    }
    fn at(&self, i: usize, phase: f32) -> f64 {
        self.0[i] + (self.0[i + 1] - self.0[i]) * f64::from(phase.clamp(0., 1.))
    }
}
fn clock(t: f64) -> String {
    let ds = (t * 10.).round() as u64;
    format!("{}:{:02}.{}", ds / 600, ds / 10 % 60, ds % 10)
}
fn input_value(p: &Pattern, row: usize, source: PatchSource) -> Option<f32> {
    let a = &p.automation[row];
    match source {
        PatchSource::AutomationFeedback => Some(a.feedback),
        PatchSource::AutomationZ => Some(a.z),
        PatchSource::AutomationRoll => Some((a.roll + 1.) * 0.5),
        _ => None,
    }
}
fn control_event(p: &Pattern, patterns: &[Pattern], node: u16, row: usize) -> bool {
    p.controls.lanes.iter().any(|l| {
        l.enabled
            && matches!(l.target,ControlTarget::Patch{node:id,..} if id==node)
            && match l.source {
                ControlSource::Rows => true,
                ControlSource::Notes(n) => p.lanes[n as usize][row].active,
            }
            && l.event_at(patterns, row).op != ControlOp::Empty
    })
}
// Keep sharp transitions at the swung row boundaries, even in the overview.
fn draw_input(
    painter: &egui::Painter,
    p: &Pattern,
    source: PatchSource,
    left: f32,
    width: f32,
    bottom: f32,
) {
    let mut points = Vec::with_capacity(p.length * 2);
    for row in 0..p.length {
        let Some(value) = input_value(p, row, source) else {
            return;
        };
        let y = bottom - 20. * value.clamp(0., 1.);
        points.push(pos2(left + width * p.row_fraction(row), y));
        points.push(pos2(left + width * p.row_fraction(row + 1), y));
    }
    painter.add(egui::Shape::line(
        points,
        Stroke::new(1.3_f32, color(source)),
    ));
}

fn inputs(graph: &PatchGraph, node: &PatchNodeDef) -> Vec<(PatchSource, u8)> {
    graph.cables[..graph.cable_count as usize]
        .iter()
        .filter_map(|c| match c.dest {
            PatchDest::NodeIn { node_id, port }
                if node_id == node.id
                    && matches!(
                        c.source,
                        PatchSource::AutomationFeedback
                            | PatchSource::AutomationZ
                            | PatchSource::AutomationRoll
                    ) =>
            {
                Some((c.source, port))
            }
            _ => None,
        })
        .collect()
}
impl State {
    pub(crate) fn focus_entry(&mut self, entry: usize) {
        self.selected = entry;
        self.through = entry;
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw(
        &mut self,
        ui: &mut egui::Ui,
        patterns: &[Pattern],
        chain: &PatternChain,
        status: SongStatus,
        editable: bool,
        bpm: f64,
        phase: f32,
        scenes: &Bank,
        sources: Sources<'_>,
    ) -> Option<Action> {
        let entries = chain.as_slice();
        if entries.is_empty() {
            *self = Self::default();
            return None;
        }
        let last = entries.len() - 1;
        self.selected = self.selected.min(last);
        self.through = self.through.clamp(self.selected, last);
        let scale = Scale::new(patterns, chain, bpm);
        let mut action = None;
        let i = self.selected;
        let id = entries[i] as usize;
        let current = status
            .chain_entry
            .filter(|&n| n <= last)
            .map(|n| scale.at(n, phase));
        ui.horizontal_wrapped(|ui| {
            ui.strong(format!(
                "{} / {}",
                current.map(clock).unwrap_or_else(|| "—".into()),
                clock(scale.total())
            ));
            if ui.button("Fit").clicked() {
                self.zoom = 0;
            }
            if ui.button("−").clicked() {
                self.zoom = self.zoom.saturating_sub(1);
            }
            ui.label(format!("{}×", 1 << self.zoom));
            if ui.button("+").clicked() {
                self.zoom = (self.zoom + 1).min(6);
            }
            if let Some((a, b)) = status.section {
                if ui
                    .button(format!("Release loop {}–{}", a + 1, b + 1))
                    .clicked()
                {
                    action = Some(Action::ReleaseSection);
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("#{}  P{id:02X}  {}", i + 1, clock(scale.0[i])));
            ui.add_enabled_ui(editable, |ui| {
                if ui.button("Play from here").clicked() {
                    action = Some(Action::Audition(i, None));
                }
                let mut through = self.through + 1;
                ui.add(
                    egui::DragValue::new(&mut through)
                        .range(i + 1..=last + 1)
                        .prefix("Through #"),
                );
                self.through = through - 1;
                if ui.button("Loop").clicked() {
                    action = Some(Action::Audition(i, Some(self.through)));
                }
            });
            if ui
                .add_enabled(
                    editable && last + 1 < MAX_CHAIN_ENTRIES,
                    egui::Button::new("Duplicate"),
                )
                .on_hover_text("Add a linked entry and select it. Make unique lets you edit the copy separately.")
                .clicked()
            {
                action = Some(Action::EditChain(Edit::Duplicate(i)));
            }
            if ui
                .add_enabled(editable, egui::Button::new("Remove"))
                .clicked()
            {
                action = Some(Action::EditChain(Edit::Remove(i)));
            }
            if ui
                .button("Edit controls")
                .on_hover_text("Open control lanes for this shared pattern")
                .clicked()
            {
                action = Some(Action::Controls(id));
            }
        });
        let graph = sources.graph;
        let nodes = &graph.nodes[..graph.node_count as usize];
        let active = || nodes.iter().filter(|n| graph.enabled && !n.bypassed);
        let title = |n: &PatchNodeDef| format!("#{} {} · {:?}", n.id, n.module.title(), n.run_mode);
        if let Some(first) = active().next() {
            if !active().any(|n| n.id == self.node) {
                self.node = first.id;
            }
            egui::ComboBox::from_label("Process")
                .selected_text(title(active().find(|n| n.id == self.node).unwrap()))
                .show_ui(ui, |ui| {
                    for n in active() {
                        ui.selectable_value(&mut self.node, n.id, title(n));
                    }
                });
        }
        let node = active().find(|n| n.id == self.node);
        let routes = node.map(|n| inputs(graph, n)).unwrap_or_default();
        if let Some(n) = node {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(Color32::WHITE, "• Control events");
                for &(source, port) in &routes {
                    let name = n
                        .module
                        .input_ports()
                        .get(port as usize)
                        .map_or("Input", |(name, _)| *name);
                    ui.colored_label(color(source), format!("{} → {name}", source_name(source)));
                }
            });
        }
        let instrument = node.and_then(clips::instrument);
        let height = PROCESS
            + if instrument.is_some() {
                56.
            } else if node.is_some() {
                32.
            } else {
                0.
            };
        let width = (ui.available_width() - GUTTER).max(100.) * (1 << self.zoom) as f32;
        egui::ScrollArea::horizontal()
            .id_salt("song_score")
            .show(ui, |ui| {
                let (rect, response) = ui.allocate_exact_size(
                    vec2(width + GUTTER, height),
                    egui::Sense::click_and_drag(),
                );
                let gutter = rect.left().max(ui.clip_rect().left());
                let left = rect.left() + GUTTER;
                let y = rect.top();
                let x = |t: f64| left + width * (t / scale.total()) as f32;
                let hit = |pos: egui::Pos2| scale.hit((pos.x - left) / width);
                let painter = ui.painter_at(rect);
                let ink = Color32::from_gray(206);
                let font = FontId::monospace(10.);
                let line = |a, b, c| {
                    painter.line_segment([a, b], Stroke::new(1_f32, c));
                };
                let area = |l, r, t, b| Rect::from_min_max(pos2(l, y + t), pos2(r, y + b));
                painter.rect_filled(rect, 0., Color32::from_rgb(16, 21, 28));
                let step = [
                    0.1, 0.2, 0.5, 1., 2., 5., 10., 15., 30., 60., 120., 300., 600., 1800., 3600.,
                ]
                .into_iter()
                .find(|&s| s * f64::from(width) >= scale.total() * 62.)
                .unwrap_or(7200.);
                for n in 0..=(scale.total() / step) as usize {
                    let t = n as f64 * step;
                    let px = x(t);
                    painter.text(pos2(px, y), Align2::LEFT_TOP, clock(t), font.clone(), ink);
                    line(pos2(px, y + 13.), pos2(px, y + 17.), ink);
                }
                for (j, &pid) in entries.iter().enumerate() {
                    let l = x(scale.0[j]);
                    let r = x(scale.0[j + 1]);
                    if r < gutter + GUTTER || l > ui.clip_rect().right() {
                        continue;
                    }
                    let p = &patterns[pid as usize];
                    let o = chain.entry_overrides(j).unwrap();
                    let w = r - l;
                    let block = area(l, r, 17., height);
                    if (i..=self.through).contains(&j) {
                        painter.rect_filled(block, 0., Color32::from_rgb(54, 47, 40));
                    }
                    let tint =
                        [AQUA, GOLD, PINK, Color32::from_rgb(143, 157, 250)][pid as usize % 4];
                    painter.rect_filled(area(l, r, 17., HEADER), 0., tint.gamma_multiply(0.35));
                    // Mark other uses without adding them to the audition range.
                    if j != i && pid == entries[i] {
                        painter.rect_filled(area(l, r, 17., 20.), 0., GOLD);
                    }
                    let clip = painter.with_clip_rect(block);
                    clip.text(
                        pos2(l + 2., y + 27.),
                        Align2::LEFT_CENTER,
                        if w >= 40. && o.repeats > 1 {
                            format!("{pid:02X} ×{}", o.repeats)
                        } else {
                            format!("{pid:02X}")
                        },
                        font.clone(),
                        Color32::WHITE,
                    );
                    for lane in 0..NUM_LANES {
                        let top = HEADER + lane as f32 * ROW;
                        if o.mute_mask & (1 << lane) != 0 {
                            painter.rect_filled(
                                area(l, r, top, top + ROW - 1.),
                                0.,
                                Color32::from_rgb(96, 42, 57),
                            );
                        } else if lane % 2 == 1 {
                            painter.rect_filled(
                                area(l, r, top, top + ROW),
                                0.,
                                Color32::from_white_alpha(8),
                            );
                        }
                    }
                    if let Some(scene) = o
                        .scene
                        .checked_sub(1)
                        .and_then(|s| scenes.0.get(s as usize))
                    {
                        for (curve, c) in scene.lanes.iter().zip([AQUA, PINK]) {
                            if curve.parameter == 0 {
                                continue;
                            }
                            let pts = (0..=32)
                                .map(|k| {
                                    let t = k as f32 / 32.;
                                    pos2(l + w * t, y + TAKE - 2. - 21. * curve.sample(t))
                                })
                                .collect();
                            clip.add(egui::Shape::line(pts, Stroke::new(1.4_f32, c)));
                        }
                        clip.text(
                            pos2(l + 2., y + SCENE),
                            Align2::LEFT_TOP,
                            scenes.label(o.scene),
                            font.clone(),
                            ink,
                        );
                    }
                    if let Some(c) = instrument.and_then(|kind| o.processes.get(kind, self.node)) {
                        clips::paint(&clip, area(l, r, PROCESS + 32., height), c);
                    }
                    let pass = w / f32::from(o.repeats);
                    for k in 0..o.repeats {
                        let a = l + pass * f32::from(k);
                        if k > 0 {
                            line(
                                pos2(a, y + HEADER - 4.),
                                pos2(a, y + height),
                                Color32::from_white_alpha(35),
                            );
                        }
                        if o.fills(k + 1) {
                            painter.rect_filled(area(a, a + pass, HEADER - 3., HEADER), 0., GOLD);
                        }
                        if a + pass < gutter + GUTTER || a > ui.clip_rect().right() {
                            continue;
                        }
                        for source in [
                            PatchSource::AutomationFeedback,
                            PatchSource::AutomationZ,
                            PatchSource::AutomationRoll,
                        ] {
                            if routes.iter().any(|&(s, _)| s == source) {
                                draw_input(&clip, p, source, a, pass, y + PROCESS + 30.);
                            }
                        }
                        let mut previous = [f32::NEG_INFINITY; NUM_LANES];
                        let mut marker = f32::NEG_INFINITY;
                        for row in 0..p.length {
                            let px = a + pass * p.row_fraction(row);
                            for lane in 0..NUM_LANES {
                                if p.lanes[lane][row].active && px - previous[lane] >= 1. {
                                    previous[lane] = px;
                                    let top = y + HEADER + lane as f32 * ROW;
                                    line(
                                        pos2(px, top + 2.),
                                        pos2(px, top + ROW - 3.),
                                        if o.mute_mask & (1 << lane) != 0 {
                                            PINK
                                        } else {
                                            AQUA
                                        },
                                    );
                                }
                            }
                            if let Some(n) = node {
                                if px - marker >= 1. && control_event(p, patterns, n.id, row) {
                                    marker = px;
                                    painter.circle_filled(
                                        pos2(px, y + PROCESS + 4.),
                                        1.8,
                                        Color32::WHITE,
                                    );
                                }
                            }
                        }
                        if let Some(track) = o
                            .gestures
                            .checked_sub(1)
                            .and_then(|n| sources.gestures.get(n as usize))
                        {
                            let mut prev = None;
                            for point in track
                                .iter()
                                .step_by((track.len() / pass.max(1.) as usize).max(1))
                            {
                                let px = a + pass * (point.at as f32 / 1e9);
                                let pt = pos2(px, y + PROCESS - 3. - 17. * point.state.morph);
                                if let Some((before, state)) = prev {
                                    line(before, pos2(px, before.y), AQUA);
                                    line(pos2(px, before.y), pt, AQUA);
                                    if state != (point.state.fill, point.state.muted) {
                                        line(pos2(px, y + TAKE), pos2(px, y + TAKE + 5.), GOLD);
                                    }
                                }
                                prev = Some((pt, (point.state.fill, point.state.muted)));
                            }
                            if let Some((pt, _)) = prev {
                                line(pt, pos2(a + pass, pt.y), AQUA);
                            }
                        }
                    }
                    line(
                        pos2(l, y + 17.),
                        pos2(l, y + height),
                        Color32::from_black_alpha(160),
                    );
                }
                for t in [HEADER, SCENE, TAKE, PROCESS] {
                    line(
                        pos2(left, y + t),
                        pos2(rect.right(), y + t),
                        Color32::from_white_alpha(42),
                    );
                }
                painter.rect_stroke(
                    area(x(scale.0[i]), x(scale.0[self.through + 1]), 17., height),
                    0.,
                    Stroke::new(1.5_f32, GOLD),
                    egui::StrokeKind::Inside,
                );
                let repeats = chain.entry_overrides(i).unwrap().repeats as usize;
                let mark = (self.cursor.pass.min(repeats - 1) as f32
                    + patterns[id].row_fraction(self.cursor.row.min(patterns[id].length - 1)))
                    / repeats as f32;
                let mx = x(scale.at(i, mark));
                painter.circle_filled(pos2(mx, y + 14.), 3., GOLD);
                if let Some(t) = current {
                    line(pos2(x(t), y + 12.), pos2(x(t), y + height), Color32::WHITE);
                }
                painter.rect_filled(
                    area(gutter, gutter + GUTTER, 0., height),
                    0.,
                    Color32::from_rgb(27, 34, 43),
                );
                let label = |t, s: &str| {
                    painter.text(
                        pos2(gutter + 3., y + t),
                        Align2::LEFT_TOP,
                        s,
                        font.clone(),
                        ink,
                    );
                };
                label(20., "Pattern");
                for (lane, patch) in sources.patches.iter().enumerate() {
                    label(
                        HEADER + lane as f32 * ROW,
                        &format!("L{} {:.9}", lane + 1, patch.machine.short_name()),
                    );
                }
                label(SCENE + 5., "Scene");
                label(TAKE + 4., "Gestures");
                if node.is_some() {
                    label(PROCESS + 7., "Inputs");
                    if instrument.is_some() {
                        label(PROCESS + 37., "Clip");
                    }
                }
                if editable && response.drag_started() {
                    self.drag = ui
                        .input(|input| input.pointer.press_origin())
                        .filter(|pos| pos.x >= gutter + GUTTER && pos.y >= y + 17.)
                        .map(hit);
                }
                if let Some(pos) = response
                    .interact_pointer_pos()
                    .filter(|p| p.x >= gutter + GUTTER && rect.contains(*p))
                {
                    let j = hit(pos);
                    if response.clicked() {
                        if ui.input(|input| input.modifiers.shift) {
                            self.through = i.max(j);
                            self.selected = i.min(j);
                        } else {
                            self.selected = j;
                            self.through = j;
                            self.cursor.pass = 0;
                            self.cursor.row = 0;
                            if pos.y < y + 17. {
                                let phase =
                                    (pos.x - x(scale.0[j])) / (x(scale.0[j + 1]) - x(scale.0[j]));
                                self.cursor.pick(
                                    &patterns[entries[j] as usize],
                                    chain.entry_overrides(j).unwrap().repeats,
                                    f64::from(phase),
                                );
                            }
                            if editable && (HEADER..SCENE).contains(&(pos.y - y)) {
                                let mut o = chain.entry_overrides(j).unwrap();
                                o.mute_mask ^= 1 << (((pos.y - y - HEADER) / ROW) as usize);
                                action = Some(Action::SetEntryOverrides(j, o));
                            }
                        }
                    }
                    if editable && self.drag.is_some() {
                        painter.rect_stroke(
                            area(x(scale.0[j]), x(scale.0[j + 1]), 17., height),
                            0.,
                            Stroke::new(2_f32, AQUA),
                            egui::StrokeKind::Inside,
                        );
                        if let Some(from) = self
                            .drag
                            .filter(|&from| from != j && response.drag_stopped())
                        {
                            action = Some(Action::EditChain(Edit::Move { from, to: j }));
                            self.selected = j;
                            self.through = j;
                        }
                    }
                }
                if !response.dragged() {
                    self.drag = None;
                }
                response.on_hover_ui_at_pointer(|ui| {
                    if let Some(pos) = ui
                        .input(|input| input.pointer.hover_pos())
                        .filter(|p| p.x >= gutter + GUTTER)
                    {
                        let j = hit(pos);
                        let o = chain.entry_overrides(j).unwrap();
                        ui.label(format!(
                            "#{}  P{:02X} ×{}  {}–{}  {}",
                            j + 1,
                            entries[j],
                            o.repeats,
                            clock(scale.0[j]),
                            clock(scale.0[j + 1]),
                            scenes.label(o.scene)
                        ));
                        if let Some(c) =
                            instrument.and_then(|kind| o.processes.get(kind, self.node))
                        {
                            ui.label(format!("{:?} · seed {}", c.mode, c.seed));
                            if c.sweep != leviathan_core::process::Sweep::Off
                                && matches!(
                                    c.mode,
                                    leviathan_core::process::Mode::Start
                                        | leviathan_core::process::Mode::Resume
                                )
                            {
                                ui.label(format!("{:?} {}% → {}%", c.sweep, c.from, c.to));
                            }
                        }
                    }
                });
            });
        ui.small(
            "Ruler sets mark · Drag block to move · Shift-click for range · Click lane to mute",
        );
        let origin = self.selected;
        if let Some(change) = self
            .cursor
            .draw(ui, &mut self.selected, patterns, chain, editable)
        {
            action = Some(change);
        }
        if origin != self.selected {
            self.through = self.selected;
        }
        if let Some(kind) = instrument {
            if let Some(change) = ui
                .add_enabled_ui(editable, |ui| clips::editor(ui, chain, self, kind))
                .inner
            {
                action = Some(change);
            }
        }
        let o = chain.entry_overrides(self.selected).unwrap();
        if let Some(track) = o
            .gestures
            .checked_sub(1)
            .and_then(|n| sources.gestures.get(n as usize))
        {
            ui.collapsing(format!("Gestures ({})", track.len()), |ui| {
                egui::ScrollArea::vertical().max_height(110.).show_rows(
                    ui,
                    14.,
                    track.len(),
                    |ui, range| {
                        for pt in &track[range] {
                            let s = pt.state;
                            ui.monospace(format!(
                                "{:5.1}%  {:?}  morph {:.2}  mute {:02X} {}",
                                pt.at as f32 / 1e7,
                                s.pair,
                                s.morph,
                                s.muted,
                                if s.fill { "FILL" } else { "" }
                            ));
                        }
                    },
                );
            });
        }
        action
    }
}
fn source_name(s: PatchSource) -> &'static str {
    match s {
        PatchSource::AutomationFeedback => "Feedback",
        PatchSource::AutomationZ => "Z",
        _ => "Roll",
    }
}
fn color(s: PatchSource) -> Color32 {
    match s {
        PatchSource::AutomationFeedback => AQUA,
        PatchSource::AutomationZ => GOLD,
        _ => PINK,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use leviathan_core::{ChainOverrides, PlaybackRate};
    #[test]
    fn scale_tracks_rate_repeats_swing_and_exact_boundaries() {
        let mut patterns = vec![Pattern::default(); 2];
        patterns[0].length = 4;
        patterns[0].swing = 0.6;
        patterns[1].length = 12;
        patterns[1].rate = PlaybackRate::TwoX;
        let mut chain = PatternChain::default();
        chain.push(0);
        chain.push_with_overrides(
            1,
            ChainOverrides {
                repeats: 2,
                ..Default::default()
            },
        );
        let scale = Scale::new(&patterns, &chain, 120.);
        assert_eq!(scale.0, vec![0., 0.5, 2.]);
        assert_eq!(scale.at(1, 0.5), 1.25);
        assert_eq!(scale.hit(0.249), 0);
        assert_eq!(scale.hit(0.25), 1);
        assert_eq!(scale.hit(1.), 1);
        assert!(patterns[0].row_fraction(1) > 0.25);
        assert_eq!(patterns[0].row_fraction(4), 1.);
    }
    #[test]
    fn process_score_filters_node_and_note_sources() {
        let mut patterns = vec![Pattern::default()];
        let lane = &mut patterns[0].controls.lanes[0];
        lane.enabled = true;
        lane.target = ControlTarget::Patch {
            node: 3,
            parameter: 1,
        };
        lane.cells[0].op = ControlOp::Set;
        lane.source = ControlSource::Notes(2);
        assert!(!control_event(&patterns[0], &patterns, 3, 0));
        patterns[0].lanes[2][0].active = true;
        assert!(control_event(&patterns[0], &patterns, 3, 0));
        assert!(!control_event(&patterns[0], &patterns, 4, 0));
        let mut g = Box::new(PatchGraph::default());
        g.nodes[0].id = 3;
        g.cables[0].source = PatchSource::AutomationFeedback;
        g.cables[0].dest = PatchDest::NodeIn {
            node_id: 3,
            port: 2,
        };
        g.cable_count = 1;
        assert_eq!(
            inputs(&g, &g.nodes[0]),
            vec![(PatchSource::AutomationFeedback, 2)]
        );
        g.nodes[0].id = 4;
        assert!(inputs(&g, &g.nodes[0]).is_empty());
    }
}
