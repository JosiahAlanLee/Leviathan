struct Visual {
    beat: f32, zoom: f32, roll: f32, feedback: f32,
    gates: vec4f, pitch: vec4f,
    word: u32, frame: u32, width: f32, height: f32,
}
@group(0) @binding(0) var<uniform> u: Visual;
@group(0) @binding(1) var image: texture_2d<f32>;
@group(0) @binding(3) var history: texture_2d<f32>;

@vertex fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let corner = vec2f(f32((i<<1u)&2u),f32(i&2u));
    return vec4f(corner*2.0-1.0,0.0,1.0);
}
fn size() -> vec2i { return vec2i(textureDimensions(image)); }
fn read_at(p: vec2i) -> vec4f {
    return textureLoad(image,clamp(p,vec2i(0),size()-1),0);
}
fn luma(c: vec3f) -> f32 { return dot(c,vec3f(0.2126,0.7152,0.0722)); }
fn noise(p: vec2i, salt: u32) -> f32 {
    var n = bitcast<u32>(p.x)*0x9e3779b9u ^ bitcast<u32>(p.y)*0x85ebca6bu ^ seed ^ salt;
    n = (n ^ (n>>16u))*0x7feb352du;
    n = (n ^ (n>>15u))*0x846ca68bu;
    return f32((n ^ (n>>16u))>>8u)/16777216.0;
}
