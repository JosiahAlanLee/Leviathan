// SPDX-License-Identifier: BSD-3-Clause
// Shield: a geomantic chart pressed into sand. See docs/shield.md.
// The first unbypassed Shield in Patch Studio publishes its points, step and flaw. The
// tree is worked out here with the same rule as `shield.rs`. Without a Shield it is sand.
struct VisualUniforms {
    beat: f32,
    z_norm: f32,
    roll_rad: f32,
    feedback_norm: f32,
    gate_energy: vec4<f32>,
    pitch_norm: vec4<f32>,
    byte_mask: u32,
    frame_index: u32,
    width: f32,
    height: f32,
};
struct AudioUniforms {
    level: f32,
    low: f32,
    mid: f32,
    high: f32,
    onset: f32,
    reactive: f32,
    _pad0: f32,
    _pad1: f32,
    prism: array<vec4<f32>, 7>,
    /// Points read and heard, step and count heard, flawed line or 99, part of the step.
    shield: vec4<u32>,
};
@group(0) @binding(0) var<uniform> u: VisualUniforms;
@group(0) @binding(1) var prev_tex: texture_2d<f32>;
@group(0) @binding(2) var prev_sampler: sampler;
@group(1) @binding(0) var audio_tex: texture_2d<f32>;
@group(1) @binding(1) var<uniform> audio: AudioUniforms;

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};
@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VertexOut {
    var out: VertexOut;
    let x = f32((idx << 1u) & 2u);
    let y = f32(idx & 2u);
    out.pos = vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
    out.uv = vec2<f32>(x, y);
    return out;
}

// ---- The chart, as in shield.rs. Bit 0 of a figure is its top line.
fn chart(points: u32, flaw: u32) -> array<u32, 16> {
    var c: array<u32, 16>;
    for (var i = 0u; i < 4u; i++) { c[i] = (points >> (4u * i)) & 15u; }
    for (var i = 4u; i < 15u; i++) {
        var f = 0u;
        if i < 8u {
            for (var m = 0u; m < 4u; m++) { f |= ((c[m] >> (i - 4u)) & 1u) << m; }
        } else {
            f = c[2u * (i - 8u)] ^ c[2u * (i - 8u) + 1u];
        }
        if flaw < 44u && flaw / 4u + 4u == i { f ^= 1u << (flaw % 4u); }
        c[i] = f;
    }
    c[15] = c[14] ^ c[0];
    return c;
}

// ---- Layout in picture heights, right to left as the charts are written.
fn centre(i: u32) -> vec2f {
    if i < 8u { return vec2f((3.5 - f32(i)) * 0.205, -0.345); }
    if i < 12u { return vec2f((1.5 - f32(i - 8u)) * 0.41, -0.105); }
    if i < 14u { return vec2f((0.5 - f32(i - 12u)) * 0.82, 0.125); }
    if i == 14u { return vec2f(0.0, 0.352); }
    return vec2f(-0.66, 0.372);
}
fn nearest_figure(p: vec2f) -> u32 {
    if p.y < -0.225 { return u32(clamp(round(3.5 - p.x / 0.205), 0.0, 7.0)); }
    if p.y < 0.01 { return 8u + u32(clamp(round(1.5 - p.x / 0.41), 0.0, 3.0)); }
    if p.y < 0.238 { return select(13u, 12u, p.x > 0.0); }
    return select(15u, 14u, p.x > -0.33);
}
const LINE: f32 = 0.047;
const APART: f32 = 0.031;

fn hash(p: vec2f) -> f32 {
    let q = fract(p * vec2f(0.1031, 0.1130));
    let r = q + dot(q, q.yx + 33.33);
    return fract((r.x + r.y) * r.x * 7.31);
}
fn noise(p: vec2f) -> f32 {
    let i = floor(p);
    let f = p - i;
    let w = f * f * (3.0 - 2.0 * f);
    return mix(mix(hash(i), hash(i + vec2f(1.0, 0.0)), w.x),
        mix(hash(i + vec2f(0.0, 1.0)), hash(i + vec2f(1.0, 1.0)), w.x), w.y);
}
fn segment(p: vec2f, a: vec2f, b: vec2f) -> vec2f {
    let t = clamp(dot(p - a, b - a) / dot(b - a, b - a), 0.0, 1.0);
    return vec2f(length(p - mix(a, b, t)), t);
}

struct Ground {
    figures: array<u32, 16>,
    rotten: array<u32, 16>,
    /// Place in the reading, 0–64.
    at: f32,
    heard: f32,
};
/// How far a figure has been dug. It opens as the reading reaches it, and the wind
/// levels everything over the last two steps.
fn dug(g: ptr<function, Ground>, i: u32, x: f32) -> f32 {
    let open = smoothstep(-0.6, 0.5, (*g).at * 0.25 - f32(i));
    let wind = smoothstep(62.0, 64.0, (*g).at) * 2.6 - 1.2;
    return open * smoothstep(-0.12, 0.12, x - wind) * (*g).heard;
}
/// The nearest pit of a figure: offset from its middle, and its line.
fn pit(figure: u32, i: u32, p: vec2f) -> vec3f {
    let q = p - centre(i);
    let line = clamp(round(q.y / LINE + 1.5), 0.0, 3.0);
    let single = ((figure >> u32(line)) & 1u) == 1u;
    let x = select(abs(q.x) - APART, q.x, single);
    return vec3f(x, q.y - (line - 1.5) * LINE, line);
}
fn height_at(g: ptr<function, Ground>, p: vec2f) -> f32 {
    // Two turned layers, so no straight cell edges show in the ripples.
    let a = vec2f(p.x * 0.80 - p.y * 0.60, p.x * 0.60 + p.y * 0.80);
    let b = vec2f(p.x * 0.28 + p.y * 0.96, p.y * 0.28 - p.x * 0.96);
    let warp = 0.65 * noise(a * 3.1 + 7.0) + 0.35 * noise(b * 6.7 + 3.0);
    let bank = 0.6 * noise(a * 1.9 + 11.0) + 0.4 * noise(b * 3.7 + 5.0);
    var h = 0.0050 * sin(p.y * 74.0 + p.x * 17.0 + warp * 12.0) * smoothstep(0.30, 0.72, bank);
    h += 0.004 * noise(a * 24.0);
    let i = nearest_figure(p);
    let amount = dug(g, i, p.x);
    if amount <= 0.0 { return h; }
    let q = p - centre(i);
    // Every pit whose rim can reach here, so neighbouring rims meet without a seam.
    for (var line = 0u; line < 4u; line++) {
        let bit = 1u << line;
        let single = ((*g).figures[i] & bit) != 0u;
        let rot = select(0.0, 1.0, ((*g).rotten[i] & bit) != 0u);
        let ragged = 1.0 + rot * 0.55 * (noise(p * 95.0) - 0.4);
        let x = select(abs(q.x) - APART, q.x, single);
        let r = length(vec2f(x, q.y - (f32(line) - 1.5) * LINE)) * ragged / 0.0185;
        h += amount * (0.0055 * exp(-9.0 * (r - 1.10) * (r - 1.10)) - 0.022 * max(1.0 - r, 0.0));
    }
    return h;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    var g: Ground;
    let points = audio.shield.x & 0xffffu;
    let place = audio.shield.y & 0xffu;
    let truth = chart(points, 99u);
    g.figures = chart(points, audio.shield.z);
    for (var k = 0u; k < 16u; k++) { g.rotten[k] = g.figures[k] ^ truth[k]; }
    let part = bitcast<f32>(audio.shield.w);
    g.at = f32(place % 64u) + part;
    g.heard = select(1.0, 0.0, place == 64u);

    let p = (in.uv - 0.5) * vec2f(u.width / u.height, 1.0);
    let e = 0.0016;
    let h = height_at(&g, p);
    let slope = vec2f(height_at(&g, p + vec2f(e, 0.0)) - h, height_at(&g, p + vec2f(0.0, e)) - h) / e;
    let normal = normalize(vec3f(-slope, 1.0));
    let turn = -2.45 + u.roll_rad * 0.5;
    let moon = normalize(vec3f(cos(turn), sin(turn), 0.62));
    let lit = pow(max(dot(normal, moon), 0.0), 1.35);

    let grain = hash(floor(in.pos.xy)) - 0.5;
    var sand = mix(vec3f(0.030, 0.034, 0.080), vec3f(0.78, 0.58, 0.42), lit);
    sand *= 1.0 + 0.30 * grain * (1.0 + 0.8 * audio.low * audio.reactive);
    sand *= 1.0 - 0.52 * smoothstep(0.45, 1.05, length(p * vec2f(0.72, 1.0)));

    let reading = u32(g.at) / 4u;
    let line = u32(g.at) % 4u;
    let i = nearest_figure(p);
    let d = pit(g.figures[i], i, p);
    let open = dug(&g, i, p.x);
    let far = length(d.xy);
    let inside = 1.0 - smoothstep(0.004, 0.0185, far);
    var glow = vec3f(0.0);
    let amber = vec3f(1.0, 0.50, 0.13);
    let mould = vec3f(0.18, 0.95, 0.62);

    // The line being read. A double line answers twice.
    let single = ((g.figures[reading] >> line) & 1u) == 1u;
    var tap = exp(-5.0 * part);
    if !single && part > 0.5 { tap = exp(-10.0 * (part - 0.5)); }
    if i == reading {
        let here = select(0.0, 1.0, u32(d.z) == line);
        let past = select(0.0, 1.0, u32(d.z) < line);
        glow += amber * inside * (0.34 + 0.45 * past + here * (0.5 + 1.5 * tap));
        glow += amber * here * tap * 0.20 * exp(-far * 42.0);
        // The antlion in the pit. Its jaws shut on the tap.
        let gape = 0.0075 * (1.0 - 0.8 * tap);
        let jaw = abs(length(vec2f(abs(d.x) - gape * 0.4, d.y * 0.8 - 0.002)) - 0.0068);
        let teeth = (1.0 - smoothstep(0.0008, 0.0022, jaw)) * step(gape * 0.45, abs(d.x)) * step(d.y, 0.0065);
        glow = mix(glow, vec3f(0.03, 0.012, 0.02), here * teeth);
    }
    // What it is being made from: one line of every mother, or two parents.
    var source = false;
    if reading >= 4u && reading < 8u { source = i < 4u && u32(d.z) == reading - 4u; }
    if reading >= 8u && reading < 15u { source = i / 2u == reading - 8u && u32(d.z) == line; }
    if reading == 15u { source = (i == 14u || i == 0u) && u32(d.z) == line; }
    if source { glow += vec3f(0.30, 0.42, 1.0) * inside * (0.35 + 0.6 * tap); }

    glow *= open;

    // Roots from parents to child, with the sum running down them.
    for (var k = 8u; k < 15u; k++) {
        let grown = clamp((g.at * 0.25 - f32(k) + 0.6) * 1.4, 0.0, 1.0) * dug(&g, k, p.x);
        if grown <= 0.0 { continue; }
        let to = centre(k) - vec2f(0.0, LINE * 2.05);
        for (var side = 0u; side < 2u; side++) {
            let start = centre(2u * (k - 8u) + side) + vec2f(0.0, LINE * 2.1);
            let sway = vec2f(noise(p * 21.0 + f32(k)) - 0.5, noise(p * 19.0 - f32(k)) - 0.5) * 0.020;
            let s = segment(p + sway, start, to);
            let shown = 1.0 - smoothstep(grown - 0.02, grown + 0.02, s.y);
            let root = 1.0 - smoothstep(0.0010, 0.0034, s.x);
            let ill = select(0.0, 1.0, (g.rotten[k] & g.rotten[2u * (k - 8u) + side]) != 0u);
            sand = mix(sand, mix(vec3f(0.13, 0.075, 0.07), mould * 0.42, ill), root * shown * 0.9);
            if k == reading {
                glow += amber * root * exp(-pow((s.y - fract(g.at)) * 9.0, 2.0)) * 0.9;
            }
        }
    }

    // The judge's verdict: a ring that is only whole when the count is even.
    let judge = length(p - centre(14u)) - 0.121;
    let done = smoothstep(56.0, 60.0, g.at) * dug(&g, 14u, p.x);
    let broken = f32(countOneBits(g.figures[14]) & 1u);
    let angle = atan2(p.y - centre(14u).y, p.x - centre(14u).x);
    let gap = mix(1.0, step(0.35, noise(vec2f(angle * 4.0, u.beat * 0.5))), broken);
    glow += mix(amber, mould, broken) * done * gap * (0.7 * exp(-abs(judge) * 420.0) + 0.10 * exp(-abs(judge) * 45.0));

    // Mould on every line that a flaw has changed.
    let rot = f32((g.rotten[i] >> u32(d.z)) & 1u) * open;
    let spore = smoothstep(0.52, 0.75, noise(p * 120.0)) * exp(-far * 50.0);
    glow = mix(glow, mould * (0.55 * inside + 0.8 * spore), rot);

    glow *= g.heard;

    // While it listens, your sixteen points arrive one at a time, right to left.
    let hearing = 1.0 - g.heard;
    let k = clamp(round(7.5 - p.x / 0.092), 0.0, 15.0);
    let slot = p - vec2f((7.5 - k) * 0.092, 0.0);
    let mark = f32((audio.shield.x >> (16u + u32(k))) & 1u);
    let come = select(0.0, hearing, u32(k) < audio.shield.y >> 8u);
    let size = mix(0.0035, 0.015, mark);
    glow += amber * come * (1.0 - smoothstep(size * 0.5, size, length(slot))) * (0.55 + 0.3 * mark);

    let colour = sand + glow;
    return vec4f(colour / (1.0 + 0.22 * colour), 1.0);
}
