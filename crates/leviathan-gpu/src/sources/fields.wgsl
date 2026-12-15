// The selected field is called directly by the generated fragment entry point.
@vertex fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let corner = vec2f(f32((i<<1u)&2u), f32(i&2u));
    return vec4f(corner*2.0-1.0,0.0,1.0);
}

fn coordinates(pixel: vec2f) -> vec2f {
    return rotate((pixel-0.5*size())/size().y, -u.roll)/magnification();
}

fn random(cell: vec2i, salt: u32) -> f32 {
    var n = bitcast<u32>(cell.x)*0x9e3779b9u ^ bitcast<u32>(cell.y)*0x85ebca6bu ^ seed ^ salt;
    n = (n ^ (n>>16u))*0x7feb352du;
    n = (n ^ (n>>15u))*0x846ca68bu;
    return f32((n ^ (n>>16u))>>8u)/16777216.0;
}

fn lattice(p: vec2f) -> f32 {
    let cell = vec2i(floor(p));
    let w = smoothstep(vec2f(0.0),vec2f(1.0),fract(p));
    let a = mix(random(cell,0u),random(cell+vec2i(1,0),0u),w.x);
    let b = mix(random(cell+vec2i(0,1),0u),random(cell+vec2i(1,1),0u),w.x);
    return mix(a,b,w.y);
}

fn ink(v: f32) -> vec3f {
    let x = clamp(v,0.0,1.0);
    let cool = mix(vec3f(0.009,0.018,0.045),vec3f(0.035,0.62,0.68),smoothstep(0.04,0.72,x));
    return mix(cool,vec3f(1.0,0.84,0.48),smoothstep(0.56,0.98,x));
}

fn oscillator(p: vec2f,t: f32) -> vec3f {
    return 0.5+0.5*cos(TAU*(p.x*detail-t)+vec3f(-0.95,0.0,0.95));
}
fn rings(p: vec2f,t: f32) -> vec3f {
    return ink(0.5+0.5*cos(TAU*(length(p)*detail-t)));
}
fn grid(p: vec2f,t: f32) -> vec3f {
    let q = abs(fract(p*detail+vec2f(t,0.5*t))-0.5);
    let d = min(q.x,q.y);
    let aa = detail/(size().y*magnification());
    return ink(1.0-smoothstep(0.025,0.025+aa,d));
}
fn noise(p: vec2f,t: f32) -> vec3f {
    return ink(lattice(p*detail+vec2f(t,0.37*t)));
}
fn fractal(p: vec2f,t: f32) -> vec3f {
    var q = p*detail + vec2f(t,0.37*t);
    var v = 0.0;
    var gain = 0.52;
    for(var i=0; i<5; i++) {
        v += gain*lattice(q);
        q = rotate(q,0.72)*2.04 + vec2f(29.0,13.0);
        gain *= 0.5;
    }
    return ink(v);
}
fn voronoi(p: vec2f,t: f32) -> vec3f {
    let q = p*detail;
    var nearest = 9.0;
    var second = 9.0;
    for(var j=-1; j<=1; j++) {
        for(var i=-1; i<=1; i++) {
            let delta = vec2i(i,j);
            let id = vec2i(floor(q))+delta;
            let start = vec2f(random(id,123u),random(id,451u));
            let point = 0.5+0.38*sin(TAU*(start+t*vec2f(0.61,0.47)));
            let d = length(vec2f(delta)+point-fract(q));
            second = min(second,max(d,nearest));
            nearest = min(d,nearest);
        }
    }
    return ink(0.55*nearest + 0.88*exp(-18.0*(second-nearest)));
}

// Signed distances in units of viewport height. A fine outline surrounds a shaded fill.
fn contour(d: f32) -> vec3f {
    let aa = 1.0/(size().y*magnification());
    let inside = 1.0-smoothstep(-aa,aa,d);
    return ink(inside*(0.29-0.9*d)+0.8*(1.0-smoothstep(0.003,0.003+aa,abs(d))));
}
fn circle(p: vec2f,t: f32) -> vec3f {
    return contour(length(p)-0.28-0.06*sin(TAU*t));
}
fn box_field(p: vec2f,t: f32) -> vec3f {
    let q = abs(rotate(p,t*TAU))-vec2f(0.31,0.18);
    return contour(length(max(q,vec2f(0.0)))+min(max(q.x,q.y),0.0));
}
fn polygon(p: vec2f,t: f32) -> vec3f {
    let sector = TAU/detail;
    let a = atan2(p.y,p.x+1e-7)-TAU*t;
    let folded = a-sector*round(a/sector);
    let q = vec2f(cos(folded),abs(sin(folded)))*length(p);
    let edge = 0.36*vec2f(cos(0.5*sector),sin(0.5*sector));
    let delta = q-vec2f(edge.x,min(q.y,edge.y));
    return contour(length(delta)*sign(delta.x));
}
fn metaballs(p: vec2f,t: f32) -> vec3f {
    var d = 10.0;
    for(var i=0; i<8; i++) {
        let a = TAU*(random(vec2i(i,0),15u)+t*(0.21+0.04*f32(i)));
        let centre = vec2f(0.49*cos(a),0.29*sin(1.7*a));
        let next = length(p-centre)-0.105;
        let h = max(0.0,0.115-abs(next-d));
        d = min(d,next)-h*h/0.46;
    }
    return contour(d);
}

// Evaluate at the centre of integer cells. The local frequency never depends on time.
fn pixel_clock(pixel: vec2f) -> vec3f {
    let id = floor(pixel/block);
    let p = coordinates((id+0.5)*block);
    var field = p.x;
    if geometry == 1u { field = length(p); }
    if geometry == 2u { field = p.x*p.y*3.0; }
    if geometry == 3u { field = random(vec2i(id),0u)-0.5+p.x; }
    let cycles = phase() + field*detail + clock()*(1.0+spread*field);
    let value = sin(TAU*cycles);
    return select(vec3f(0.012,0.024,0.05),vec3f(1.0,0.79,0.38),value>threshold);
}
