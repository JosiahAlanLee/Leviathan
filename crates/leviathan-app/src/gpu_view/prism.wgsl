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
};

@group(0) @binding(0)
var<uniform> u: VisualUniforms;
@group(0) @binding(1)
var prev_tex: texture_2d<f32>;
@group(0) @binding(2)
var prev_sampler: sampler;
@group(1) @binding(0)
var audio_tex: texture_2d<f32>;
@group(1) @binding(1)
var<uniform> audio: AudioUniforms;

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

// Seven modal strings in D Dorian. The DSP supplies energy and signed
// displacements at the sample clock, including decay and bridge transfer.
fn beam(d:f32, w:f32) -> f32 {
    return exp(-abs(d)/w);
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let uv = in.uv;
    let q = uv - 0.5;
    let aspect = u.width / u.height;
    let r = length(q * vec2f(aspect, 1.0));
    let ink = vec3f(0.014,0.024,0.055) + vec3f(0.035,0.084,0.118)*exp(-4.*r*r);
    let cell = floor(uv*vec2f(u.width,u.height)*0.5);
    let grain = fract(52.982 * fract(dot(cell,vec2f(0.06711056,0.00583715))));
    let gold = vec3f(0.96,0.70,0.38);
    var col = ink + gold*(0.23*step(0.996,grain)+0.09*beam(fract(r*6.)-0.5,0.008));
    let i = clamp(i32(floor(uv.x*8.75-0.375)),0,6);
    let x = (f32(i)+0.875)/8.75;
    let data = audio.prism[i];
    var colors = array<vec3f,7>(vec3f(1.,0.042,0.12),vec3f(1.,0.34,0.015),
        vec3f(1.,0.84,0.025),vec3f(0.06,0.93,0.31),vec3f(0.045,0.49,1.),
        vec3f(0.28,0.13,1.),vec3f(0.69,0.14,1.));
    let color = colors[i];
    let top = 0.116+0.25*x-0.052*sin(x*6.28);
    let bottom = 0.887;
    let z = clamp((uv.y-top)/(bottom-top),0.,1.);
    let rail = 0.116+0.25*uv.x-0.052*sin(uv.x*6.28);
    let frame = min(abs(uv.y-rail),abs(uv.y-bottom));
    if abs(q.x)<0.469 {
        col += gold*(0.83*beam(frame-0.006,0.00165)+0.28*beam(frame,0.005));
    }
    let shape = dot(data.yzw, sin(z*3.14159265*vec3f(1.,2.,3.)));
    let dx = (uv.x-x)*aspect;
    let d = dx - aspect*0.047*tanh(shape);
    // Fade the halo before the next string's cell.
    let edge = 1.-smoothstep(0.044,0.057,abs(uv.x-x));
    let lit = data.x;
    let tail = textureSample(prev_tex,prev_sampler,uv).rgb;
    if uv.y>top && uv.y<bottom {
        col += color*edge*(0.25+lit)*(beam(d,0.005)+0.36*beam(d,0.025)+0.12*beam(d,0.066));
        col += mix(color,vec3f(1.),0.59)*beam(d,0.0017)*(0.84+lit);
        let node = fract(z*3.+lit*2.);
        col += color*lit*beam(node-0.5,0.06)*beam(d,0.019);
    }
    let pin = length(vec2f(dx,min(abs(uv.y-top),abs(uv.y-bottom))));
    col *= smoothstep(0.017,0.022,pin);
    col += gold*(beam(pin-0.024,0.002)+0.55*beam(pin-0.018,0.0016));
    col += color*(1.-smoothstep(0.006,0.012,pin)+lit*beam(pin,0.045)*edge);
    col += color*beam(pin-0.04-0.042*(1.-lit),0.002)*lit*0.66*edge;
    return vec4f(max(col,tail*min(0.84,0.42+0.5*u.feedback_norm)),1.);
}
