// Separate luminance and chroma so tape smear preserves high-frequency detail.
fn yiq(p: vec2i) -> vec3f {
    let rgb = read_at(p).rgb;
    return vec3f(dot(rgb,vec3f(0.299,0.587,0.114)),
        dot(rgb,vec3f(0.596,-0.274,-0.322)),dot(rgb,vec3f(0.211,-0.523,0.312)));
}
fn decode_yiq(v: vec3f) -> vec3f {
    return vec3f(dot(v,vec3f(1.0,0.956,0.621)),dot(v,vec3f(1.0,-0.272,-0.647)),
        dot(v,vec3f(1.0,-1.106,1.703)));
}
fn bleed(p: vec2i) -> vec3f {
    let x = vec2i(radius,0);
    let v = yiq(p);
    let colour = (v.yz+2.0*yiq(p-x).yz+yiq(p-2*x).yz)*0.25;
    return decode_yiq(vec3f(v.x,colour));
}
fn ringing(p: vec2i) -> vec3f {
    let x = vec2i(radius,0);
    return read_at(p).rgb+vec3f(0.38*(yiq(p-x).x-yiq(p-2*x).x));
}
fn tape(p: vec2i) -> vec3f {
    let row = f32(p.y)/f32(size().y);
    let tick = f32(u.frame%3600u);
    let line = noise(vec2i(p.y,0),u.frame);
    let roll = fract(row-tick/180.0);
    let band = 1.0-smoothstep(0.0,0.065,abs(roll-0.5));
    let head = smoothstep(0.90,0.99,row);
    let wobble = sin(row*14.0+tick*0.09);
    let shift = f32(radius)*((line-0.5)*0.8+wobble+band*(line+1.0)*4.0+head*(line-0.7)*12.0);
    let src = p+vec2i(i32(round(shift)),0);
    let signal = bleed(src)+0.45*(ringing(src)-read_at(src).rgb);
    let grit = (noise(p,u.frame)-0.5)*(0.055+0.36*band+0.62*head);
    let dropout = noise(vec2i(p.x/48,p.y),u.frame+97u)>0.994;
    return signal+grit+select(0.0,0.44,dropout);
}
fn crt(p: vec2i) -> vec3f {
    let dims = vec2f(size());
    let uv = (vec2f(p)+0.5)/dims-0.5;
    let bend = uv*(1.0+dot(uv,uv)*0.025*f32(radius));
    if any(abs(bend)>vec2f(0.5)) {return vec3f(0.0);}
    let q = vec2i((bend+0.5)*dims);
    var triad = vec3f(0.76);
    triad[p.x%3]=1.19;
    return read_at(q).rgb*triad*select(1.0,0.63,p.y%2==1)*(1.0-0.6*dot(uv,uv));
}
