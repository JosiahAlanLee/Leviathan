// Draw 2048 connected segments as narrow screen-space ribbons. Each axis
// sums two independently damped pendulums. Cost scales with curve length.
struct Stroke {
    @builtin(position) position: vec4f,
    @location(0) colour: vec3f,
    @location(1) across: f32,
}
fn pendulums(t: f32) -> vec2f {
    let a = (clock()+phase())*TAU;
    let b = t*TAU;
    let slow = vec2f(sin(2.0*b+a),cos(3.01*b-0.62*a));
    let fast = vec2f(sin(b*detail-0.8*a),sin(b*(detail+1.037)+a));
    let p = slow*0.27*exp(-0.045*t)+fast*0.17*exp(-0.11*t);
    return rotate(p,u.roll)*magnification()*size().y;
}
@vertex fn vs_main(@builtin(vertex_index) i: u32) -> Stroke {
    let k = i%6u;
    let t = f32(i/6u)/128.0;
    let a = pendulums(t);
    let b = pendulums(t+1.0/128.0);
    let delta = b-a;
    let normal = vec2f(-delta.y,delta.x)/max(length(delta),0.0001);
    let side = select(-1.0,1.0,k==1u || k==4u || k==5u);
    let p = select(a,b,k==2u || k==3u || k==5u) + normal*side*max(1.25,size().y/380.0);
    var out: Stroke;
    out.position = vec4f(2.0*p/size(),0.0,1.0);
    out.colour = mix(vec3f(0.98,0.65,0.22),vec3f(0.08,0.71,0.87),t/16.0);
    out.across = side;
    return out;
}
@fragment fn fs_main(in: Stroke) -> @location(0) vec4f {
    return accent(in.colour*(1.0-smoothstep(0.42,1.0,abs(in.across))));
}
