struct Visual {
    beat: f32, zoom: f32, roll: f32, feedback: f32,
    gates: vec4f, pitch: vec4f,
    word: u32, frame: u32, width: f32, height: f32,
}
@group(0) @binding(0) var<uniform> u: Visual;
const PI = 3.14159265359;
const TAU = 6.28318530718;
fn rot(p:vec2f, a:f32) -> vec2f {
    return vec2f(p.x*cos(a)-p.y*sin(a),p.x*sin(a)+p.y*cos(a));
}
fn hash(x:u32) -> f32 {
    var n = (x ^ seed)*0x9e3779b9u;
    n = (n ^ (n>>16u))*0x7feb352du;
    n = (n ^ (n>>15u))*0x846ca68bu;
    return f32((n ^ (n>>16u))>>8u)/16777216.0;
}
fn palette(x:f32) -> vec3f {
    let v = clamp(x,0.0,1.0);
    let a = mix(vec3f(0.005,0.008,0.025),vec3f(0.025,0.52,0.55),smoothstep(0.03,0.63,v));
    return mix(a,vec3f(1.0,0.78,0.37),smoothstep(0.52,1.0,v));
}
@vertex fn vs_main(@builtin(vertex_index) i:u32) -> @builtin(position) vec4f {
    let corner=vec2f(f32((i<<1u)&2u),f32(i&2u));
    return vec4f(corner*2.0-1.0,0.0,1.0);
}
