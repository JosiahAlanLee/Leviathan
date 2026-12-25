// Draws a tank that the app's `pond/tank.rs` worked out, at any moment of it.
@group(0) @binding(8) var tank: texture_2d_array<f32>;
@vertex fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let p = vec2f(f32((i<<1u)&2u),f32(i&2u));
    return vec4f(p*2.0-1.0,0.0,1.0);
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

// The moment to draw, in steps, and how visible the tank is as a run gives way to the next.
fn moment() -> vec2f {
    var now = held;
    var seen = 1.0;
    if growing > 0u {
        let t = max(u.beat,0.0)/beats;
        now = min(t,1.0);
        if growing == 2u {
            now = min(fract(t)/0.94,1.0);
            seen = smoothstep(1.0,0.95,fract(t))*mix(1.0,smoothstep(0.0,0.03,fract(t)),step(1.0,t));
        }
        if growing == 3u { now = 1.0-abs(1.0-2.0*fract(0.5*t)); }
    }
    return vec2f(now*f32(STEPS),seen);
}
fn row(x: i32, now: f32) -> vec4f {
    let k = min(i32(now),STEPS-1);
    return mix(textureLoad(tank,vec2i(x,k),1,0),textureLoad(tank,vec2i(x,k+1),1,0),now-f32(k));
}
fn still(n: i32) -> vec4f {
    return textureLoad(tank,vec2i(STILL_AT+n%STILL_WIDTH,n/STILL_WIDTH),1,0);
}

fn ground_at(c: vec2i, k: i32) -> vec2f {
    let q = clamp(c,vec2i(0),GRID-1);
    return textureLoad(tank,vec2i(q.y*GRID.x+q.x,k),0,0).xy;
}
fn ground_now(c: vec2i, now: f32) -> vec2f {
    let k = min(i32(now),STEPS-1);
    return mix(ground_at(c,k),ground_at(c,k+1),now-f32(k));
}
// Silt and dissolved iron, smooth between squares.
fn ground(p: vec2f, now: f32) -> vec2f {
    let q = (p+vec2f(HALF_WIDTH,0.5))*f32(GRID.y)-0.5;
    // Four reads would show the squares, so weigh nine.
    let c = vec2i(floor(q+0.5));
    let d = q-floor(q+0.5);
    let wx = vec3f(0.5*(0.5-d.x)*(0.5-d.x),0.75-d.x*d.x,0.5*(0.5+d.x)*(0.5+d.x));
    let wy = vec3f(0.5*(0.5-d.y)*(0.5-d.y),0.75-d.y*d.y,0.5*(0.5+d.y)*(0.5+d.y));
    var sum = vec2f(0.0);
    for(var y=0; y<3; y++) { for(var x=0; x<3; x++) {
        sum += wx[x]*wy[y]*ground_now(c+vec2i(x-1,y-1),now);
    } }
    return max(sum,vec2f(0.0));
}

fn coil(k: i32, now: f32) -> vec4f { return row(COILS_AT+k,now); }

fn field(p: vec2f, a: vec4f, b: vec4f) -> vec2f {
    var sum = vec2f(0.0);
    for(var k=0; k<COILS; k++) {
        let d = p-coil_place(k);
        let current = select(b[k&3],a[k&3],k<4);
        sum += current*d/(dot(d,d)+0.002);
    }
    return sum;
}
fn along(p: vec2f, a: vec4f, b: vec4f) -> vec2f {
    let f = field(p,a,b);
    return f/max(length(f),1e-4);
}

// Filings: grain smeared along the field. x is how high a fibre stands, y a coarser one.
fn filings(p: vec2f, a: vec4f, b: vec4f) -> vec2f {
    var sum = vec2f(grain(p*230.0,0.3),grain(p*110.0,0.6));
    var weight = 1.0;
    for(var side=-1.0; side<2.0; side+=2.0) {
        var q = p;
        var way = side*along(p,a,b);
        for(var i=1; i<=15; i++) {
            q += way*0.0026;
            let next = along(q,a,b);
            way = next*select(-1.0,1.0,dot(next,way)>0.0);
            let w = 1.0-f32(i)/16.0;
            sum += w*vec2f(grain(q*230.0,0.3),grain(q*110.0,0.6));
            weight += w;
        }
    }
    return clamp((sum/weight-0.5)*vec2f(3.9,2.8)+0.5,vec2f(0.0),vec2f(1.0));
}

// Distance to a length of wire, and how far along it.
fn wire(p: vec2f, a: vec2f, b: vec2f) -> vec2f {
    let d = b-a;
    let t = clamp(dot(p-a,d)/max(dot(d,d),1e-8),0.0,1.0);
    return vec2f(length(p-a-d*t),t);
}

struct Threads { cover: f32, side: vec2f, tip: f32 }
fn threads(p: vec2f, tile: i32, now: f32, pixel: f32) -> Threads {
    var found = Threads(0.0,vec2f(0.0),0.0);
    var nearest = 9.0;
    for(var n=0; n<NEAR_WIRES; n+=4) {
        let four = still(WIRE_LISTS+(tile*NEAR_WIRES+n)/4);
        for(var k=0; k<4; k++) {
            let id = i32(four[k]+0.5)-1;
            if id < 0 { return found; }
            let when = still(2*id+1);
            let grown = clamp((now-when.x)*1.6,0.0,1.0);
            let left = 1.0-smoothstep(when.y-1.0,when.y+3.0,now);
            if grown <= 0.0 || left <= 0.0 { continue; }
            let ends = still(2*id);
            let b = mix(ends.xy,ends.zw,grown);
            let d = wire(p,ends.xy,b);
            // Threads go on plating for a while after they grow.
            let r = when.z*left*(0.0021+0.0026*smoothstep(0.0,30.0,now-when.x));
            let edge = d.x-r;
            found.cover = max(found.cover,smoothstep(pixel,-pixel,edge)*min(left*3.0,1.0));
            if edge < nearest {
                nearest = edge;
                found.side = (p-mix(ends.xy,b,d.y))/max(r,1e-5);
            }
            found.tip = max(found.tip,when.z*left*exp(-length(p-b)*150.0)*exp(-(now-when.x)*0.9));
        }
    }
    return found;
}

// Straight alpha in w.
fn plankton(p: vec2f, tile: i32, now: f32, pixel: f32) -> vec4f {
    let k = min(i32(now),STEPS-1);
    let part = now-f32(k);
    var out = vec4f(0.0);
    for(var n=0; n<NEAR_PLANKTON; n+=4) {
        let four = textureLoad(tank,vec2i(LISTS_AT+(tile*NEAR_PLANKTON+n)/4,k),1,0);
        for(var j=0; j<4; j++) {
            let id = i32(four[j]+0.5)-1;
            if id < 0 { return out; }
            let a = textureLoad(tank,vec2i(id,k),1,0);
            var b = textureLoad(tank,vec2i(id,k+1),1,0);
            let iron = floor(a.w*0.5)/15.0;
            var here = mix(a.w-2.0*floor(a.w*0.5),b.w-2.0*floor(b.w*0.5),part);
            // Reborn elsewhere: fade out where it was.
            if length(b.xy-a.xy) > 0.1 { b = a; here = (1.0-part)*(a.w-2.0*floor(a.w*0.5)); }
            var turn = b.z-a.z;
            turn -= TAU*round(turn/TAU);
            let size = 0.0175*(0.75+0.5*hash(vec2f(f32(id),3.0),0.2))*sqrt(clamp(here,0.0,1.0));
            if size < 0.002 { continue; }
            let q = rotate(p-mix(a.xy,b.xy,part),-(a.z+turn*part))/size;
            if dot(q,q) > 3.2 { continue; }
            let blur = pixel/size;
            // A water flea: a round shell drawn out to a spine behind, a dark eye in front.
            let back = max(-q.x,0.0);
            let shell = length(vec2f(q.x*select(1.0,0.72,q.x<0.0),q.y*(1.45+0.9*back*back)))-0.82;
            let body = smoothstep(blur,-blur,shell);
            let rim = smoothstep(0.16,0.0,abs(shell+0.05));
            let gut = smoothstep(0.17+blur,0.02,abs(q.y-0.16*sin(q.x*3.0)))*smoothstep(0.62,0.4,abs(q.x+0.12));
            let eye = smoothstep(0.15+blur,0.10,length(q-vec2f(0.52,-0.12)));
            // Two feelers that row.
            let beat = 0.5*sin(now*2.2+f32(id));
            let arm = min(wire(q,vec2f(0.45,0.3),vec2f(0.55-0.5*beat,1.45)).x,wire(q,vec2f(0.45,-0.3),vec2f(0.55-0.5*beat,-1.45)).x);
            let oar = smoothstep(0.07+blur,0.0,arm)*0.8;
            let domed = sqrt(clamp(-shell*1.5,0.0,1.0));
            var rgb = vec3f(0.13,0.19,0.16)*(0.4+0.9*domed)+vec3f(0.17,0.19,0.15)*rim+vec3f(0.5)*smoothstep(0.2,0.0,length(q-vec2f(0.1,-0.25)))*0.35;
            rgb = mix(rgb,vec3f(0.95,0.36,0.08)*(0.25+1.3*iron),gut*(0.35+0.65*iron));
            rgb = mix(rgb,vec3f(0.006),eye);
            let cover = max(body*(0.55+0.35*max(rim,max(gut*iron,eye))),oar);
            out = vec4f(mix(out.rgb,rgb,cover/max(cover+out.a*(1.0-cover),1e-4)),cover+out.a*(1.0-cover));
        }
    }
    return out;
}

@fragment fn fs_main(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let uv = position.xy/size();
    let pixel = 1.0/size().y;
    var p = (uv-0.5)*vec2f(size().x/size().y,1.0);
    let clock = moment();
    let now = clock.x;
    // The stir passes outwards as a swell in the water.
    let stir = textureLoad(tank,vec2i(STIR_AT,min(i32(now),STEPS-1)),1,0).x;
    var swell = 0.0;
    if stir >= 0.0 {
        let next = textureLoad(tank,vec2i(STIR_AT,min(i32(now)+1,STEPS)),1,0).x;
        let at = 1.25*(stir+max(next-stir,0.0)*fract(now));
        let far = length(p);
        swell = exp(-pow((far-at)*9.0,2.0))*smoothstep(0.0,0.15,at);
        p = rotate(p,-0.10*swell)*(1.0-0.03*swell);
    }
    let inside = clamp(p,vec2f(-HALF_WIDTH+1e-4,-0.5+1e-4),vec2f(HALF_WIDTH-1e-4,0.5-1e-4));
    let place = vec2i((inside+vec2f(HALF_WIDTH,0.5))*f32(TILES.y));
    let tile = place.y*TILES.x+place.x;

    let c0 = coil(0,now); let c1 = coil(1,now); let c2 = coil(2,now); let c3 = coil(3,now);
    let c4 = coil(4,now); let c5 = coil(5,now); let c6 = coil(6,now); let c7 = coil(7,now);
    let a = vec4f(c0.x,c1.x,c2.x,c3.x);
    let b = vec4f(c4.x,c5.x,c6.x,c7.x);
    let earth = ground(p,now);
    let silt = 1.0-exp(-3.0*earth.x);
    if show == 2u { return vec4f(vec3f(silt)*clock.y,1.0); }
    let f = field(p,a,b);
    let dir = f/max(length(f),1e-4);
    if show == 3u {
        let push = dir*length(f)/(6.0+length(f));
        return vec4f(vec2f(0.5)+0.5*vec2f(push.x,-push.y)*clock.y,0.5,1.0);
    }

    var rgb = vec3f(0.0);
    var shine = vec3f(0.0);
    // Water, a little amber where iron is dissolved in it.
    let vignette = 1.0-0.55*smoothstep(0.3,1.0,length(p*vec2f(0.75,1.2)));
    let cloud = grain(p*3.0+4.0,0.4)*0.6+grain(p*7.0-3.0,0.7)*0.4;
    rgb = mix(vec3f(0.010,0.034,0.038),vec3f(0.060,0.042,0.018),smoothstep(0.0,0.45,earth.y))*(0.45+1.0*cloud)*vignette;

    // Coils: wound copper around an iron core, warm while the current runs.
    let lamp = normalize(vec3f(-0.45,-0.6,0.66));
    for(var k=0; k<COILS; k++) {
        let c = coil(k,now);
        let d = p-coil_place(k);
        let r = length(d);
        if r < 0.2 { shine += vec3f(1.0,0.42,0.12)*exp(-r*r*420.0)*(0.02+0.05*abs(c.x)+0.6*c.z); }
        if r > 0.045 { continue; }
        let ring = (r-0.027)/0.013;
        let out = d/max(r,1e-5);
        let n = normalize(vec3f(out*ring,sqrt(max(1.0-ring*ring,0.02))));
        let lit = max(dot(n,lamp),0.0);
        let winding = 0.62+0.38*sin(atan2(d.y,d.x)*44.0+r*500.0);
        let copper = vec3f(0.62,0.24,0.09)*(0.10+0.9*lit)*winding+vec3f(1.0,0.72,0.45)*pow(max(dot(n,normalize(lamp+vec3f(0.0,0.0,1.0))),0.0),36.0)*0.7;
        rgb = mix(rgb,copper,smoothstep(pixel,-pixel,abs(r-0.027)-0.013));
        rgb = mix(rgb,vec3f(0.030,0.032,0.036)*(0.5+lit*1.6),smoothstep(pixel,-pixel,r-0.012));
        shine += vec3f(1.0,0.55,0.2)*(0.13*abs(c.x)+0.9*c.z)*smoothstep(0.013,0.004,abs(r-0.027))*winding;
    }

    // Filings stand in the silt along the field and catch the light side on.
    let fur = filings(p,a,b);
    let high = 0.72*fur.x+0.45*fur.y;
    let need = 1.12-1.25*silt;
    let iron = smoothstep(need-0.10,need+0.16,high)*smoothstep(0.02,0.10,silt);
    let slope = vec2f(ground(p+vec2f(0.012,0.0),now).x-ground(p-vec2f(0.012,0.0),now).x,
        ground(p+vec2f(0.0,0.012),now).x-ground(p-vec2f(0.0,0.012),now).x);
    let ground_n = normalize(vec3f(-slope*1.1,1.0));
    let tangent = normalize(vec3f(dir,0.25)-ground_n*dot(vec3f(dir,0.25),ground_n));
    let half_way = normalize(lamp+vec3f(0.0,0.0,1.0));
    let tl = dot(tangent,lamp);
    let th = dot(tangent,half_way);
    let diffuse = sqrt(max(1.0-tl*tl,0.0))*(0.25+0.75*max(dot(ground_n,lamp),0.0));
    let glint = pow(sqrt(max(1.0-th*th,0.0)),42.0)*fur.x*fur.x;
    let rust = smoothstep(0.42,0.75,grain(p*11.0+20.0,0.9)*0.6+grain(p*31.0,0.2)*0.4);
    var metal = mix(vec3f(0.050,0.052,0.058),vec3f(0.20,0.072,0.022),rust*0.75)*(0.18+1.5*diffuse*fur.x);
    metal += mix(vec3f(0.62,0.66,0.72),vec3f(0.85,0.45,0.2),rust)*glint*0.8;
    let bed = mix(vec3f(0.030,0.031,0.034),vec3f(0.095,0.040,0.016),rust)*(0.35+1.3*max(dot(ground_n,lamp),0.0))*(0.7+0.6*fur.x);
    rgb = mix(rgb,bed,smoothstep(0.25,0.85,silt)*0.92);
    rgb = mix(rgb*(1.0-0.45*silt),metal,iron);
    let covered = 1.0-0.85*smoothstep(0.45,0.95,silt);

    // Threads of plated iron over everything that lies on the floor.
    let grown = threads(p,tile,now,pixel);
    let side = clamp(grown.side,vec2f(-1.0),vec2f(1.0));
    let wire_n = normalize(vec3f(side,sqrt(max(1.0-dot(side,side),0.05))));
    let bright = vec3f(0.34,0.33,0.31)*(0.12+1.1*max(dot(wire_n,lamp),0.0))+vec3f(1.0,0.93,0.82)*pow(max(dot(wire_n,half_way),0.0),24.0)*0.8;
    rgb = mix(rgb,bright,grown.cover);
    shine += vec3f(0.55,0.85,1.0)*grown.tip*0.9;

    let life = plankton(p,tile,now,pixel);
    rgb = mix(rgb,life.rgb,life.a);
    if show == 1u {
        let guts = life.a*max(life.r-life.b*1.6,0.0);
        return vec4f(3.0*(shine+vec3f(1.0,0.4,0.1)*guts)*light*clock.y,1.0);
    }
    rgb += shine*(1.0-0.6*life.a)*covered;
    rgb *= 1.0+0.35*swell;
    rgb += vec3f(0.010,0.018,0.018)*swell;
    rgb *= 1.7*light*clock.y;
    // A little noise keeps the dark water from showing steps.
    return vec4f(rgb/(1.0+0.35*rgb)+(hash(position.xy,0.5)-0.5)/255.0,1.0);
}
