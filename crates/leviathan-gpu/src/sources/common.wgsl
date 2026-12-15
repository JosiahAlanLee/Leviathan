// Shared 64-byte visual ABI. The graph injects typed constants on Apply.
struct Visual {
    beat: f32, zoom: f32, roll: f32, feedback: f32,
    gates: vec4f, pitch: vec4f,
    word: u32, frame: u32, width: f32, height: f32,
}
@group(0) @binding(0) var<uniform> u: Visual;
const TAU = 6.28318530718;
fn rotate(p: vec2f, angle: f32) -> vec2f {
    let c = cos(angle);
    let s = sin(angle);
    return vec2f(c*p.x-s*p.y,s*p.x+c*p.y);
}
fn size() -> vec2f {
    return max(vec2f(1.0),vec2f(u.width,u.height));
}
fn magnification() -> f32 {
    return scale * exp2(u.zoom);
}
fn clock() -> f32 {
    return rate * (f32(u.frame)/60.0);
}
fn phase() -> f32 {
    return offset + 0.1*clamp(u.pitch.x,-5.0,5.0);
}
fn accent(rgb: vec3f) -> vec4f {
    return vec4f(rgb * (vec3f(1.0) + 0.55*u.gates.xyw),1.0);
}
