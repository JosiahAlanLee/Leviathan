// Clamp borders. Radius is tap spacing in pixels, not a changing loop bound.
fn filtered(p: vec2i) -> vec3f {
    let x = vec2i(radius,0);
    let y = vec2i(0,radius);
    let a = read_at(p-x-y).rgb;
    let b = read_at(p-y).rgb;
    let c = read_at(p+x-y).rgb;
    let d = read_at(p-x).rgb;
    let e = read_at(p).rgb;
    let f = read_at(p+x).rgb;
    let g = read_at(p-x+y).rgb;
    let h = read_at(p+y).rgb;
    let i = read_at(p+x+y).rgb;
    let blur = (a+c+g+i+2.0*(b+d+f+h)+4.0*e)/16.0;
    let dx = luma(c+2.0*f+i-a-2.0*d-g);
    let dy = luma(g+2.0*h+i-a-2.0*b-c);
    let grad = vec2f(dx,dy)*0.25;
    return FILTER_EXPRESSION;
}
fn bright(p: vec2i) -> vec3f {
    let rgb = read_at(p).rgb;
    return rgb*smoothstep(threshold,threshold+0.1,luma(rgb));
}
fn bloom(p: vec2i) -> vec3f {
    let x = vec2i(radius,0);
    let y = vec2i(0,radius);
    let taps = bright(p-x-y)+bright(p+x-y)+bright(p-x+y)+bright(p+x+y)
        +2.0*(bright(p-x)+bright(p+x)+bright(p-y)+bright(p+y))+4.0*bright(p);
    return read_at(p).rgb+taps/16.0;
}
