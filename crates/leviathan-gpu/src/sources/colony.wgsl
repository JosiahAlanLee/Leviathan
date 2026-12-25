// Draws a life that the app's `colony/life.rs` worked out, at any moment of it.
@group(0) @binding(8) var life_image: texture_2d_array<f32>;
@vertex fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let p = vec2f(f32((i<<1u)&2u),f32(i&2u));
    return vec4f(p*2.0-1.0,0.0,1.0);
}
struct Cell { at: vec2f, r: f32, kind: u32, was: u32, stage: f32, glow: f32, angle: f32, line: f32, here: bool }

fn cell_at(id: i32, step: i32, part: f32) -> Cell {
    let a0 = textureLoad(life_image,vec2i(3*id,step),0,0);
    let a1 = textureLoad(life_image,vec2i(3*id+1,step),0,0);
    let a2 = textureLoad(life_image,vec2i(3*id+2,step),0,0);
    let next = min(step+1,STEPS);
    let b0 = textureLoad(life_image,vec2i(3*id,next),0,0);
    let b1 = textureLoad(life_image,vec2i(3*id+1,next),0,0);
    let b2 = textureLoad(life_image,vec2i(3*id+2,next),0,0);
    var turn = b2.x-a2.x;
    turn -= TAU*round(turn/TAU);
    return Cell(mix(a0.xz+a0.yw,b0.xz+b0.yw,part),mix(a1.x,b1.x,part),u32(b1.y),u32(a1.y),
        mix(a1.z,b1.z,part),mix(a1.w,b1.w,part),a2.x+turn*part,b2.y,a2.w+b2.w>0.5);
}

fn hash(p: vec2f, salt: f32) -> f32 {
    var n = bitcast<u32>(i32(p.x))*0x9e3779b9u ^ bitcast<u32>(i32(p.y))*0x85ebca6bu ^ u32(salt*65535.0);
    n = (n ^ (n>>16u))*0x7feb352du;
    n = (n ^ (n>>15u))*0x846ca68bu;
    return f32((n ^ (n>>16u))>>8u)/16777216.0;
}
fn grain(p: vec2f, salt: f32) -> f32 {
    let i = floor(p);
    let w = smoothstep(vec2f(0.0),vec2f(1.0),p-i);
    return mix(mix(hash(i,salt),hash(i+vec2f(1.0,0.0),salt),w.x),mix(hash(i+vec2f(0.0,1.0),salt),hash(i+vec2f(1.0,1.0),salt),w.x),w.y);
}
// Distance to the nearest of a scatter of dots.
fn dots(p: vec2f, salt: f32) -> f32 {
    let i = floor(p);
    var near = 9.0;
    for(var y=-1; y<=1; y++) { for(var x=-1; x<=1; x++) {
        let c = i+vec2f(f32(x),f32(y));
        near = min(near,length(c+vec2f(0.2+0.6*hash(c,salt),0.2+0.6*hash(c,salt+0.5))-p));
    } }
    return near;
}
fn weather(q: f32) -> f32 {
    return storm*min(clamp((q-storm_from)/0.04+0.5,0.0,1.0),clamp((storm_until-q)/0.04+0.5,0.0,1.0));
}
fn soft(a: f32, b: f32, x: f32) -> f32 { return smoothstep(a,b,x); }

// `q` is the place within the cell in radii, turned with it; `e` the distance from its edge.
fn skin(kind: u32, c: Cell, q: vec2f, e: f32, dry: f32) -> vec3f {
    let salt = c.line;
    let ragged = e+0.10*(grain(q*4.0+7.0,salt)-0.5);
    if kind == 2u {
        let husk = mix(vec3f(0.10,0.05,0.015),vec3f(0.42,0.24,0.06),soft(0.05,0.5,ragged));
        return husk*(0.7+0.5*grain(q*7.0,salt));
    }
    var rgb = vec3f(0.018,0.045,0.014);
    let body = soft(0.13,0.2,ragged-0.1*dry);
    if kind == 1u {
        // Two guard cells around a slit that closes when it is dry.
        let s = 1.3*q;
        let wide = (0.17-0.14*dry)*max(1.0-s.x*s.x*2.6,0.0);
        let bean = soft(0.0,0.05,0.80-length(vec2f(s.x,(abs(s.y)-0.5*wide)*1.35)))*soft(0.10,0.16,e);
        rgb = mix(vec3f(0.05,0.15,0.03),vec3f(0.12,0.34,0.06),grain(q*6.0,salt))*body;
        rgb = mix(rgb,vec3f(0.12,0.33,0.05)*(0.6+0.7*soft(0.45,0.15,dots(q*6.0,salt))),bean);
        return mix(rgb,vec3f(0.004,0.008,0.004),soft(0.0,0.03,wide-abs(s.y))*soft(0.0,0.05,0.66-abs(s.x)));
    }
    let bead = soft(0.42,0.3,dots(q*4.6,salt));
    rgb = mix(rgb,mix(vec3f(0.095,0.20,0.05),vec3f(0.045,0.29,0.02),bead)*(1.15-0.5*soft(0.9,0.2,e)),body);
    // The nucleus sits a little off the middle.
    let at = 0.24*vec2f(cos(TAU*salt),sin(TAU*salt));
    let core = length(q-at);
    rgb = mix(rgb,vec3f(0.36,0.40,0.13),0.8*soft(0.24,0.19,core)*body);
    return mix(rgb,vec3f(0.60,0.16,0.07),soft(0.10,0.07,core)*body);
}

// A head and a tail that lashes, swimming towards +x.
fn tadpole(q: vec2f, curl: f32, lash: f32) -> f32 {
    let head = length((q-vec2f(0.22,0.0))/vec2f(0.34,0.24))-1.0;
    let back = clamp(0.2-q.x,0.0,1.3);
    let sway = curl*back*back+0.13*back*sin(lash+4.5*back);
    let tail = abs(q.y-sway)-0.15*(1.0-back/1.25)*soft(-1.1,-0.2,-back+0.35);
    return min(head*0.24,max(tail,max(q.x-0.2,-1.0-q.x)));
}

fn spawn(kind: u32, c: Cell, q: vec2f, e: f32, beat: f32) -> vec3f {
    let far = length(q);
    let ring = soft(0.10,0.0,abs(e-0.10))*0.5+soft(0.03,0.0,abs(far-0.66))*0.35;
    var rgb = vec3f(0.020,0.085,0.125)+vec3f(0.05,0.17,0.23)*(ring+0.35*soft(0.5,1.0,far));
    if kind == 3u { return rgb*0.42; }
    if kind == 1u {
        // Threads of mould from the middle outwards.
        let around = atan2(q.y,q.x);
        let thread = grain(vec2f(around*9.0+20.0+2.0*grain(q*5.0,c.line),far*3.0),c.line);
        let fuzz = soft(0.78,0.35,far+0.34*thread);
        return mix(rgb*0.7,vec3f(0.50,0.52,0.46)*(0.55+0.75*thread),fuzz);
    }
    let s = c.stage;
    let yolk = vec3f(0.115,0.055,0.028);
    if s < 0.55 {
        // One cell becomes two, four, eight; then a ball too fine to see it.
        let cut = floor(s*14.0);
        var ball = 1.0;
        let axes = min(cut,4.0);
        for(var k=0.0; k<axes; k+=1.0) {
            let a = PI*k/max(axes,1.0);
            ball = min(ball,0.35+0.65*soft(0.0,0.035,abs(q.x*sin(a)-q.y*cos(a))));
        }
        if cut >= 5.0 { ball = 0.62+0.5*soft(0.5,0.2,dots(q*(4.0+cut),c.line)); }
        let long = 1.0+0.55*soft(0.4,0.55,s);
        let egg = length(q*vec2f(1.0/long,long))-0.40;
        // Dark side up.
        let lit = mix(yolk,vec3f(0.30,0.20,0.10),soft(-0.1,0.35,q.y));
        return mix(rgb,lit*ball*(1.35-1.3*far),soft(0.03,0.0,egg));
    }
    let grown = soft(0.5,0.95,s);
    let shape = tadpole(q/(0.66+0.12*grown),0.62,0.5*sin(beat*1.7+c.line*TAU));
    return mix(rgb,yolk*(1.5+0.8*grain(q*6.0,c.line)),soft(0.035,0.0,shape));
}

fn reef(kind: u32, c: Cell, q: vec2f, e: f32) -> vec3f {
    let hue = floor(c.line*3.0);
    var flesh = select(vec3f(0.62,0.20,0.03),vec3f(0.58,0.05,0.035),hue<0.5);
    flesh = select(flesh,vec3f(0.36,0.07,0.42),hue>1.5);
    let far = length(q);
    let ribs = 0.5+0.5*cos(atan2(q.y,q.x)*12.0);
    var rgb = flesh*(0.45+0.75*soft(0.0,0.3,e))*(0.8+0.35*ribs*soft(0.2,0.6,far));
    rgb = mix(rgb,flesh*0.16,soft(0.24,0.12,far));
    if kind == 1u { rgb = mix(rgb,vec3f(0.80,0.72,0.62),0.62); }
    if kind == 2u { rgb = vec3f(0.62,0.60,0.54)*(0.55+0.5*soft(0.0,0.3,e))*(0.85+0.25*ribs); }
    if kind == 3u { rgb = vec3f(0.085,0.105,0.022)*(0.5+1.1*grain(q*5.0,c.line)); }
    return rgb;
}

fn paint(kind: u32, c: Cell, q: vec2f, e: f32, dry: f32) -> vec3f {
    if world == 0u { return skin(kind,c,q,e,dry); }
    if world == 1u { return spawn(kind,c,q,e,u.beat); }
    return reef(kind,c,q,e);
}

fn behind(p: vec2f) -> vec3f {
    if world == 0u { return vec3f(0.004,0.006,0.004); }
    if world == 1u { return vec3f(0.012,0.030,0.026)*(0.7+0.6*grain(p*5.0+30.0,0.3)); }
    let sand = soft(0.455,0.475,p.y+0.008*grain(p*30.0+90.0,0.1));
    let water = mix(vec3f(0.030,0.105,0.21),vec3f(0.012,0.045,0.11),p.y+0.5);
    return mix(water,vec3f(0.22,0.17,0.10)*(0.6+0.5*grain(p*90.0+200.0,0.7)),sand);
}

fn turn_hue(rgb: vec3f) -> vec3f {
    let k = vec3f(0.57735027);
    return max(rgb*cos(hue)+cross(k,rgb)*sin(hue)+k*dot(k,rgb)*(1.0-cos(hue)),vec3f(0.0));
}

@fragment fn fs_main(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    var lived = held;
    if growing > 0u {
        let t = max(u.beat,0.0)/beats;
        lived = min(t,1.0);
        if growing == 2u { lived = min(fract(t)/0.94,1.0); }
        if growing == 3u { lived = 1.0-abs(1.0-2.0*fract(0.5*t)); }
    }
    let clock_step = lived*f32(STEPS);
    let step = min(i32(clock_step),STEPS-1);
    let part = clock_step-f32(step);
    let p = rotate((pos.xy-0.5*size())/size().y,-u.roll)/magnification();
    let pixel = 1.0/(size().y*magnification());
    var rgb = behind(p);
    var glow = vec3f(0.0);
    var there = 0.0;
    var flat_rgb = vec3f(0.0);
    let tile = vec2i(floor((p+vec2f(HALF_WIDTH,0.5))*f32(TILES.y)));
    if all(tile>=vec2i(0)) && all(tile<TILES) {
        var cells: array<Cell,12>;
        var count = 0;
        var best = -1;
        var least = 1e9;
        let list = (tile.y*TILES.x+tile.x)*3;
        for(var k=0; k<12; k++) {
            let id = i32(textureLoad(life_image,vec2i(list+k/4,step),1,0)[k&3])-1;
            if id < 0 { break; }
            let c = cell_at(id,step,part);
            if !c.here { continue; }
            cells[count] = c;
            if !(world==1u && c.kind==2u) {
                let d = c.at-p;
                let power = dot(d,d)-c.r*c.r;
                if power < least { least = power; best = count; }
            }
            count++;
        }
        if best >= 0 {
            let c = cells[best];
            var edge = c.r-length(p-c.at);
            for(var k=0; k<count; k++) {
                let o = cells[k];
                if k==best || (world==1u && o.kind==2u) { continue; }
                let d = o.at-p;
                let gap = length(o.at-c.at);
                // Cells that don't touch don't press a wall between them.
                if gap > c.r+o.r { continue; }
                edge = min(edge,(dot(d,d)-o.r*o.r-least)/(2.0*max(gap,1e-4)));
            }
            there = soft(-pixel,pixel,edge);
            let q = rotate(p-c.at,-c.angle)/max(c.r,1e-4);
            let e = edge/max(c.r,1e-4);
            var inside_rgb = paint(c.kind,c,q,e,weather(lived));
            if c.was != c.kind { inside_rgb = mix(paint(c.was,c,q,e,weather(lived)),inside_rgb,part); }
            // Walls, then a gentle light from the upper left.
            var rim = vec3f(0.50,0.56,0.24);
            var width = 0.0045;
            if world == 1u { rim = vec3f(0.09,0.26,0.33); width = 0.0016; }
            if world == 2u { rim = inside_rgb*0.35; width = 0.0012; }
            if world == 0u && c.kind == 2u { rim = vec3f(0.30,0.22,0.08); }
            inside_rgb = mix(rim,inside_rgb,soft(width-pixel,width+pixel,edge));
            let dome = (p-c.at)/max(c.r,1e-4);
            inside_rgb *= 1.0-0.35*dot(dome,vec2f(0.6,0.8))*select(0.6,1.0,world==2u);
            rgb = mix(rgb,inside_rgb,there);
            flat_rgb = inside_rgb*there;
            var warm = vec3f(1.0,0.72,0.35);
            if c.kind == 2u { warm = select(vec3f(1.0,0.35,0.12),vec3f(0.7,0.9,1.0),world==2u); }
            if c.kind == 1u && world < 2u { warm = select(vec3f(0.4,1.0,0.5),vec3f(0.75,0.9,1.0),world==1u); }
            glow = warm*c.glow*there*soft(1.05,0.1,length(q));
        }
        if world == 1u {
            for(var k=0; k<count; k++) {
                let c = cells[k];
                if c.kind != 2u || c.r < 1e-3 { continue; }
                let q = rotate(p-c.at,-c.angle)/(1.5*c.r);
                let swim = soft(pixel,-pixel,tadpole(q,0.0,u.beat*TAU*1.5+c.line*40.0)*1.5*c.r);
                let hide = vec3f(0.085,0.050,0.022)*(1.4-q.y);
                rgb = mix(rgb,hide,swim);
                flat_rgb = mix(flat_rgb,hide,swim);
                there = max(there,swim);
            }
        }
    }
    if show == 1u { return vec4f(pow(clamp(turn_hue(glow)*flash,vec3f(0.0),vec3f(1.0)),vec3f(1.0/2.2)),1.0); }
    if show == 2u { rgb = flat_rgb; } else { rgb += 0.55*flash*glow; }
    return vec4f(pow(1.0-exp(-1.9*turn_hue(rgb)),vec3f(1.0/2.2)),1.0);
}
