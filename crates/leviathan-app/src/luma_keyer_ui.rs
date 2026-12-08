// LumaKeyer Scene UI module.
//
// Wedge geometry, drawing, and controls for the LumaKeyer shader-return upgrade.

use eframe::egui::{self, Color32, FontId, Painter, Pos2, Rect, Sense, Shape, Stroke};

use crate::ui_style;

/// The dead zone radius (in height units, so in normalised space).
const DEAD_ZONE_RADIUS: f32 = 0.04;

/// Number of segments for the inner arc.
const INNER_ARC_SEGMENTS: usize = 8;

/// Returns the outline of wedge `k` in normalised frame coordinates (0..1 on both axes, y down).
///
/// The wedge is an annular sector:
/// - Inner edge: dead-zone circle, radius 0.04 (in height units), as an arc of 8 segments
/// - Outer edge: at radius `4 * aspect.max(1.0)`
/// - Clipped to the frame rectangle [0,aspect]×[0,1] in pixel-like space (height=1, width=aspect)
///   using Sutherland–Hodgman, then x divided by aspect to normalise
///
/// Every vertex lies within [0,1]² (allow 1e-5 tolerance).
pub fn wedge_polygon(k: usize, centre: [f32; 2], rotation: u16, aspect: f32) -> Vec<[f32; 2]> {
    let rotation_f = rotation as f32;

    // Wedge k covers [rotation + 45k - 22.5°, rotation + 45k + 22.5°)
    let wedge_angle = 45.0 * k as f32;
    let start_angle_deg = rotation_f + wedge_angle - 22.5;
    let end_angle_deg = rotation_f + wedge_angle + 22.5;

    let start_angle_rad = start_angle_deg * std::f32::consts::PI / 180.0;
    let end_angle_rad = end_angle_deg * std::f32::consts::PI / 180.0;

    let effective_aspect = aspect.max(1.0);
    let outer_radius = 4.0 * effective_aspect;

    // Work in pixel-like space: height = 1, width = aspect.
    // The centre in this space is [centre[0] * aspect, centre[1]].
    let cx = centre[0] * aspect;
    let cy = centre[1];

    // Build polygon vertices going clockwise around the wedge.
    // Start at inner arc, go clockwise to end of inner arc,
    // then along outer arc back to start (also clockwise).
    let mut vertices = Vec::new();

    // Inner arc: from start_angle to end_angle, clockwise, 8 segments
    for i in 0..=INNER_ARC_SEGMENTS {
        let t = i as f32 / INNER_ARC_SEGMENTS as f32;
        let angle = start_angle_rad + t * (end_angle_rad - start_angle_rad);
        let x = cx + DEAD_ZONE_RADIUS * angle.cos();
        let y = cy + DEAD_ZONE_RADIUS * angle.sin();
        vertices.push([x, y]);
    }

    // Outer arc: from end_angle back to start_angle, clockwise, 8 segments
    for i in (0..=INNER_ARC_SEGMENTS).rev() {
        let t = i as f32 / INNER_ARC_SEGMENTS as f32;
        let angle = start_angle_rad + t * (end_angle_rad - start_angle_rad);
        let x = cx + outer_radius * angle.cos();
        let y = cy + outer_radius * angle.sin();
        vertices.push([x, y]);
    }

    // Close the polygon for Sutherland-Hodgman
    let mut subject = vertices.clone();
    subject.push(vertices[0]);

    // Clip to [0, aspect] × [0, 1] using Sutherland-Hodgman
    let clipped = clip_polygon(subject, aspect);

    // Convert back to normalised coordinates by dividing x by aspect
    clipped
        .into_iter()
        .map(|[x, y]| [x / aspect, y])
        .collect()
}

/// The wedge as convex pieces for filling, in normalised frame coordinates. The wedge itself is concave at
/// the inner arc, so each inner-arc segment's thin sector is clipped to the frame on its own: a convex quad
/// clipped by a rectangle stays convex, so `Shape::convex_polygon` fills each piece correctly.
pub fn wedge_fill_pieces(k: usize, centre: [f32; 2], rotation: u16, aspect: f32) -> Vec<Vec<[f32; 2]>> {
    let start = (f32::from(rotation) + 45.0 * k as f32 - 22.5).to_radians();
    let step = 45f32.to_radians() / INNER_ARC_SEGMENTS as f32;
    let outer_radius = 4.0 * aspect.max(1.0);
    let (cx, cy) = (centre[0] * aspect, centre[1]);
    let at = |r: f32, a: f32| [cx + r * a.cos(), cy + r * a.sin()];
    (0..INNER_ARC_SEGMENTS)
        .filter_map(|i| {
            let (a0, a1) = (start + step * i as f32, start + step * (i + 1) as f32);
            let quad = vec![at(DEAD_ZONE_RADIUS, a0), at(DEAD_ZONE_RADIUS, a1), at(outer_radius, a1), at(outer_radius, a0)];
            let piece: Vec<[f32; 2]> = clip_polygon(quad, aspect).into_iter().map(|[x, y]| [x / aspect, y]).collect();
            (piece.len() >= 3).then_some(piece)
        })
        .collect()
}

/// Sutherland–Hodgman polygon clipping against the rectangle [0, width] × [0, 1].
fn clip_polygon(mut subject: Vec<[f32; 2]>, width: f32) -> Vec<[f32; 2]> {
    subject = clip_against_edge(subject, 0, 0.0, false); // x >= 0
    subject = clip_against_edge(subject, 0, width, true); // x <= width
    subject = clip_against_edge(subject, 1, 0.0, false); // y >= 0
    subject = clip_against_edge(subject, 1, 1.0, true); // y <= 1
    if subject.len() > 1 && subject[0] == subject[subject.len() - 1] {
        subject.pop();
    }
    subject
}

/// Clip a polygon against one axis-aligned line: `axis` 0 is x = edge_value, 1 is y = edge_value.
/// keep_below: keep the side where the coordinate is <= edge_value, else >= edge_value.
fn clip_against_edge(subject: Vec<[f32; 2]>, axis: u8, edge_value: f32, keep_below: bool) -> Vec<[f32; 2]> {
    if subject.len() < 2 {
        return subject;
    }
    let a = usize::from(axis);
    let inside = |v: [f32; 2]| if keep_below { v[a] <= edge_value } else { v[a] >= edge_value };
    let mut output = Vec::with_capacity(subject.len() + 2);
    let n = subject.len();
    for i in 0..n {
        let prev = subject[i];
        let curr = subject[(i + 1) % n];
        match (inside(prev), inside(curr)) {
            (true, true) => output.push(curr),
            (false, true) => {
                output.push(compute_intersection(prev, curr, edge_value, axis));
                output.push(curr);
            }
            (true, false) => output.push(compute_intersection(prev, curr, edge_value, axis)),
            (false, false) => {}
        }
    }
    output
}

/// Compute intersection of segment (a, b) with the vertical line x = edge_value.
fn compute_intersection(a: [f32; 2], b: [f32; 2], edge_value: f32, axis: u8) -> [f32; 2] {
    if axis == 0 {
        // Vertical edge: x = edge_value
        let t = (edge_value - a[0]) / (b[0] - a[0]);
        [
            edge_value,
            a[1] + t * (b[1] - a[1]),
        ]
    } else {
        // Horizontal edge: y = edge_value
        let t = (edge_value - a[1]) / (b[1] - a[1]);
        [
            a[0] + t * (b[0] - a[0]),
            edge_value,
        ]
    }
}

#[cfg(test)]
/// Point-in-polygon test using ray casting (even-odd rule).
/// Returns true if point is inside the polygon.
fn point_in_polygon(point: [f32; 2], polygon: &[[f32; 2]]) -> bool {
    let x = point[0];
    let y = point[1];
    let n = polygon.len();
    if n < 3 {
        return false;
    }

    let mut inside = false;
    for i in 0..n {
        let j = (i + 1) % n;
        let xi = polygon[i][0];
        let yi = polygon[i][1];
        let xj = polygon[j][0];
        let yj = polygon[j][1];

        // Check if ray from point to right crosses this edge
        // (yi > y) != (yj > y) means the edge straddles the horizontal line through point
        // and x < (xj - xi) * (y - yi) / (yj - yi) + xi means the ray passes to the left of the intersection
        let crosses = (yi > y) != (yj > y);
        if crosses {
            // Avoid division by zero - yj != yi because one is > y and one is <= y
            let x_intersect = xi + (xj - xi) * (y - yi) / (yj - yi);
            if x < x_intersect {
                inside = !inside;
            }
        }
    }
    inside
}

/// Draw the eight wedge outlines.
///
/// Lit bits are filled with translucent green, unlit wedges get no fill.
/// Each wedge has a white stroke outline.
/// Bit numbers are drawn on small black circles inside each wedge.
pub fn paint_wedges(
    painter: &Painter,
    rect: Rect,
    centre: [f32; 2],
    rotation: u16,
    word: Option<u8>,
) {
    let aspect = rect.width() / rect.height();

    // Transform from normalised [0,1]×[0,1] to screen coordinates
    let to_screen = |norm: [f32; 2]| -> Pos2 {
        Pos2::new(
            rect.left() + norm[0] * rect.width(),
            rect.top() + norm[1] * rect.height(),
        )
    };

    for k in 0..8 {
        let polygon = wedge_polygon(k, centre, rotation, aspect);

        // Convert polygon to screen coordinates
        let screen_polygon: Vec<Pos2> = polygon.iter().map(|&p| to_screen(p)).collect();

        // Check if this wedge is lit
        let is_lit = word.map_or(false, |w| (w & (1 << k)) != 0);

        // Fill lit wedges, piece by piece (the wedge is concave at the inner arc).
        if is_lit {
            let fill_color = Color32::from_rgba_unmultiplied(212, 233, 157, 90);
            for piece in wedge_fill_pieces(k, centre, rotation, aspect) {
                let points = piece.into_iter().map(to_screen).collect();
                painter.add(Shape::convex_polygon(points, fill_color, Stroke::NONE));
            }
        }

        // Draw the outline as a closed path with stroke
        if screen_polygon.len() >= 2 {
            let mut points = screen_polygon.clone();
            points.push(screen_polygon[0]); // Close the polygon
            painter.add(Shape::line(points, Stroke::new(1.0_f32, Color32::WHITE)));
        }

        // Draw bit number label inside the wedge
        let bisector_angle = (rotation as f32 + 45.0 * k as f32) * std::f32::consts::PI / 180.0;
        // Label at radius 0.12 (normalised height units) from centre
        let label_norm = [
            centre[0] + 0.12 * bisector_angle.cos() / aspect,
            centre[1] + 0.12 * bisector_angle.sin(),
        ];
        let label_pos = to_screen(label_norm);

        // Clamp to rect with some margin
        let label_pos_clamped = Pos2::new(
            label_pos.x.clamp(rect.left() + 5.0, rect.right() - 5.0),
            label_pos.y.clamp(rect.top() + 5.0, rect.bottom() - 5.0),
        );

        // Draw small black circle background
        painter.circle_filled(label_pos_clamped, 8.0, Color32::BLACK);

        // Draw the number
        painter.text(
            label_pos_clamped,
            egui::Align2::CENTER_CENTER,
            k.to_string(),
            FontId::monospace(10.0),
            Color32::WHITE,
        );
    }
}

/// Normalise `pos` within `rect`, clamp to 0..1, then `(v * 65535.0).round() as u16`.
pub fn centre_from_pointer(rect: Rect, pos: Pos2) -> [u16; 2] {
    let norm_x = ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
    let norm_y = ((pos.y - rect.top()) / rect.height()).clamp(0.0, 1.0);
    [
        (norm_x * 65535.0).round() as u16,
        (norm_y * 65535.0).round() as u16,
    ]
}

/// A 96×54 px (16:9) sensed rect with a dark fill, thin frame and crosshair at the current centre.
/// Click or drag sets the centre via `centre_from_pointer`.
/// A small "Centre" button beside it resets to `[32768, 32768]`.
/// Returns true if the value changed.
pub fn centre_pad(ui: &mut egui::Ui, centre: &mut [u16; 2]) -> bool {
    let pad_size = egui::Vec2::new(96.0, 54.0);

    ui.horizontal(|ui| {
        let (rect, response) = ui.allocate_exact_size(pad_size, Sense::click_and_drag());

        let mut changed = false;

        if response.clicked() || response.dragged() {
            if let Some(pos) = response.interact_pointer_pos() {
                let new_centre = centre_from_pointer(rect, pos);
                if new_centre != *centre {
                    *centre = new_centre;
                    changed = true;
                }
            }
        }

        // Draw the pad
        let painter = ui.painter();

        // Dark fill
        painter.rect_filled(rect, 2.0_f32, ui_style::BG_WELL);

        // Thin frame
        painter.rect_stroke(
            rect,
            2.0_f32,
            Stroke::new(1.0_f32, ui_style::BORDER_STRONG),
            egui::StrokeKind::Inside,
        );

        // Crosshair at current centre
        let norm_centre = [
            f32::from(centre[0]) / 65535.0,
            f32::from(centre[1]) / 65535.0,
        ];
        let crosshair_pos = Pos2::new(
            rect.left() + norm_centre[0] * rect.width(),
            rect.top() + norm_centre[1] * rect.height(),
        );

        painter.line_segment(
            [
                Pos2::new(rect.left(), crosshair_pos.y),
                Pos2::new(rect.right(), crosshair_pos.y),
            ],
            Stroke::new(1.0_f32, Color32::WHITE),
        );
        painter.line_segment(
            [
                Pos2::new(crosshair_pos.x, rect.top()),
                Pos2::new(crosshair_pos.x, rect.bottom()),
            ],
            Stroke::new(1.0_f32, Color32::WHITE),
        );

        response.on_hover_text("Moves the point the eight wedges meet at.");

        // Reset button
        if ui
            .button("Centre")
            .on_hover_text("Reset centre to middle")
            .clicked()
        {
            *centre = [32768, 32768];
            changed = true;
        }

        changed
    })
    .inner
}

/// The rounded mean of the hysteresis values.
pub fn hysteresis_master(h: &[u8; 8]) -> u8 {
    let sum: u32 = h.iter().map(|&v| v as u32).sum();
    ((sum as f32) / 8.0).round() as u8
}

/// Set all hysteresis values to `v`.
pub fn set_all_hysteresis(h: &mut [u8; 8], v: u8) {
    for val in h.iter_mut() {
        *val = v;
    }
}

/// Hysteresis controls UI.
///
/// One "Hysteresis" control showing `hysteresis_master`. Editing it sets all eight bits.
/// If `audio_widgets.rs` has a knob widget, use it; otherwise use a `DragValue`.
/// Below it, an `egui::CollapsingHeader::new("Per bit")` holding eight DragValues labelled `0`–`7`.
/// Returns true on any change.
pub fn hysteresis_controls(ui: &mut egui::Ui, h: &mut [u8; 8]) -> bool {
    let mut changed = false;

    // Master hysteresis control
    let master = hysteresis_master(h);
    let mut master_val = master as f32;

    ui.horizontal(|ui| {
        ui.label("Hysteresis");

        let response = ui.add(
            egui::DragValue::new(&mut master_val)
                .range(0.0..=255.0)
                .speed(1.0)
                .prefix("Hysteresis "),
        );

        if response.changed() {
            let new_val = master_val.clamp(0.0, 255.0).round() as u8;
            set_all_hysteresis(h, new_val);
            changed = true;
        }

        response.on_hover_text(
            "How far a wedge must move back past the threshold before its bit changes. Stops chatter.",
        );
    });

    // Per-bit controls in a collapsing header
    egui::CollapsingHeader::new("Per bit")
        .default_open(false)
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for k in 0..8 {
                    let mut val = h[k] as f32;
                    let response = ui.add(
                        egui::DragValue::new(&mut val)
                            .range(0.0..=255.0)
                            .speed(1.0)
                            .prefix(format!("{}", k)),
                    );

                    if response.changed() {
                        h[k] = val.clamp(0.0, 255.0).round() as u8;
                        changed = true;
                    }
                }
            });
        });

    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shader_bus::{LUMA_GRID_H, LUMA_GRID_W};

    // Test that wedge_polygon produces vertices within [0, 1]²
    #[test]
    fn wedge_polygon_vertices_in_bounds() {
        for centre in [[0.5, 0.5], [0.2, 0.7], [0.9, 0.1]] {
            for rotation in [0, 17, 200] {
                let aspect = 16.0 / 9.0;
                for k in 0..8 {
                    let polygon = wedge_polygon(k, centre, rotation, aspect);
                    for vertex in &polygon {
                        assert!(
                            vertex[0] >= -1e-5 && vertex[0] <= 1.0 + 1e-5,
                            "Vertex x {} out of bounds: {:?} for centre {:?}, rotation {}, wedge {}",
                            vertex[0], vertex, centre, rotation, k
                        );
                        assert!(
                            vertex[1] >= -1e-5 && vertex[1] <= 1.0 + 1e-5,
                            "Vertex y {} out of bounds: {:?} for centre {:?}, rotation {}, wedge {}",
                            vertex[1], vertex, centre, rotation, k
                        );
                    }
                }
            }
        }
    }

    // Test orientation: centre middle, rotation 0
    #[test]
    fn wedge_orientation() {
        let centre = [0.5, 0.5];
        let rotation = 0u16;
        let aspect = 16.0 / 9.0;

        // Build all polygons
        let polygons: Vec<Vec<[f32; 2]>> = (0..8)
            .map(|k| wedge_polygon(k, centre, rotation, aspect))
            .collect();

        // Test point for wedge 0: (0.9, 0.5) - this is to the right of centre (3 o'clock)
        // With y-down, atan2(dy, dx) where dx = 0.4*aspect, dy = 0 -> angle = 0°
        // Wedge 0 covers [-22.5°, 22.5°), so 0° is in wedge 0
        let test_point_0 = [0.9, 0.5];
        let mut found_wedge_0 = false;
        for (k, polygon) in polygons.iter().enumerate() {
            if point_in_polygon(test_point_0, polygon) {
                assert_eq!(k, 0, "Point (0.9, 0.5) should be in wedge 0, but found in wedge {}", k);
                found_wedge_0 = true;
            }
        }
        assert!(found_wedge_0, "Point (0.9, 0.5) should be in some wedge");

        // Test point for wedge 2: (0.5, 0.9) - this is below centre
        // dx = 0, dy = 0.4 -> angle = atan2(0.4, 0) = 90° (y-down)
        // Wedge 2 covers 45*2 - 22.5 = 67.5° to 45*2 + 22.5 = 112.5°
        // 90° is in [67.5°, 112.5°), so wedge 2
        let test_point_2 = [0.5, 0.9];
        let mut found_wedge_2 = false;
        for (k, polygon) in polygons.iter().enumerate() {
            if point_in_polygon(test_point_2, polygon) {
                assert_eq!(k, 2, "Point (0.5, 0.9) should be in wedge 2, but found in wedge {}", k);
                found_wedge_2 = true;
            }
        }
        assert!(found_wedge_2, "Point (0.5, 0.9) should be in some wedge");
    }

    // Test agreement with wedge_means
    #[test]
    fn agreement_with_wedge_means() {
        let centres = [[0.5, 0.5], [0.2, 0.7], [0.9, 0.1]];
        let rotations = [0, 17, 200];
        let aspect = 16.0 / 9.0;
        let width = 1920u32;
        let height = 1080u32;

        for &centre_norm in &centres {
            for &rotation in &rotations {
                // Build all polygons
                let polygons: Vec<Vec<[f32; 2]>> = (0..8)
                    .map(|k| wedge_polygon(k, centre_norm, rotation, aspect))
                    .collect();

                // Test each cell centre from wedge_means
                for i in 0..LUMA_GRID_H {
                    for j in 0..LUMA_GRID_W {
                        let px = (j as f32 + 0.5) * width as f32 / LUMA_GRID_W as f32;
                        let py = (i as f32 + 0.5) * height as f32 / LUMA_GRID_H as f32;

                        let dx = px - centre_norm[0] * width as f32;
                        let dy = py - centre_norm[1] * height as f32;
                        let dist = dx.hypot(dy);

                        // Skip dead zone
                        let dead_zone = 0.04 * height as f32;
                        if dist < dead_zone {
                            // Should be in no wedge
                            let mut found_count = 0;
                            for polygon in &polygons {
                                let norm_point = [px / width as f32, py / height as f32];
                                if point_in_polygon(norm_point, polygon) {
                                    found_count += 1;
                                }
                            }
                            assert_eq!(
                                found_count, 0,
                                "Dead zone cell ({},{}) should be in no wedge, but found in {}",
                                i, j, found_count
                            );
                            continue;
                        }

                        // Compute expected wedge from wedge_means formula
                        let theta_deg = dy.atan2(dx).to_degrees();
                        let mut theta_wrapped = theta_deg % 360.0;
                        if theta_wrapped < 0.0 {
                            theta_wrapped += 360.0;
                        }
                        let rotation_f = rotation as f32;
                        let k = ((theta_wrapped - rotation_f + 22.5) / 45.0).floor() % 8.0;
                        let expected_k: usize = if k < 0.0 {
                            ((k % 8.0) + 8.0) as usize % 8
                        } else {
                            (k % 8.0) as usize % 8
                        };

                        // Check distance from wedge boundary
                        let boundary_dist = ((theta_wrapped - rotation_f + 22.5) / 45.0 - expected_k as f32).abs();
                        if boundary_dist < 1e-4 {
                            continue; // Skip points near boundaries
                        }

                        // Find which polygon contains this point in normalised coords
                        let norm_point = [px / width as f32, py / height as f32];
                        let mut found_count = 0;
                        let mut found_k = None;
                        for (k, polygon) in polygons.iter().enumerate() {
                            if point_in_polygon(norm_point, polygon) {
                                found_count += 1;
                                found_k = Some(k);
                            }
                        }

                        assert_eq!(
                            found_count, 1,
                            "Cell ({},{}) at norm ({:.4},{:.4}) should be in exactly one wedge, but found in {}. Expected wedge {}",
                            i, j, norm_point[0], norm_point[1], found_count, expected_k
                        );

                        if let Some(actual_k) = found_k {
                            assert_eq!(
                                actual_k, expected_k,
                                "Cell ({},{}) at norm ({:.4},{:.4}) in wedge {} but expected wedge {}",
                                i, j, norm_point[0], norm_point[1], actual_k, expected_k
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn fill_pieces_cover_the_same_cells_as_the_outline() {
        let aspect = 16.0 / 9.0;
        for centre in [[0.5, 0.5], [0.2, 0.7], [0.9, 0.1]] {
            for rotation in [0u16, 17, 200] {
                for k in 0..8 {
                    let outline = wedge_polygon(k, centre, rotation, aspect);
                    let pieces = wedge_fill_pieces(k, centre, rotation, aspect);
                    for i in 0..LUMA_GRID_H {
                        for j in 0..LUMA_GRID_W {
                            // Nudged off exact seams: a point on an edge shared by two pieces can test outside both.
                            let p = [(j as f32 + 0.5) / LUMA_GRID_W as f32 + 1.3e-4, (i as f32 + 0.5) / LUMA_GRID_H as f32 + 0.7e-4];
                            let in_outline = point_in_polygon(p, &outline);
                            let in_pieces = pieces.iter().filter(|q| point_in_polygon(p, q)).count();
                            assert_eq!(in_outline, in_pieces > 0, "k {k} centre {centre:?} rot {rotation} cell ({i},{j})");
                        }
                    }
                }
            }
        }
    }

    // Test centre_from_pointer
    #[test]
    fn centre_from_pointer_test() {
        let rect = Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(100.0, 100.0));

        // Top-left corner should give [0, 0]
        let corner_tl = centre_from_pointer(rect, Pos2::new(0.0, 0.0));
        assert_eq!(corner_tl, [0, 0]);

        // Bottom-right corner should give [65535, 65535]
        let corner_br = centre_from_pointer(rect, Pos2::new(100.0, 100.0));
        assert_eq!(corner_br, [65535, 65535]);

        // Middle should give [32768, 32768]
        let middle = centre_from_pointer(rect, Pos2::new(50.0, 50.0));
        assert_eq!(middle[0], 32768);
        assert_eq!(middle[1], 32768);

        // Outside points should clamp
        let outside_left = centre_from_pointer(rect, Pos2::new(-10.0, 50.0));
        assert_eq!(outside_left[0], 0);
        assert_eq!(outside_left[1], 32768);

        let outside_right = centre_from_pointer(rect, Pos2::new(110.0, 50.0));
        assert_eq!(outside_right[0], 65535);
        assert_eq!(outside_right[1], 32768);
    }

    // Test hysteresis functions
    #[test]
    fn hysteresis_test() {
        let h = [5; 8];
        assert_eq!(hysteresis_master(&h), 5);

        let mut h2 = [0u8; 8];
        set_all_hysteresis(&mut h2, 42);
        assert_eq!(h2, [42; 8]);

        let h3 = [0, 0, 0, 0, 255, 255, 255, 255];
        assert_eq!(hysteresis_master(&h3), 128);
    }
}
