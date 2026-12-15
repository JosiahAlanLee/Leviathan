// Adapted from Armature 78bddcb armature-core and armature-geometry (vec, sweep, loft).
// Copyright (c) 2026, Josiah Alan Lee. BSD-3-Clause. See LICENSE.
use std::f32::consts::{PI, TAU};
pub type Vec3 = [f32; 3];
pub fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
pub fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
pub fn dot(a: Vec3, b: Vec3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
#[inline]
pub fn finite3(v: Vec3) -> bool {
    v[0].is_finite() && v[1].is_finite() && v[2].is_finite()
}

#[inline]
pub fn finite2(v: [f32; 2]) -> bool {
    v[0].is_finite() && v[1].is_finite()
}

#[inline]
pub fn add(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

#[inline]
pub fn scale(v: Vec3, s: f32) -> Vec3 {
    [v[0] * s, v[1] * s, v[2] * s]
}

#[inline]
pub fn length(v: Vec3) -> f32 {
    (f64::from(v[0]) * f64::from(v[0])
        + f64::from(v[1]) * f64::from(v[1])
        + f64::from(v[2]) * f64::from(v[2]))
    .sqrt() as f32
}
#[inline]
pub fn normalize(v: Vec3) -> Option<Vec3> {
    if !finite3(v) {
        return None;
    }
    let len2 = f64::from(v[0]) * f64::from(v[0])
        + f64::from(v[1]) * f64::from(v[1])
        + f64::from(v[2]) * f64::from(v[2]);
    if !len2.is_finite() || len2 <= 1e-20 {
        return None;
    }
    let inv = 1.0 / len2.sqrt();
    Some([
        (f64::from(v[0]) * inv) as f32,
        (f64::from(v[1]) * inv) as f32,
        (f64::from(v[2]) * inv) as f32,
    ])
}

/// Rotate vector `v` around unit `axis` by `angle_rad` (Rodrigues' formula).
pub fn rotate_around_axis(v: Vec3, axis: Vec3, angle_rad: f32) -> Vec3 {
    let (s, c) = angle_rad.sin_cos();
    let k_dot_v = dot(axis, v);
    let k_cross_v = cross(axis, v);
    [
        v[0] * c + k_cross_v[0] * s + axis[0] * k_dot_v * (1.0 - c),
        v[1] * c + k_cross_v[1] * s + axis[1] * k_dot_v * (1.0 - c),
        v[2] * c + k_cross_v[2] * s + axis[2] * k_dot_v * (1.0 - c),
    ]
}

/// Construct a right-handed orthonormal planar basis `(u_axis, v_axis, normal)` from a target
/// normal and non-collinear `up_hint` (`u_axis × v_axis = normal`, with `v_axis` aligned to `up_hint`).
pub fn frame_from_normal_and_up(normal: Vec3, up_hint: Vec3) -> Result<(Vec3, Vec3, Vec3), String> {
    let n = normalize(normal).ok_or("invalid or zero section normal")?;
    let hint = normalize(up_hint).ok_or("invalid or zero up_hint")?;
    // v is the hint projected off the normal; u = v × n so that u × v = n (right-handed).
    // Example: n = +Z, hint = +Y gives v = +Y and u = +X.
    let proj_v = sub(hint, scale(n, dot(hint, n)));
    let v = normalize(proj_v).ok_or("up_hint is collinear with section normal")?;
    let u = normalize(cross(v, n)).ok_or("failed to orthonormalize section u_axis")?;
    let v_ortho = normalize(cross(n, u)).ok_or("failed to orthonormalize section v_axis")?;
    Ok((u, v_ortho, n))
}
const MIN_RING_EDGE: f32 = 1e-5;
const MIN_POLYGON_AREA: f64 = 1e-10;
const MIN_CONVEX_CROSS: f64 = 1e-9;
pub fn polygon_signed_area_2d(pts: &[[f32; 2]]) -> f64 {
    let n = pts.len();
    if n < 3 {
        return 0.0;
    }
    let mut sum = 0.0f64;
    for i in 0..n {
        let p = pts[i];
        let q = pts[(i + 1) % n];
        sum += f64::from(p[0]) * f64::from(q[1]) - f64::from(q[0]) * f64::from(p[1]);
    }
    0.5 * sum
}

/// Validate that `pts` is a finite, duplicate-free, non-degenerate `CCW` closed ring (`len >= 3`).
pub fn validate_ccw_ring(pts: &[[f32; 2]]) -> Result<(), String> {
    if pts.len() < 3 {
        return Err("profile ring requires at least 3 unique vertices".into());
    }
    if pts.len() > 4096 {
        return Err("profile ring exceeds 4096 sample limit".into());
    }
    if !pts.iter().copied().all(finite2) {
        return Err("profile ring contains non-finite 2D coordinates".into());
    }
    let n = pts.len();
    for i in 0..n {
        for j in (i + 1)..n {
            let dx = pts[i][0] - pts[j][0];
            let dy = pts[i][1] - pts[j][1];
            if (dx * dx + dy * dy).sqrt() <= MIN_RING_EDGE {
                return Err(format!(
                    "profile ring contains duplicate or collapsed vertices ({i} vs {j}); omit repeated seam endpoint"
                ));
            }
        }
    }
    let area = polygon_signed_area_2d(pts);
    if !area.is_finite() || area <= MIN_POLYGON_AREA {
        return Err("profile ring must be positively oriented CCW with non-zero area".into());
    }
    Ok(())
}

/// Validate that `pts` is a strictly convex `CCW` polygon suitable for deterministic boundary fan capping.
/// Concave or self-crossing rings are explicitly rejected rather than triangulated incorrectly.
pub fn validate_strictly_convex_ccw_ring(pts: &[[f32; 2]]) -> Result<(), String> {
    validate_ccw_ring(pts)?;
    let n = pts.len();
    let mut angle_sum = 0.0f64;
    for i in 0..n {
        let prev = pts[(i + n - 1) % n];
        let curr = pts[i];
        let next = pts[(i + 1) % n];
        let e1 = [
            f64::from(curr[0]) - f64::from(prev[0]),
            f64::from(curr[1]) - f64::from(prev[1]),
        ];
        let e2 = [
            f64::from(next[0]) - f64::from(curr[0]),
            f64::from(next[1]) - f64::from(curr[1]),
        ];
        let cross2 = e1[0] * e2[1] - e1[1] * e2[0];
        let dot2 = e1[0] * e2[0] + e1[1] * e2[1];
        if cross2 <= -MIN_CONVEX_CROSS {
            return Err(
                "concave corner detected in profile cap; use convex profile or hollow annular loft"
                    .into(),
            );
        }
        // Reject 180-degree spike reversals (`cross2 ~ 0` and `dot2 < 0`).
        if cross2.abs() <= MIN_CONVEX_CROSS && dot2 <= 0.0 {
            return Err("folded 180-degree edge reversal in profile cap".into());
        }
        angle_sum += cross2.atan2(dot2);
    }
    // A simple convex polygon has exterior turning angle sum == +2*PI (reject self-wrapping star polygons!).
    if (angle_sum - std::f64::consts::TAU).abs() > 1e-2 {
        return Err("self-intersecting or multi-winding star polygon rejected".into());
    }
    Ok(())
}
const MIN_SEG_LEN: f32 = 1e-4;
const MIN_TURN_COS: f32 = -0.25;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SweepFrame {
    pub origin: Vec3,
    pub u_axis: Vec3,
    pub v_axis: Vec3,
    pub tangent: Vec3,
}

fn transport_step(
    prev: SweepFrame,
    next_origin: Vec3,
    next_tangent: Vec3,
) -> Result<SweepFrame, String> {
    let t1 = normalize(next_tangent).ok_or("invalid next tangent")?;
    let c = dot(prev.tangent, t1).clamp(-1.0, 1.0);
    let raw_v = if c > 0.999_999 {
        prev.v_axis
    } else if c < -0.999 {
        return Err("path tangent reversal detected during parallel transport".into());
    } else {
        let axis = normalize(cross(prev.tangent, t1))
            .ok_or("degenerate parallel-transport rotation axis")?;
        let angle = c.acos();
        rotate_around_axis(prev.v_axis, axis, angle)
    };
    let v_proj = sub(raw_v, scale(t1, dot(raw_v, t1)));
    let v1 = normalize(v_proj).ok_or("failed to re-orthonormalize transported v_axis")?;
    let u1 = normalize(cross(v1, t1)).ok_or("failed to re-orthonormalize transported u_axis")?;
    let v1_ortho = normalize(cross(t1, u1)).ok_or("failed to finalize transported v_axis")?;
    Ok(SweepFrame {
        origin: next_origin,
        u_axis: u1,
        v_axis: v1_ortho,
        tangent: t1,
    })
}

/// Compute rotation-minimizing frames along an open 3D polyline `waypoints`.
pub fn build_open_sweep_frames(
    waypoints: &[Vec3],
    initial_up_hint: Vec3,
    roll_radians: f32,
) -> Result<Vec<SweepFrame>, String> {
    if waypoints.len() < 2 {
        return Err("open sweep path requires at least 2 waypoints".into());
    }
    if waypoints.len() > 4096 {
        return Err("sweep path exceeds 4096 waypoint limit".into());
    }
    if !waypoints.iter().copied().all(finite3)
        || !finite3(initial_up_hint)
        || !roll_radians.is_finite()
    {
        return Err("non-finite sweep waypoint, up_hint, or roll".into());
    }

    let n_seg = waypoints.len() - 1;
    let mut seg_dirs = Vec::with_capacity(n_seg);
    for i in 0..n_seg {
        let d = sub(waypoints[i + 1], waypoints[i]);
        let len = length(d);
        if !len.is_finite() || len <= MIN_SEG_LEN {
            return Err(format!(
                "zero-length or degenerate sweep segment at index {i}"
            ));
        }
        seg_dirs.push(scale(d, 1.0 / len));
    }
    for i in 0..(n_seg - 1) {
        if dot(seg_dirs[i], seg_dirs[i + 1]) < MIN_TURN_COS {
            return Err(format!(
                "sharp turn or path reversal between segments {i} and {}",
                i + 1
            ));
        }
    }

    let mut tangents = Vec::with_capacity(waypoints.len());
    tangents.push(seg_dirs[0]);
    for i in 1..n_seg {
        let avg = add(seg_dirs[i - 1], seg_dirs[i]);
        tangents.push(normalize(avg).ok_or("reversal at interior sweep vertex")?);
    }
    tangents.push(seg_dirs[n_seg - 1]);

    let hint = normalize(initial_up_hint).ok_or("invalid initial_up_hint")?;
    let t0 = tangents[0];
    let v0_base = normalize(sub(hint, scale(t0, dot(hint, t0))))
        .ok_or("initial_up_hint is collinear with initial sweep tangent")?;
    let v0 = if roll_radians.abs() > 1e-8 {
        rotate_around_axis(v0_base, t0, roll_radians)
    } else {
        v0_base
    };
    let u0 = normalize(cross(v0, t0)).ok_or("failed to build initial u_axis")?;
    let v0_ortho = normalize(cross(t0, u0)).ok_or("failed to build initial v_axis")?;

    let mut frames = Vec::with_capacity(waypoints.len());
    frames.push(SweepFrame {
        origin: waypoints[0],
        u_axis: u0,
        v_axis: v0_ortho,
        tangent: t0,
    });
    for i in 1..waypoints.len() {
        let next = transport_step(frames[i - 1], waypoints[i], tangents[i])?;
        frames.push(next);
    }
    Ok(frames)
}
/// Points of a regular `n`-gon ellipse ring, counter-clockwise from `+u` (no validation).
pub(crate) fn ellipse_ring_points(rx: f32, ry: f32, n: usize) -> Vec<[f32; 2]> {
    (0..n)
        .map(|i| {
            let a = TAU * (i as f32) / (n as f32);
            [rx * a.cos(), ry * a.sin()]
        })
        .collect()
}

/// Counter-clockwise ellipse profile with `segments` points (`3..=512`), centred on the origin.
pub fn profile_ellipse(rx: f32, ry: f32, segments: usize) -> Result<Vec<[f32; 2]>, String> {
    if !rx.is_finite() || !ry.is_finite() || rx <= 1e-4 || ry <= 1e-4 {
        return Err("profile_ellipse radii must be finite and positive".into());
    }
    if !(3..=512).contains(&segments) {
        return Err("profile_ellipse segments must be in 3..=512".into());
    }
    Ok(ellipse_ring_points(rx, ry, segments))
}

/// Counter-clockwise circle profile with `segments` points (`3..=512`), centred on the origin.
pub fn profile_circle(radius: f32, segments: usize) -> Result<Vec<[f32; 2]>, String> {
    profile_ellipse(radius, radius, segments)
}

pub fn profile_rect(width: f32, height: f32) -> Result<Vec<[f32; 2]>, String> {
    if !width.is_finite() || !height.is_finite() || width <= 1e-4 || height <= 1e-4 {
        return Err("profile_rect dimensions must be finite and positive".into());
    }
    let hw = 0.5 * width;
    let hh = 0.5 * height;
    Ok(vec![[-hw, -hh], [hw, -hh], [hw, hh], [-hw, hh]])
}

pub fn profile_beveled_rect(
    width: f32,
    height: f32,
    chamfer: f32,
) -> Result<Vec<[f32; 2]>, String> {
    if !width.is_finite()
        || !height.is_finite()
        || !chamfer.is_finite()
        || width <= 1e-4
        || height <= 1e-4
        || chamfer <= 1e-5
    {
        return Err("profile_beveled_rect requires positive width, height, and chamfer".into());
    }
    let hw = 0.5 * width;
    let hh = 0.5 * height;
    if chamfer >= hw * 0.95 || chamfer >= hh * 0.95 {
        return Err("chamfer must be strictly smaller than half-width and half-height".into());
    }
    let pts = vec![
        [-hw + chamfer, -hh],
        [hw - chamfer, -hh],
        [hw, -hh + chamfer],
        [hw, hh - chamfer],
        [hw - chamfer, hh],
        [-hw + chamfer, hh],
        [-hw, hh - chamfer],
        [-hw, -hh + chamfer],
    ];
    validate_strictly_convex_ccw_ring(&pts)?;
    Ok(pts)
}

pub fn profile_rounded_rect(
    width: f32,
    height: f32,
    radius: f32,
    corner_segments: usize,
) -> Result<Vec<[f32; 2]>, String> {
    if !width.is_finite()
        || !height.is_finite()
        || !radius.is_finite()
        || width <= 1e-4
        || height <= 1e-4
        || radius <= 1e-4
        || !(2..=32).contains(&corner_segments)
    {
        return Err("invalid profile_rounded_rect parameters".into());
    }
    let hw = 0.5 * width;
    let hh = 0.5 * height;
    if radius >= hw * 0.95 || radius >= hh * 0.95 {
        return Err("rounded_rect corner radius must be smaller than half-extents".into());
    }
    let centers = [
        (hw - radius, -hh + radius, -0.5 * PI),
        (hw - radius, hh - radius, 0.0),
        (-hw + radius, hh - radius, 0.5 * PI),
        (-hw + radius, -hh + radius, PI),
    ];
    let mut pts = Vec::with_capacity(4 * (corner_segments + 1));
    for &(cx, cy, a_start) in &centers {
        for s in 0..=corner_segments {
            let a = a_start + (0.5 * PI) * (s as f32 / corner_segments as f32);
            pts.push([cx + radius * a.cos(), cy + radius * a.sin()]);
        }
    }
    validate_strictly_convex_ccw_ring(&pts)?;
    Ok(pts)
}
