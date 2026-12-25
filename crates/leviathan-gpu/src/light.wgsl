// The light solver. See light.rs for the method and its sources.
//
// Lines that run mostly along x are solved first (orientation 0), then the rest with
// rows and columns exchanged. "Column" and "row" below are in that frame. A ray starts
// at a row, crosses `length` columns and ends `rise` rows away.
struct Level { length: u32, n: u32, orientation: u32, unused: u32 }
struct Matter { lamp: vec4f, sigma: vec4f, albedo: vec4f }
struct Ray { front: vec3f, back: vec3f, through: vec3f }
struct Adjoint { front: vec3f, back: vec3f }
struct Slot { block: i32, rise: i32, row: i32, live: bool }

@group(0) @binding(0) var<uniform> level: Level;
@group(0) @binding(1) var<storage, read> matter: array<Matter>;
@group(0) @binding(2) var<storage, read> emission: array<vec4f>;
@group(0) @binding(3) var<storage, read> rays: array<array<u32, 5>>;
@group(0) @binding(4) var<storage, read_write> rays_out: array<array<u32, 5>>;
@group(0) @binding(5) var<storage, read> adjoints: array<array<u32, 3>>;
@group(0) @binding(6) var<storage, read_write> adjoints_out: array<array<u32, 3>>;
@group(0) @binding(7) var<storage, read> table: array<vec4f>;
@group(0) @binding(8) var<storage, read_write> light: array<vec4f>;
@group(0) @binding(9) var<storage, read_write> emission_out: array<vec4f>;
@group(0) @binding(10) var picture: texture_storage_2d<rgba16float, write>;

const TAU = 6.28318530718;
const LEAF = array<f32, 2>(0.96043387, 1.3582586);
const LARGEST = vec3f(65000.0);

fn pack_ray(r: Ray) -> array<u32, 5> {
    let f = min(r.front, LARGEST);
    let b = min(r.back, LARGEST);
    return array<u32, 5>(pack2x16float(f.xy), pack2x16float(vec2f(f.z, b.x)), pack2x16float(b.yz),
        pack2x16float(r.through.xy), pack2x16float(vec2f(r.through.z, 0.0)));
}
fn unpack_ray(p: array<u32, 5>) -> Ray {
    let b = unpack2x16float(p[1]);
    return Ray(vec3f(unpack2x16float(p[0]), b.x), vec3f(b.y, unpack2x16float(p[2])),
        vec3f(unpack2x16float(p[3]), unpack2x16float(p[4]).x));
}

// Start rows run past both edges, so they are kept modulo n + length.
fn slot_of(id: u32, length: i32) -> Slot {
    let n = i32(level.n);
    let rows = n + length;
    let rises = 2 * length + 1;
    let i = i32(id);
    let rest = i / rows;
    let row = i - rest * rows;
    let block = rest / rises;
    let rise = rest - block * rises - length;
    if rise >= 0 {
        let y = select(row - rows, row, row < n);
        return Slot(block, rise, y, block < n / length && y >= -rise);
    }
    return Slot(block, rise, row, block < n / length && row < n - rise);
}
fn index_of(length: i32, block: i32, rise: i32, row: i32) -> i32 {
    let rows = i32(level.n) + length;
    return (block * (2 * length + 1) + rise + length) * rows + select(row, row + rows, row < 0);
}
// A ray that misses the grid is empty and is not stored.
fn ray_at(length: i32, block: i32, rise: i32, row: i32) -> Ray {
    if max(row, row + rise) < 0 || min(row, row + rise) >= i32(level.n) {
        return Ray(vec3f(0.0), vec3f(0.0), vec3f(1.0));
    }
    return unpack_ray(rays[index_of(length, block, rise, row)]);
}
fn cone(length: i32, rise: i32) -> f32 {
    return table[2 * (length - 1) + i32(firstTrailingBit(u32(length))) + rise + length].x;
}

// Half of a leaf ray: the light it sends out of either end, what it lets through, and
// how much light a unit of emission in it sends.
struct Half { light: vec3f, through: vec3f, reach: vec3f }
fn cell_index(column: i32, row: i32) -> i32 {
    let n = i32(level.n);
    return select(row * n + column, column * n + row, level.orientation == 1u);
}
fn half_at(column: i32, row: i32, chord: f32) -> Half {
    if row < 0 || row >= i32(level.n) {
        return Half(vec3f(0.0), vec3f(1.0), vec3f(chord));
    }
    let i = cell_index(column, row);
    let sigma = matter[i].sigma.rgb;
    let depth = sigma * chord;
    let through = exp(-depth);
    let reach = select((1.0 - through) / max(sigma, vec3f(1e-9)), chord * (1.0 - 0.5 * depth), depth < vec3f(1e-3));
    return Half(emission[i].rgb * reach, through, reach);
}

@compute @workgroup_size(64) fn leaves(@builtin(global_invocation_id) id: vec3u) {
    let s = slot_of(id.x, 1);
    if !s.live { return; }
    let chord = 0.5 * LEAF[abs(s.rise)];
    let x = half_at(s.block, s.row, chord);
    let y = half_at(s.block, s.row + s.rise, chord);
    rays_out[id.x] = pack_ray(Ray(y.light + y.through * x.light, x.light + x.through * y.light, x.through * y.through));
}

// Join two rays of half the length. An odd rise cannot split evenly, so it averages
// the two nearest ways.
@compute @workgroup_size(64) fn merge_up(@builtin(global_invocation_id) id: vec3u) {
    let length = i32(level.length);
    let s = slot_of(id.x, length);
    if !s.live { return; }
    let part = length / 2;
    let bend = s.rise & 1;
    var sum = Ray(vec3f(0.0), vec3f(0.0), vec3f(0.0));
    for (var way = -bend; way <= bend; way += 2) {
        let a = (s.rise - way) / 2;
        let x = ray_at(part, 2 * s.block, a, s.row);
        let y = ray_at(part, 2 * s.block + 1, s.rise - a, s.row + a);
        sum.front += y.front + y.through * x.front;
        sum.back += x.back + x.through * y.back;
        sum.through += x.through * y.through;
        if bend == 0 { break; }
    }
    let w = 1.0 / f32(1 + bend);
    rays_out[id.x] = pack_ray(Ray(sum.front * w, sum.back * w, sum.through * w));
}

// The light arriving at both ends of a ray. The longest rays meet the outside.
// Stored values are scaled by the number of rises, to keep 16-bit precision.
fn arriving(length: i32, block: i32, rise: i32, row: i32) -> Adjoint {
    let n = i32(level.n);
    if length == n {
        let at = 2 * (2 * n - 1) + i32(firstTrailingBit(u32(2 * n)))
            + (i32(level.orientation) * (2 * n + 1) + rise + n) * 2;
        return Adjoint(table[at].rgb, table[at + 1].rgb);
    }
    let p = adjoints[index_of(length, block, rise, row)];
    let mid = unpack2x16float(p[1]);
    let scale = 1.0 / f32(2 * length + 1);
    return Adjoint(vec3f(unpack2x16float(p[0]), mid.x) * scale, vec3f(mid.y, unpack2x16float(p[2])) * scale);
}

@compute @workgroup_size(64) fn merge_down(@builtin(global_invocation_id) id: vec3u) {
    let length = i32(level.length);
    let s = slot_of(id.x, length);
    if !s.live { return; }
    let parent = 2 * length;
    let second = (s.block & 1) == 1;
    var front = vec3f(0.0);
    var back = vec3f(0.0);
    for (var way = -1; way <= 1; way++) {
        let rise = 2 * s.rise + select(way, -way, second);
        if abs(rise) > parent { continue; }
        let other = rise - s.rise;
        if abs(other) > length { continue; }
        let w = select(0.5, 1.0, way == 0);
        let pairs = cone(parent, rise);
        if second {
            let m = arriving(parent, s.block / 2, rise, s.row - other);
            let x = ray_at(length, s.block - 1, other, s.row - other);
            front += w * m.front;
            back += w * (pairs * x.front + x.through * m.back);
        } else {
            let m = arriving(parent, s.block / 2, rise, s.row);
            let y = ray_at(length, s.block + 1, other, s.row + s.rise);
            front += w * (pairs * y.back + y.through * m.front);
            back += w * m.back;
        }
    }
    let scale = f32(2 * length + 1);
    let f = min(front * scale, LARGEST);
    let b = min(back * scale, LARGEST);
    adjoints_out[id.x] = array<u32, 3>(pack2x16float(f.xy), pack2x16float(vec2f(f.z, b.x)), pack2x16float(b.yz));
}

// Light that a half sends to itself, per emission and squared chord.
fn within(depth: vec3f) -> vec3f {
    let d = max(depth, vec3f(1e-4));
    return select((1.0 - (1.0 - exp(-d)) / d) / d, 0.5 - depth / 6.0, depth < vec3f(1e-2));
}

@compute @workgroup_size(8, 8) fn gather(@builtin(global_invocation_id) id: vec3u) {
    let column = i32(id.x);
    let row = i32(id.y);
    let n = i32(level.n);
    if column >= n || row >= n { return; }
    let i = cell_index(column, row);
    var sum = vec3f(0.0);
    for (var rise = -1; rise <= 1; rise++) {
        let chord = 0.5 * LEAF[abs(rise)];
        let own = half_at(column, row, chord);
        let k = cone(1, rise);
        let ahead = arriving(1, column, rise, row);
        let y = half_at(column, row + rise, chord);
        let behind = arriving(1, column, rise, row - rise);
        let x = half_at(column, row - rise, chord);
        sum += own.reach * (k * y.light + y.through * ahead.front + ahead.back
            + behind.front + k * x.light + x.through * behind.back);
        sum += 4.0 * k * emission[i].rgb * chord * chord * within(matter[i].sigma.rgb * chord);
    }
    let before = select(vec3f(0.0), light[i].rgb, level.orientation == 1u);
    light[i] = vec4f(before + sum, 1.0);
}

// Matter passes on part of the light that reaches it, evenly in every direction.
@compute @workgroup_size(64) fn scatter(@builtin(global_invocation_id) id: vec3u) {
    let m = matter[id.x];
    emission_out[id.x] = vec4f(m.lamp.rgb + m.sigma.rgb * m.albedo.rgb * light[id.x].rgb / TAU, 0.0);
}

// The mean radiance around each cell, as a picture that can be sampled smoothly.
@compute @workgroup_size(8, 8) fn publish(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= level.n || id.y >= level.n { return; }
    let v = light[id.y * level.n + id.x].rgb / TAU;
    textureStore(picture, vec2i(id.xy), vec4f(min(v, LARGEST), 1.0));
}
