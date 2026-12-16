// Coordinates are centred, in viewport heights. Only the selected operations
// are appended to this module when a user applies the graph.
struct Visual {
    beat: f32, zoom: f32, roll: f32, feedback: f32,
    gates: vec4f, pitch: vec4f,
    word: u32, frame: u32, width: f32, height: f32,
}
@group(0) @binding(0) var<uniform> u: Visual;
@group(0) @binding(1) var primary_image: texture_2d<f32>;
@group(0) @binding(2) var linear_filter: sampler;
@group(0) @binding(4) var auxiliary_image: texture_2d<f32>;
const PI = 3.14159265359;
const TAU = 6.28318530718;

@vertex fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let p = vec2f(f32((i<<1u)&2u), f32(i&2u));
    return vec4f(p*2.0-1.0,0.0,1.0);
}

fn turn(p: vec2f, t: f32) -> vec2f {
    return vec2f(p.x*cos(t)-p.y*sin(t),p.x*sin(t)+p.y*cos(t));
}
fn angle(p: vec2f) -> f32 {
    if all(p==vec2f(0.0)) { return 0.0; }
    return atan2(p.y,p.x);
}
fn kaleidoscope(p: vec2f, segments: f32, spin: f32) -> vec2f {
    let step_angle = TAU/segments;
    let a = abs(fract((angle(p)+spin)/step_angle+0.5)-0.5)*step_angle;
    return length(p)*vec2f(cos(a),sin(a));
}
fn tile(p: vec2f, aspect: vec2f, repeats: vec2f) -> vec2f {
    return (fract(p/aspect*repeats+0.5)-0.5)*aspect;
}
fn pixelate(p: vec2f, cell: f32, size: vec2f) -> vec2f {
    let s = max(1.0,round(cell));
    return ((floor((p*size.y+size*0.5)/s)+0.5)*s-size*0.5)/size.y;
}
fn luma(rgb: vec3f) -> f32 {
    return dot(rgb,vec3f(0.2126,0.7152,0.0722));
}
fn hue(rgb: vec3f, t: f32) -> vec3f {
    let axis = vec3f(0.57735026919);
    return rgb*cos(t) + cross(axis,rgb)*sin(t) + axis*dot(axis,rgb)*(1.0-cos(t));
}
fn dither(rgb: vec3f, pixel: vec2u, levels: f32) -> vec3f {
    let bayer = array<u32,16>(0u,8u,2u,10u,12u,4u,14u,6u,3u,11u,1u,9u,15u,7u,13u,5u);
    let i = (pixel.x%4u)+4u*(pixel.y%4u);
    return floor(rgb*levels + (f32(bayer[i])+0.5)/16.0)/levels;
}
fn over(top: vec4f, bottom: vec4f) -> vec4f {
    let back = bottom.a*(1.0-top.a);
    let alpha = top.a + back;
    return vec4f((top.rgb*top.a+bottom.rgb*back)/max(alpha,0.00001),alpha);
}
fn overlay(a: vec3f,b: vec3f) -> vec3f {
    return select(2.0*a*b,1.0-2.0*(1.0-a)*(1.0-b),a>vec3f(0.5));
}
// W3C compositing blend modes, as p5.js and the canvas use them. The backdrop is
// the primary input, the source the auxiliary; both are clamped to 0-1 first.
fn soft_light(backdrop: vec3f,source: vec3f) -> vec3f {
    let b = clamp(backdrop,vec3f(0.0),vec3f(1.0));
    let s = clamp(source,vec3f(0.0),vec3f(1.0));
    let d = select(sqrt(b),((16.0*b-12.0)*b+4.0)*b,b<=vec3f(0.25));
    return select(b+(2.0*s-1.0)*(d-b),b-(1.0-2.0*s)*b*(1.0-b),s<=vec3f(0.5));
}
fn colour_dodge(backdrop: vec3f,source: vec3f) -> vec3f {
    let b = clamp(backdrop,vec3f(0.0),vec3f(1.0));
    let s = clamp(source,vec3f(0.0),vec3f(1.0));
    let lifted = select(min(vec3f(1.0),b/max(1.0-s,vec3f(0.00001))),vec3f(1.0),s>=vec3f(1.0));
    return select(lifted,vec3f(0.0),b<=vec3f(0.0));
}
fn colour_burn(backdrop: vec3f,source: vec3f) -> vec3f {
    let b = clamp(backdrop,vec3f(0.0),vec3f(1.0));
    let s = clamp(source,vec3f(0.0),vec3f(1.0));
    let sunk = select(1.0-min(vec3f(1.0),(1.0-b)/max(s,vec3f(0.00001))),vec3f(0.0),s<=vec3f(0.0));
    return select(sunk,vec3f(1.0),b>=vec3f(1.0));
}
