@group(0) @binding(3) var trail: texture_2d<f32>;
@group(0) @binding(6) var<storage,read> deposits: array<u32>;
fn sample_trail(p:vec2i,n:vec2i)->f32 { return textureLoad(trail,(p+n)%n,0).g; }
@fragment fn fs_main(@builtin(position) pos:vec4f)->@location(0) vec4f {
    let p=vec2i(pos.xy);
    let n=vec2i(textureDimensions(trail));
    let x=vec2i(1,0);
    let y=vec2i(0,1);
    let sides = sample_trail(p+x,n)+sample_trail(p-x,n)+sample_trail(p+y,n)+sample_trail(p-y,n);
    let diffused=0.4*sample_trail(p,n)+0.15*sides;
    let hits=f32(deposits[p.y*n.x+p.x]);
    let v=clamp(diffused*(1.0-decay)+hits*0.23,0.0,1.0);
    return vec4f(v*v, v, 0.82*sqrt(v)*(1.0-0.6*v),1.0);
}
