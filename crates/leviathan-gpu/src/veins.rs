//! Veins: trees that find the fastest way through uneven ground.
//!
//! Every step over a jittered grid costs a random time, drawn from a Gamma
//! distribution. Dijkstra's algorithm finds the fastest way from the roots to each
//! point, and those ways join up into trees. How many points lie beyond a stretch of
//! vein sets its width by Murray's law: at a fork, the cubes of the radii add up.
//! The result is a still picture of distances and arrival times. A shader turns that
//! into growth and running signals, so any moment can be drawn on its own.
use std::cmp::Reverse;
use std::collections::BinaryHeap;

pub const VEINS_WGSL: &str = include_str!("veins.wgsl");
/// Distances from a vein's edge are kept up to this many picture heights.
pub const REACH: f32 = 0.04;
/// Grid points down the picture.
const ROWS: usize = 150;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outline {
    /// One root at the stalk and a fast midrib.
    Leaf,
    /// Fills the picture from several roots, which stop where they meet.
    Thicket,
    /// A disc, grown from near its middle.
    Dish,
    /// Rises from the bottom edge.
    Crown,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Soil {
    pub outline: Outline,
    pub seed: u32,
    pub roots: usize,
    /// Shape of the Gamma distribution: 1 is wild, 10 orderly.
    pub evenness: u32,
    /// Time along a leaf's midrib compared with its blade. Lower opens the side veins out.
    pub midrib: f32,
    /// Thinnest vein drawn, as a share of the thickest.
    pub thinnest: f32,
    /// Radius of the thickest vein in picture heights.
    pub radius: f32,
}

/// Two layers of `[f32; 4]`. First: distance from the nearest vein's edge (negative
/// inside), its arrival time, its full radius and its root. Second: arrival time of the
/// ground itself, distance inside the outline, a number per patch, and the root.
pub struct Growth {
    pub width: usize,
    pub height: usize,
    pub layers: [Vec<[f32; 4]>; 2],
}

impl Growth {
    /// Both layers one after the other as half floats, ready for an `Rgba16Float` texture.
    pub fn half_floats(&self) -> Vec<u8> {
        self.layers.iter().flatten().flatten().flat_map(|&v| half(v).to_le_bytes()).collect()
    }
}

/// Values under 2^-14 become zero, as nothing here needs them.
fn half(v: f32) -> u16 {
    let bits = v.to_bits();
    let sign = (bits >> 16 & 0x8000) as u16;
    let rounded = (bits & 0x7fff_ffff) + 0x1000;
    if rounded < 113 << 23 { return sign; }
    sign | ((rounded >> 13) - (112 << 10)).min(0x7bff) as u16
}

struct Random(u64);
impl Random {
    fn next(&mut self) -> f32 {
        // SplitMix64.
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32
    }
    /// Mean 1; a sum of exponentials, so the shape is a whole number.
    fn gamma(&mut self, shape: u32) -> f32 {
        (0..shape).map(|_| -(1.0 - self.next()).ln()).sum::<f32>() / shape as f32
    }
}

type Point = [f32; 2];

/// Distance inside the outline, in picture heights. Positive is inside.
fn inside(outline: Outline, half: f32, [x, y]: Point) -> f32 {
    match outline {
        Outline::Leaf => {
            // From the stalk on the left to the tip on the right.
            let s = (x + LEAF) / (2.0 * LEAF);
            if !(0.0..=1.0).contains(&s) { return -(s - s.clamp(0.0, 1.0)).abs() * 2.0 * LEAF - 1e-3; }
            (0.92 * s.powf(0.62) * (1.0 - s).powf(0.85) - y.abs()) * 0.8
        }
        Outline::Dish => 0.46 - x.hypot(y),
        Outline::Thicket | Outline::Crown => (half + 0.02 - x.abs()).min(0.52 - y.abs()),
    }
}
/// Half a leaf's length.
const LEAF: f32 = 0.74;

struct Tree {
    at: Vec<Point>,
    time: Vec<f32>,
    parent: Vec<u32>,
    root: Vec<u8>,
    /// Points beyond this one, itself included.
    flow: Vec<f32>,
    /// By arrival.
    order: Vec<u32>,
}
const NONE: u32 = u32::MAX;

fn grow(soil: &Soil, cols: usize, half: f32) -> Tree {
    let step = 1.0 / (ROWS - 4) as f32;
    let mut random = Random(u64::from(soil.seed) << 8 | 0x5e);
    let leaf = soil.outline == Outline::Leaf;
    let n = cols * ROWS;
    // The middle row of a leaf is its midrib, so it stays straight.
    let middle = ROWS / 2;
    let at: Vec<Point> = (0..n).map(|i| {
        let (c, r) = (i % cols, i / cols);
        let shake = [random.next() - 0.5, random.next() - 0.5];
        let still = leaf && r == middle;
        [(c as f32 - (cols - 1) as f32 * 0.5 + 0.8 * shake[0]) * step,
            (r as f32 - middle as f32 + if still { 0.0 } else { 0.8 * shake[1] }) * step]
    }).collect();
    let ground: Vec<bool> = at.iter().map(|&p| inside(soil.outline, half, p) > 0.0).collect();
    let count = if leaf { 1 } else { soil.roots.max(1) };
    let roots: Vec<Point> = (0..count).map(|i| {
        let along = (i as f32 + 0.5) / count as f32;
        let shake = [random.next() - 0.5, random.next() - 0.5];
        match soil.outline {
            Outline::Leaf => [-LEAF, 0.0],
            Outline::Crown => [half * (2.0 * along - 1.0 + 0.5 * shake[0] / count as f32), 0.5],
            Outline::Dish => {
                let far = if count == 1 { 0.05 } else { 0.24 };
                let turn = std::f32::consts::TAU * (along + 0.3 * shake[0] / count as f32);
                [far * turn.cos(), far * turn.sin()]
            }
            // The golden ratio keeps them apart in both directions.
            Outline::Thicket => [half * (1.7 * along - 0.85 + 0.2 * shake[0]), (i as f32 * 0.618_034 + 0.28).fract() * 0.8 - 0.4 + 0.12 * shake[1]],
        }
    }).collect();

    let mut tree = Tree { time: vec![f32::INFINITY; n], parent: vec![NONE; n], root: vec![0; n], flow: vec![0.0; n], order: Vec::with_capacity(n), at };
    let mut heap = BinaryHeap::new();
    // Times are positive, so their bits sort as they do.
    for (i, &p) in roots.iter().enumerate() {
        let far = |i: usize| (tree.at[i][0] - p[0]).hypot(tree.at[i][1] - p[1]);
        if let Some(start) = (0..n).filter(|&i| ground[i]).min_by(|&a, &b| far(a).total_cmp(&far(b))) {
            tree.time[start] = 0.0;
            tree.root[start] = i as u8;
            heap.push(Reverse((0u32, start as u32)));
        }
    }
    // One cost for each point and direction; half the directions are enough, as a step
    // costs the same both ways.
    let costs: Vec<[f32; 4]> = (0..n).map(|_| std::array::from_fn(|_| random.gamma(soil.evenness))).collect();
    let mut done = vec![false; n];
    while let Some(Reverse((bits, i))) = heap.pop() {
        let i = i as usize;
        if done[i] { continue; }
        done[i] = true;
        tree.order.push(i as u32);
        let time = f32::from_bits(bits);
        let (c, r) = ((i % cols) as isize, (i / cols) as isize);
        for (d, (dx, dy)) in [(1, 0), (0, 1), (1, 1), (-1, 1), (-1, 0), (0, -1), (-1, -1), (1, -1)].into_iter().enumerate() {
            let (x, y) = (c + dx, r + dy);
            if x < 0 || y < 0 || x >= cols as isize || y >= ROWS as isize { continue; }
            let j = y as usize * cols + x as usize;
            if done[j] || !ground[j] { continue; }
            let cost = if d < 4 { costs[i][d] } else { costs[j][d - 4] };
            let length = (tree.at[i][0] - tree.at[j][0]).hypot(tree.at[i][1] - tree.at[j][1]);
            let along = leaf && dy == 0 && r as usize == middle;
            // A midrib is even as well as fast.
            let next = time + length * if along { 0.6 * soil.midrib } else { cost };
            if next < tree.time[j] {
                tree.time[j] = next;
                tree.parent[j] = i as u32;
                tree.root[j] = tree.root[i];
                heap.push(Reverse((next.to_bits(), j as u32)));
            }
        }
    }
    for &i in tree.order.iter().rev() {
        tree.flow[i as usize] += 1.0;
        let parent = tree.parent[i as usize];
        if parent != NONE { tree.flow[parent as usize] += tree.flow[i as usize]; }
    }
    let last = tree.order.last().map_or(1.0, |&i| tree.time[i as usize]).max(1e-6);
    for time in &mut tree.time { *time = (*time / last).min(1.0); }
    tree
}

/// Ease the corners the grid leaves, without moving roots or a leaf's midrib.
fn smooth(tree: &mut Tree, keep: &[bool], still: impl Fn(usize) -> bool) {
    let mut heir = vec![NONE; tree.at.len()];
    for &i in &tree.order {
        let parent = tree.parent[i as usize];
        if parent == NONE || !keep[i as usize] { continue; }
        let best = &mut heir[parent as usize];
        if *best == NONE || tree.flow[*best as usize] < tree.flow[i as usize] { *best = i; }
    }
    for _ in 0..4 {
        let old = tree.at.clone();
        for &i in &tree.order {
            let i = i as usize;
            if tree.parent[i] == NONE || heir[i] == NONE || !keep[i] || still(i) { continue; }
            let (a, b) = (old[tree.parent[i] as usize], old[heir[i] as usize]);
            tree.at[i] = std::array::from_fn(|k| 0.5 * old[i][k] + 0.25 * (a[k] + b[k]));
        }
    }
}

/// Grow the veins and draw them into a picture of `width` by `height`.
pub fn draw(soil: &Soil, width: usize, height: usize) -> Growth {
    let half = 0.5 * width as f32 / height as f32;
    let cols = ((ROWS - 4) as f32 * 2.0 * half) as usize + 5;
    let mut tree = grow(soil, cols, half);
    // The roots share one scale, so a root with more ground has thicker veins.
    let most = tree.flow.iter().copied().fold(1.0, f32::max);
    let radius = |flow: f32| soil.radius * (flow / most).cbrt();
    let keep: Vec<bool> = tree.flow.iter().map(|&f| (f / most).cbrt() >= soil.thinnest && f > 1.0).collect();
    let middle = ROWS / 2;
    smooth(&mut tree, &keep, |i| soil.outline == Outline::Leaf && i / cols == middle);

    let mut veins = vec![[REACH, 1.0, 0.0, 0.0]; width * height];
    let to_pixel = |p: Point| [(p[0] + half) * height as f32 - 0.5, (p[1] + 0.5) * height as f32 - 0.5];
    for &i in &tree.order {
        let i = i as usize;
        let parent = tree.parent[i];
        if parent == NONE || !keep[i] { continue; }
        let p = parent as usize;
        let (a, b) = (to_pixel(tree.at[p]), to_pixel(tree.at[i]));
        // Taper towards the parent, but not up to a trunk that this only branches from.
        let (ra, rb) = (radius(tree.flow[p].min(2.0 * tree.flow[i])), radius(tree.flow[i]));
        let margin = (REACH + ra) * height as f32;
        let span = |k: usize, limit: usize| {
            let lo = (a[k].min(b[k]) - margin).floor().max(0.0) as usize;
            let hi = ((a[k].max(b[k]) + margin).ceil().max(-1.0) + 1.0) as usize;
            lo..hi.min(limit)
        };
        let way = [b[0] - a[0], b[1] - a[1]];
        let square = (way[0] * way[0] + way[1] * way[1]).max(1e-9);
        for y in span(1, height) {
            for x in span(0, width) {
                let from = [x as f32 - a[0], y as f32 - a[1]];
                let t = ((from[0] * way[0] + from[1] * way[1]) / square).clamp(0.0, 1.0);
                let r = ra + (rb - ra) * t;
                let gap = (from[0] - t * way[0]).hypot(from[1] - t * way[1]) / height as f32 - r;
                let pixel = &mut veins[y * width + x];
                if gap < pixel[0] {
                    *pixel = [gap, tree.time[p] + (tree.time[i] - tree.time[p]) * t, r, f32::from(tree.root[i])];
                }
            }
        }
    }

    // The ground between the veins, eased between the grid's points.
    let step = 1.0 / (ROWS - 4) as f32;
    let ground = (0..width * height).map(|i| {
        let p = [((i % width) as f32 + 0.5) / height as f32 - half, ((i / width) as f32 + 0.5) / height as f32 - 0.5];
        let g = [p[0] / step + (cols - 1) as f32 * 0.5, p[1] / step + middle as f32];
        let (c, r) = ((g[0].max(0.0) as usize).min(cols - 2), (g[1].max(0.0) as usize).min(ROWS - 2));
        let (fx, fy) = ((g[0] - c as f32).clamp(0.0, 1.0), (g[1] - r as f32).clamp(0.0, 1.0));
        let (mut time, mut weight) = (0.0, 0.0);
        for (j, w) in [(r * cols + c, (1.0 - fx) * (1.0 - fy)), (r * cols + c + 1, fx * (1.0 - fy)),
            ((r + 1) * cols + c, (1.0 - fx) * fy), ((r + 1) * cols + c + 1, fx * fy)] {
            if tree.parent[j] != NONE || tree.time[j] == 0.0 { time += w * tree.time[j]; weight += w; }
        }
        let near = (r + usize::from(fy > 0.5)) * cols + c + usize::from(fx > 0.5);
        let patch = Random(near as u64 ^ u64::from(soil.seed) << 32).next();
        [if weight > 0.0 { time / weight } else { 1.0 }, inside(soil.outline, half, p), patch, f32::from(tree.root[near])]
    }).collect();
    Growth { width, height, layers: [veins, ground] }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn soil(outline: Outline, roots: usize) -> Soil {
        Soil { outline, seed: 3, roots, evenness: 3, midrib: 0.6, thinnest: 0.06, radius: 0.012 }
    }

    #[test]
    fn every_point_is_reached_and_flows_follow_murrays_law() {
        for (outline, roots) in [(Outline::Leaf, 1), (Outline::Thicket, 5), (Outline::Dish, 3), (Outline::Crown, 4)] {
            let half = 0.5 * 16.0 / 9.0;
            let cols = ((ROWS - 4) as f32 * 2.0 * half) as usize + 5;
            let tree = grow(&soil(outline, roots), cols, half);
            let ground = tree.at.iter().filter(|&&p| inside(outline, half, p) > 0.0).count();
            assert!(tree.order.len() as f32 > 0.99 * ground as f32, "{outline:?}: {} of {ground}", tree.order.len());
            let starts: Vec<_> = tree.order.iter().filter(|&&i| tree.parent[i as usize] == NONE).collect();
            assert_eq!(starts.len(), roots, "{outline:?}");
            // Everything beyond a root ends there, and what comes out of a fork went in.
            let total: f32 = starts.iter().map(|&&i| tree.flow[i as usize]).sum();
            assert_eq!(total, tree.order.len() as f32);
            let mut beyond = vec![1.0; tree.at.len()];
            for &i in &tree.order {
                let p = tree.parent[i as usize];
                if p != NONE {
                    beyond[p as usize] += tree.flow[i as usize];
                    assert!(tree.time[p as usize] <= tree.time[i as usize]);
                    assert_eq!(tree.root[p as usize], tree.root[i as usize]);
                }
            }
            assert!(tree.order.iter().all(|&i| beyond[i as usize] == tree.flow[i as usize]));
        }
    }

    #[test]
    fn half_floats_match_known_values() {
        for (v, bits) in [(0.0, 0), (1.0, 0x3c00), (-2.0, 0xc000), (0.5, 0x3800), (1.0 / 3.0, 0x3555), (65504.0, 0x7bff), (1e9, 0x7bff), (1e-9, 0)] {
            assert_eq!(half(v), bits, "{v}");
        }
    }

    #[test]
    fn a_picture_repeats_and_keeps_to_its_outline() {
        let leaf = soil(Outline::Leaf, 1);
        let a = draw(&leaf, 320, 180);
        assert!(a.layers == draw(&leaf, 320, 180).layers);
        assert!(a.layers != draw(&Soil { seed: 4, ..leaf }, 320, 180).layers);
        assert!(a.layers.iter().flatten().flatten().all(|v| v.is_finite()));
        let drawn = a.layers[0].iter().filter(|v| v[0] < 0.0).count();
        assert!(drawn > 1000, "{drawn}");
        for (vein, ground) in a.layers[0].iter().zip(&a.layers[1]) {
            assert!((0.0..=1.0).contains(&vein[1]) && (0.0..=1.0).contains(&ground[0]));
            if vein[0] < 0.0 { assert!(ground[1] > -0.02, "a vein outside the leaf: {ground:?}"); }
        }
        // The midrib is the thickest vein, and signals reach the tip along it.
        let row = &a.layers[0][90 * 320..][..320];
        assert!(row[60][0] < 0.0 && row[60][2] > 0.8 * leaf.radius);
        assert!(row[60][1] < row[160][1] && row[160][1] < row[240][1]);
    }
}
