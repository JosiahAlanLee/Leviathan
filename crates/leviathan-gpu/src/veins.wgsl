// Draws what `veins.rs` grew: veins that lengthen and thicken, glowing tips, and
// signals running out from the roots. Everything follows from the song's position.
@group(0) @binding(8) var growth_image: texture_2d_array<f32>;
@group(0) @binding(2) var linear_filter: sampler;

@vertex fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let p = vec2f(f32((i<<1u)&2u),f32(i&2u));
    return vec4f(p*2.0-1.0,0.0,1.0);
}
struct Vein { edge: f32, time: f32, radius: f32, lane: u32 }

fn vein_at(uv: vec2f, grown: f32) -> Vein {
    let s = textureSampleLevel(growth_image,linear_filter,uv,0,0.0);
    let cells = vec2i(textureDimensions(growth_image));
    let at = clamp(vec2i(uv*vec2f(cells)),vec2i(0),cells-1);
    // A vein starts as a hair and thickens as more grows beyond it.
    let age = max(grown-s.y,0.0);
    let thick = pow(clamp(age*2.2,0.0,1.0),1.0/3.0);
    return Vein(s.x+s.z*(1.0-thick)+select(0.0,1.0,s.y>grown),s.y,s.z,u32(textureLoad(growth_image,at,0,0).w));
}
fn gate(lane: u32) -> f32 { return clamp(u.gates[lane&3u],0.0,1.0); }
fn linear_rgb(c: vec3f) -> vec3f { return pow(c,vec3f(2.2)); }

@fragment fn fs_main(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let aspect = size().x/size().y;
    let p = rotate((pos.xy-0.5*size())/size().y,-u.roll)/magnification();
    let uv = p/vec2f(aspect,1.0)+0.5;
    if any(uv<vec2f(0.0)) || any(uv>vec2f(1.0)) { return vec4f(0.0,0.0,0.0,1.0); }
    var grown = held;
    var alive = 1.0;
    if growing > 0u {
        var t = max(u.beat,0.0)/beats;
        if growing == 2u {
            t = fract(t);
            // Fade before starting again.
            alive = 1.0-smoothstep(0.9,0.99,t);
            t /= 0.8;
        }
        grown = 1.02*min(t,1.0);
    }
    let vein = vein_at(uv,grown);
    let ground = textureSampleLevel(growth_image,linear_filter,uv,1,0.0);
    let pixel = 1.0/(size().y*magnification());
    let line = 1.0-smoothstep(-pixel,pixel,vein.edge);
    // Ground follows the veins a little later.
    let there = smoothstep(-pixel,pixel,ground.y)*smoothstep(-0.01,0.05,grown-ground.x);

    let halo = exp(-max(vein.edge,0.0)*160.0);
    let tip = exp(-max(grown-vein.time,0.0)*45.0)*select(1.0,0.0,grown>=1.0);
    let wave = pow(0.5+0.5*cos(TAU*(vein.time*waves-u.beat/every)),14.0);
    let strength = signals*wave*(1.0-by_gate+by_gate*gate(vein.lane))+1.2*signals*tip;
    let colour = linear_rgb(select(signal_a,signal_b,(vein.lane&1u)==1u));
    let glow = colour*strength*(line+0.12*halo*halo)*select(0.0,1.0,vein.edge<0.5);

    if show == 1u { return vec4f(pow(clamp(glow*alive,vec3f(0.0),vec3f(1.0)),vec3f(1.0/2.2)),1.0); }
    var rgb = linear_rgb(tissue)*(0.8+0.25*ground.z)*there;
    if show == 2u {
        rgb = mix(rgb,linear_rgb(vessel),line);
        return vec4f(pow(rgb*alive,vec3f(1.0/2.2)),1.0);
    }
    // Veins stand up from the ground and are lit from the upper left.
    let e = 1.5*pixel;
    let rise = vec2f(vein_at(uv+vec2f(e/aspect,0.0),grown).edge-vein_at(uv-vec2f(e/aspect,0.0),grown).edge,
        vein_at(uv+vec2f(0.0,e),grown).edge-vein_at(uv-vec2f(0.0,e),grown).edge)/(2.0*e);
    let slope = clamp(rise,vec2f(-1.0),vec2f(1.0))*exp(-abs(vein.edge+0.3*vein.radius)*300.0);
    let shade = 1.0+0.75*dot(slope,vec2f(-0.6,-0.8));
    let thin = 0.55+0.45*smoothstep(0.0,0.1,ground.y);
    rgb = mix(rgb*thin*(1.0-0.35*halo),linear_rgb(vessel),line)*shade;
    rgb = (rgb+1.6*glow)*alive;
    return vec4f(pow(1.0-exp(-1.4*rgb),vec3f(1.0/2.2)),1.0);
}
