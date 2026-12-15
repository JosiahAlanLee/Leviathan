//! Edit just the selected JSON values so rig, clip and material metadata
//! outside the geometry editor survive a round trip.
use super::*;
use egui::{pos2, vec2, Color32, Pos2, Rect, Stroke, Ui};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Lathe,
    Sweep,
    Loft,
}
impl Kind {
    fn of(s: &Value) -> Self {
        if s["lathe"].is_object() {
            Self::Lathe
        } else if s["sweep"].is_object() {
            Self::Sweep
        } else {
            Self::Loft
        }
    }
    fn shape(self) -> Value {
        match self {
            Self::Lathe => json!({"lathe":{"origin":[0,0,0],"axis":[0,0,1],"segments":32,
                "stations":[[-1.6,0.68],[-1.45,0.76],[-1.18,0.55],[-0.35,1.1],[0.3,1.03],[1.12,0.39],[1.48,0.6],[1.6,0.62]]}}),
            Self::Sweep => json!({"sweep":{"up":[1,0,0],"profile":{"circle":0.21,"segments":16},
                "path":[[0,-0.85,-1.5],[0,-0.35,-0.9],[0.28,0.55,-0.45],[0.36,0.8,0.15],[0,0.38,0.9],[0,-0.8,1.5]]}}),
            Self::Loft => {
                let sections:Vec<_>=[(-1.5,0.65,0.),(-0.9,1.55,-0.3),(0.3,1.25,0.36),(1.5,0.55,0.)].into_iter().map(|(z,w,y)|json!({
                    "origin":[0,y,z],"normal":[0,0,1],"up":[1,0,0],"profile":{"beveled_rect":[w,0.7,0.1]}
                })).collect();
                json!({"loft":{"sections":sections}})
            }
        }
    }
    pub(super) fn add(self, doc: &mut Value) -> usize {
        let mut n = doc["parts"].as_array().unwrap().len() + 1;
        let name = loop {
            let name = format!("{self:?}_{n}");
            if ["materials", "parts"].iter().all(|&key| {
                doc[key]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|v| v["name"] != name)
            }) {
                break name;
            }
            n += 1;
        };
        let color = if n % 2 == 0 {
            [0.08, 0.6, 0.64, 1.]
        } else {
            [0.92, 0.37, 0.1, 1.]
        };
        doc["materials"]
            .as_array_mut()
            .unwrap()
            .push(json!({"name":name,"base_color":color,"metallic":0.35,"roughness":0.34}));
        let mut part = json!({"name":name,"material":name,"shapes":[self.shape()]});
        if let Some(root) = doc["rig"]["joints"][0]["name"].as_str() {
            part["attachment"] = json!(root);
        }
        let parts = doc["parts"].as_array_mut().unwrap();
        parts.push(part);
        parts.len() - 1
    }
    fn points(self, s: &mut Value) -> &mut Vec<Value> {
        match self {
            Self::Lathe => &mut s["lathe"]["stations"],
            Self::Sweep => &mut s["sweep"]["path"],
            Self::Loft => &mut s["loft"]["sections"],
        }
        .as_array_mut()
        .unwrap()
    }
    fn coords(self, p: &Value) -> &Value {
        if self == Self::Loft {
            &p["origin"]
        } else {
            p
        }
    }
    fn coords_mut(self, p: &mut Value) -> &mut Value {
        if self == Self::Loft {
            &mut p["origin"]
        } else {
            p
        }
    }
    fn limit(self) -> usize {
        if self == Self::Loft {
            128
        } else {
            256
        }
    }
    fn insert(self, points: &mut Vec<Value>, i: usize) -> usize {
        let k = (i + 1).min(points.len() - 1);
        let mut next = points[k - 1].clone();
        for (n, a) in self
            .coords_mut(&mut next)
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .enumerate()
        {
            *a = json!((number(a) + number(&self.coords(&points[k])[n])) * 0.5);
        }
        points.insert(k, next);
        k
    }
}

fn number(v: &Value) -> f64 {
    v.as_f64().unwrap_or_default()
}
fn drag(ui: &mut Ui, label: &str, v: &mut Value) -> bool {
    let mut x = number(v);
    if ui
        .add(
            egui::DragValue::new(&mut x)
                .speed(0.01)
                .max_decimals(4)
                .prefix(label),
        )
        .changed()
    {
        *v = json!(x);
        return true;
    }
    false
}
fn vector(ui: &mut Ui, v: &mut Value, labels: &[&str]) -> bool {
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        for (i, label) in labels.iter().enumerate() {
            changed |= drag(ui, label, &mut v[i]);
        }
    });
    changed
}
fn count(ui: &mut Ui, value: &mut Value, range: std::ops::RangeInclusive<u64>) -> bool {
    if let Some(key) = value.as_str() {
        ui.small(format!("Segments from detail.game.{key}"));
        return false;
    }
    let Some(mut n) = value.as_u64() else {
        return false;
    };
    if ui
        .add(
            egui::DragValue::new(&mut n)
                .range(range)
                .prefix("Segments "),
        )
        .changed()
    {
        *value = json!(n);
        return true;
    }
    false
}
fn profile(ui: &mut Ui, profile: &mut Value) -> bool {
    let mut changed = false;
    for key in ["circle", "ellipse", "rect", "beveled_rect", "rounded_rect"] {
        if profile[key].is_null() {
            continue;
        }
        let v = &mut profile[key];
        let labels: &[&str] = match key {
            "circle" => {
                changed |= drag(ui, "Radius ", v);
                continue;
            }
            "ellipse" => &["Rx ", "Ry "],
            "rect" => &["Width ", "Height "],
            "beveled_rect" => &["Width ", "Height ", "Bevel "],
            _ => &["Width ", "Height ", "Radius "],
        };
        changed |= vector(ui, v, labels);
    }
    if let Some(n) = profile.get_mut("segments") {
        changed |= count(ui, n, 3..=96);
    }
    if let Some(n) = profile.get_mut("corner_segments") {
        changed |= count(ui, n, 2..=32);
    }
    changed
}

// Freeze the scale at pointer-down. Otherwise dragging an extreme point
// continually moves the coordinate system out from under the pointer.
#[derive(Clone, Copy)]
struct Bounds {
    lo: [f64; 2],
    span: [f64; 2],
}
impl Bounds {
    fn fit(points: &[[f64; 2]], lathe: bool) -> Self {
        let mut lo = points[0];
        let mut hi = lo;
        for p in points {
            for i in 0..2 {
                lo[i] = lo[i].min(p[i]);
                hi[i] = hi[i].max(p[i]);
            }
        }
        if lathe {
            lo[0] = 0.;
        }
        let mut span = [0.; 2];
        for i in 0..2 {
            let pad = (hi[i] - lo[i]).max(0.5) * 0.18;
            lo[i] -= pad;
            span[i] = hi[i] - lo[i] + pad;
        }
        Self { lo, span }
    }
    fn screen(self, p: [f64; 2], r: Rect) -> Pos2 {
        pos2(
            r.left() + r.width() * ((p[0] - self.lo[0]) / self.span[0]) as f32,
            r.bottom() - r.height() * ((p[1] - self.lo[1]) / self.span[1]) as f32,
        )
    }
    fn point(self, p: Pos2, r: Rect) -> [f64; 2] {
        [
            self.lo[0] + self.span[0] * f64::from((p.x - r.left()) / r.width()),
            self.lo[1] + self.span[1] * f64::from((r.bottom() - p.y) / r.height()),
        ]
    }
}

#[derive(Default)]
pub(super) struct Selection {
    pub(super) part: usize,
    shape: usize,
    point: usize,
    plane: usize,
    dragging: Option<Bounds>,
}
impl Selection {
    pub(super) fn select(&mut self, part: usize) {
        *self = Self {
            part,
            ..Default::default()
        };
    }
    fn plot(&mut self, ui: &mut Ui, k: Kind, pts: &mut [Value]) -> bool {
        let lathe = k == Kind::Lathe;
        let axes = if lathe {
            [1, 0]
        } else {
            [[1, 2], [0, 2], [0, 1]][self.plane]
        };
        let coords: Vec<_> = pts
            .iter()
            .map(|p| axes.map(|i| number(&k.coords(p)[i])))
            .collect();
        let bounds = self.dragging.unwrap_or_else(|| Bounds::fit(&coords, lathe));
        let (rect, response) = ui.allocate_exact_size(
            vec2(ui.available_width(), 180.),
            egui::Sense::click_and_drag(),
        );
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 5., Color32::from_rgb(13, 22, 30));
        let r = rect.shrink(6.);
        let grid = Stroke::new(1_f32, Color32::from_rgb(34, 50, 61));
        for n in 1..8 {
            let f = n as f32 / 8.;
            painter.vline(r.left() + f * r.width(), r.y_range(), grid);
            painter.hline(r.x_range(), r.top() + f * r.height(), grid);
        }
        let dots: Vec<_> = coords.iter().map(|p| bounds.screen(*p, r)).collect();
        let accent = Color32::from_rgb(83, 215, 197);
        if lathe {
            painter.vline(
                bounds.screen([0., 0.], r).x,
                r.y_range(),
                Stroke::new(1_f32, Color32::GRAY),
            );
        }
        for pair in dots.windows(2) {
            painter.line_segment([pair[0], pair[1]], Stroke::new(2_f32, accent));
        }
        for (i, &p) in dots.iter().enumerate() {
            painter.circle_filled(
                p,
                if i == self.point { 6. } else { 3.6 },
                if i == self.point {
                    Color32::from_rgb(255, 180, 70)
                } else {
                    accent
                },
            );
        }
        if response.clicked() || response.drag_started() {
            if let Some(p) = ui
                .input(|i| i.pointer.press_origin())
                .or_else(|| response.interact_pointer_pos())
            {
                if let Some((i, _)) = dots
                    .iter()
                    .enumerate()
                    .min_by(|a, b| a.1.distance(p).total_cmp(&b.1.distance(p)))
                {
                    self.point = i;
                    if response.drag_started() {
                        self.dragging = Some(bounds);
                    }
                }
            }
        }
        let mut changed = false;
        if self.dragging.is_some() && response.dragged() {
            if let Some(p) = response.interact_pointer_pos() {
                let mut value = bounds.point(r.clamp(p), r);
                if lathe {
                    value[0] = value[0].max(0.001);
                    if self.point > 0 {
                        value[1] = value[1].max(coords[self.point - 1][1] + 0.001);
                    }
                    if self.point + 1 < coords.len() {
                        value[1] = value[1].min(coords[self.point + 1][1] - 0.001);
                    }
                }
                for i in 0..2 {
                    k.coords_mut(&mut pts[self.point])[axes[i]] = json!(value[i]);
                }
                changed = true;
            }
        }
        if !ui.input(|i| i.pointer.primary_down()) {
            self.dragging = None;
        }
        changed
    }

    fn shape_ui(&mut self, ui: &mut Ui, s: &mut Value) -> bool {
        let k = Kind::of(s);
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            ui.strong(format!("{k:?}"));
            if k == Kind::Lathe {
                ui.label("Radius →   Height ↑");
            } else {
                for (i, name) in ["YZ", "XZ", "XY"].iter().enumerate() {
                    ui.selectable_value(&mut self.plane, i, *name);
                }
            }
        });
        let pts = k.points(s);
        self.point = self.point.min(pts.len() - 1);
        changed |= self.plot(ui, k, pts);
        ui.small("Drag a point to reshape, or select it to edit its coordinates.");
        ui.horizontal_wrapped(|ui| {
            if ui.button("◀").clicked() {
                self.point = self.point.saturating_sub(1);
            }
            ui.label(format!("Point {} / {}", self.point + 1, pts.len()));
            if ui.button("▶").clicked() {
                self.point = (self.point + 1).min(pts.len() - 1);
            }
            if ui
                .add_enabled(pts.len() < k.limit(), egui::Button::new("Insert"))
                .clicked()
            {
                self.point = k.insert(pts, self.point);
                changed = true;
            }
            if ui
                .add_enabled(pts.len() > 2, egui::Button::new("Remove"))
                .clicked()
            {
                pts.remove(self.point);
                self.point = self.point.min(pts.len() - 1);
                changed = true;
            }
        });
        let point = &mut pts[self.point];
        if k == Kind::Lathe {
            changed |= vector(ui, point, &["Height ", "Radius "]);
            changed |= count(ui, &mut s["lathe"]["segments"], 3..=96);
            changed |= vector(ui, &mut s["lathe"]["origin"], &["Origin X ", "Y ", "Z "]);
        } else {
            changed |= vector(ui, k.coords_mut(point), &["X ", "Y ", "Z "]);
            if k == Kind::Sweep {
                changed |= profile(ui, &mut s["sweep"]["profile"]);
            } else {
                changed |= profile(ui, &mut point["profile"]);
            }
        }
        changed
    }
    pub(super) fn show(&mut self, ui: &mut Ui, doc: &mut Value) -> bool {
        let mut changed = false;
        let parts = doc["parts"].as_array_mut().unwrap();
        self.part = self.part.min(parts.len() - 1);
        let mut choose = self.part;
        ui.horizontal_wrapped(|ui| {
            ui.label("Part");
            egui::ComboBox::from_id_salt("part")
                .selected_text(parts[self.part]["name"].as_str().unwrap())
                .show_ui(ui, |ui| {
                    for (i, p) in parts.iter().enumerate() {
                        ui.selectable_value(&mut choose, i, p["name"].as_str().unwrap());
                    }
                });
            if choose != self.part {
                self.select(choose);
            }
            if ui
                .add_enabled(parts.len() > 1, egui::Button::new("Delete part"))
                .clicked()
            {
                parts.remove(self.part);
                self.select(self.part.min(parts.len() - 1));
                changed = true;
            }
        });
        let part = &mut parts[self.part];
        let shapes = part["shapes"].as_array_mut().unwrap();
        if shapes.len() > 1 {
            self.shape = self.shape.min(shapes.len() - 1);
            egui::ComboBox::from_id_salt("shape")
                .selected_text(format!("Shape {}", self.shape + 1))
                .show_ui(ui, |ui| {
                    for i in 0..shapes.len() {
                        if ui
                            .selectable_value(&mut self.shape, i, format!("Shape {}", i + 1))
                            .changed()
                        {
                            self.point = 0;
                        }
                    }
                });
        } else {
            self.shape = 0;
        }
        if let Some(s) = shapes.get_mut(self.shape) {
            changed |= self.shape_ui(ui, s);
        }
        let name = part["material"].as_str().unwrap().to_owned();
        let materials = doc["materials"].as_array_mut().unwrap();
        if let Some(m) = materials.iter_mut().find(|m| m["name"] == name) {
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                let mut rgb = [0, 1, 2].map(|i| number(&m["base_color"][i]) as f32);
                if ui.color_edit_button_rgb(&mut rgb).changed() {
                    for (i, v) in rgb.into_iter().enumerate() {
                        m["base_color"][i] = json!(v);
                    }
                    changed = true;
                }
                ui.strong(format!("Material · {name}"));
            });
            for (key, label) in [("metallic", "Metallic"), ("roughness", "Roughness")] {
                let mut v = number(&m[key]);
                if ui
                    .add(egui::Slider::new(&mut v, 0.0..=1.0).text(label))
                    .changed()
                {
                    m[key] = json!(v);
                    changed = true;
                }
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn insert_between_last_two_points_and_rebuild_each_shape() {
        for k in [Kind::Lathe, Kind::Sweep, Kind::Loft] {
            let mut doc = Document::new(starter());
            let part = k.add(&mut doc.value);
            let points = k.points(&mut doc.value["parts"][part]["shapes"][0]);
            let last = points.len() - 1;
            let end = points[last].clone();
            assert_eq!(k.insert(points, last), last);
            assert_eq!(points[last + 1], end);
            doc.commit(false);
            assert_eq!(doc.message, None);
        }
    }
}
