// History wraps at both axes. Alpha is zero only before the first step.
fn prev(p: vec2i) -> vec4f {
    let n = size();
    return textureLoad(history,(p+n)%n,0);
}
fn mask(p: vec2i) -> f32 { return step(threshold,luma(read_at(p).rgb)); }

fn initial(p: vec2i) -> f32 {
    if from_input { return mask(p); }
    if reaction {
        // Jitter one compact reagent island per 36 x 36 region.
        let cell = p/36;
        let c = vec2f(noise(cell,31u),noise(cell,91u))*20.0+8.0;
        return 1.0-step(5.0,distance(vec2f(p%36),c));
    }
    return step(0.69,noise(p,73u));
}

// Store (1-A,B) to keep the unreacted background dark. The third
// channel is a visual accent and never enters the next integration.
fn reagents(p: vec2i) -> vec2f {
    let state = prev(p);
    return vec2f(1.0-state.r,state.g);
}
fn paint(ab: vec2f) -> vec4f {
    let v = clamp(ab,vec2f(0.0),vec2f(1.0));
    return vec4f(1.0-v.x,v.y,clamp(3.6*v.y-0.4*(1.0-v.x),0.0,1.0),1.0);
}
fn gray_scott(p: vec2i) -> vec4f {
    if prev(p).a<0.5 {
        let s = initial(p);
        return paint(vec2f(1.0-0.65*s,0.5*s));
    }
    let ab = reagents(p);
    let x = vec2i(1,0);
    let y = vec2i(0,1);
    let sides = reagents(p-x)+reagents(p+x)+reagents(p-y)+reagents(p+y);
    let corners = reagents(p-x-y)+reagents(p+x-y)+reagents(p-x+y)+reagents(p+x+y);
    let lap = sides*0.2+corners*0.05-ab;
    let exchange = ab.x*ab.y*ab.y;
    let change = vec2f(feed*(1.0-ab.x)-exchange,exchange-(feed+kill)*ab.y);
    let next = ab+vec2f(1.0,0.5)*lap+change;
    return paint(mix(next,vec2f(0.35,0.5),drive()*injection*mask(p)));
}

// R marks firing cells, G marks the refractory state in Brian's Brain.
fn automaton(p: vec2i) -> vec4f {
    let old = prev(p);
    if old.a<0.5 { let s = initial(p); return vec4f(s,0.0,s,1.0); }
    var neighbours = 0;
    for(var j = -1; j<=1; j++) {
        for(var i = -1; i<=1; i++) {
            if i!=0 || j!=0 { neighbours+=i32(prev(p+vec2i(i,j)).r>0.5); }
        }
    }
    var alive = neighbours==3 || (old.r>0.5 && neighbours==2);
    var resting = 0.0;
    if brain {
        alive = old.r<0.5 && old.g<0.5 && neighbours==2;
        resting = old.r;
    }
    let excite = noise(p,u.frame)<drive()*injection*mask(p);
    let s = select(0.0,1.0,alive || (excite && resting<0.5));
    return vec4f(s,resting,max(s,resting*0.65),1.0);
}
