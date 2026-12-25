// Things to put in the light: lamps, scales and banded stone. Original work, made to
// be read by a Light bus as well as looked at.

// Drifting coloured lamps on black. Each brightens with one of the four gates.
fn lamps(p: vec2f, t: f32) -> vec3f {
    let count = i32(detail);
    let aa = 1.0/(size().y*magnification());
    var glow = vec3f(0.0);
    for(var i=0; i<count; i++) {
        let id = vec2i(i,7);
        // Spread over the picture at first, then each at its own pace.
        let start = vec2f((f32(i)+0.5*random(id,31u))/detail-0.2,random(id,77u));
        let pace = vec2f(0.07+0.09*random(id,5u),0.06+0.11*random(id,9u));
        let centre = vec2f(0.74,0.36)*sin(TAU*vec2f(0.5,1.0)*start+TAU*t*pace-vec2f(0.8,0.0));
        let radius = 0.022+0.02*random(id,13u);
        // Warm and cool in turn, so neighbours differ.
        let turn = random(id,3u)*0.12+select(0.03,0.56,(i&1)==1)+0.11*f32(i%5);
        let colour = 0.55+0.45*cos(TAU*(turn-vec3f(0.0,0.33,0.67)));
        let inside = 1.0-smoothstep(radius-0.006,radius+aa,length(p-centre));
        glow = max(glow,inside*colour*(0.62+0.24*spread*u.gates[i&3]));
    }
    return glow;
}

// Domed cells on a triangular lattice, each with its own colour. Threshold widens the
// gaps between them, and spread varies the colours.
fn scales(p: vec2f, t: f32) -> vec3f {
    let q = p*detail;
    let skew = vec2f(q.x-q.y*0.57735027,q.y*1.15470054);
    let home = vec2i(floor(skew));
    var nearest = 9.0;
    var toward = vec2f(0.0);
    var cell = home;
    var wall = 9.0;
    for(var round_=0; round_<2; round_++) {
        // First the nearest centre, then the distance to the wall it shares.
        for(var j=-1; j<=2; j++) {
            for(var i=-1; i<=2; i++) {
                let id = home+vec2i(i,j);
                let shake = vec2f(random(id,21u),random(id,22u));
                let g = vec2f(id)+0.3*sin(TAU*(shake+t*vec2f(0.17,0.13)));
                let d = vec2f(g.x+0.5*g.y,g.y*0.8660254)-q;
                if round_ == 0 {
                    let r = length(d);
                    if r < nearest { nearest = r; toward = d; cell = id; }
                } else if any(id != cell) {
                    wall = min(wall,dot(0.5*(toward+d),normalize(d-toward)));
                }
            }
        }
    }
    let gap = 0.05+0.2*max(threshold,0.0);
    let dome = smoothstep(gap,gap+0.05,wall)*(0.55+0.45*sqrt(clamp(1.0-nearest*nearest*1.6,0.0,1.0)));
    let turn = 0.55+(random(cell,40u)-0.5)*0.35*spread;
    let colour = 0.74+0.26*cos(TAU*(turn-vec3f(0.0,0.33,0.67)));
    return dome*mix(vec3f(max(colour.r,max(colour.g,colour.b))),colour,0.9);
}

fn cloud(at: vec2f) -> f32 {
    var q = at;
    var v = 0.0;
    var gain = 0.5;
    for(var i=0; i<5; i++) {
        v += gain*lattice(q);
        q = rotate(q,0.61)*2.03+vec2f(17.0,41.0);
        gain *= 0.42;
    }
    return v;
}
// Stone laid down in bands. Density sets how many, and rate lets them creep.
fn agate(p: vec2f, t: f32) -> vec3f {
    let q = p*2.1+vec2f(3.0,8.0);
    let warp = vec2f(cloud(q+vec2f(5.2,1.3)),cloud(q+vec2f(9.7,8.1)));
    let depth = cloud(q+1.1*warp)*detail*1.6+0.4*t;
    // Broad beds of colour, then fine growth lines inside them.
    let bed = lattice(vec2f(depth*1.3,0.5));
    let iron = lattice(vec2f(depth*0.33,7.5));
    var colour = mix(vec3f(0.16,0.035,0.02),vec3f(0.74,0.26,0.10),smoothstep(0.12,0.5,bed));
    colour = mix(colour,vec3f(0.93,0.80,0.68),smoothstep(0.5,0.72,bed)*(0.45+0.55*iron));
    let width = fwidth(depth)*6.0;
    let line = 0.5+0.5*cos(TAU*6.0*depth);
    return colour*(1.0-0.22*line*(1.0-smoothstep(0.3,0.9,width)));
}
