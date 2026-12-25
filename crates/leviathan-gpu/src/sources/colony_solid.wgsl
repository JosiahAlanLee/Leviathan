// The same life with depth: rounded bodies, light, shadow and distance.
// Comes after colony_cells.wgsl, which reads and paints the cells. A height is in picture
// heights towards the viewer.
const LIGHT = vec3f(-0.46,-0.68,0.57);
const FLOOR = 0.468;
const HORIZON = 0.27;
struct Body { at: vec2f, r: f32, kind: u32, was: u32, stage: f32, glow: f32, angle: f32, line: f32 }
var<private> near: array<Body,16>;
var<private> count: i32;
var<private> step_now: i32;
var<private> part_now: f32;
var<private> dry_now: f32;

fn whole(b: Body) -> Cell { return Cell(b.at,b.r,b.kind,b.was,b.stage,b.glow,b.angle,b.line,true); }

fn gather(p: vec2f) {
    count = 0;
    let tile = vec2i(floor((p+vec2f(HALF_WIDTH,0.5))*f32(TILES.y)));
    if any(tile<vec2i(0)) || any(tile>=TILES) { return; }
    let list = (tile.y*TILES.x+tile.x)*4;
    for(var k=0; k<16; k++) {
        let id = i32(textureLoad(life_image,vec2i(list+k/4,step_now),1,0)[k&3])-1;
        if id < 0 { break; }
        let c = cell_at(id,step_now,part_now);
        if c.here && c.r > 1e-4 { near[count] = Body(c.at,c.r,c.kind,c.was,c.stage,c.glow,c.angle,c.line); count++; }
    }
}

struct Surface { gap: f32, high: f32, best: i32 }

// Coral: the cells melt into round branches. `gap` is the distance outside them.
fn branches(p: vec2f) -> Surface {
    var sum = 0.0;
    var wide = 0.0;
    var high = 0.0;
    var best = -1;
    var least = 1e9;
    for(var k=0; k<count; k++) {
        let c = near[k];
        let d = length(p-c.at)-c.r;
        if d < least { least = d; best = k; }
        let w = exp(-d/0.0052);
        sum += w;
        wide += w*c.r;
        // Whole colonies stand nearer or further away.
        high += w*0.045*sin(TAU*3.0*c.line);
    }
    if best < 0 { return Surface(1.0,0.0,-1); }
    let gap = -0.0052*log(max(sum,1e-30));
    wide /= max(sum,1e-30);
    let inside = clamp(1.0+gap/max(wide,1e-4),0.0,1.0);
    return Surface(gap,high/max(sum,1e-30)+wide*sqrt(1.0-inside*inside),best);
}

// Little cups over the whole surface, wrapped round each cell. Gives height and hollow.
fn cups(p: vec2f) -> vec2f {
    var sum = 1e-9;
    var found = vec2f(0.0);
    for(var k=0; k<count; k++) {
        let c = near[k];
        let q = rotate(p-c.at,-c.angle)/c.r;
        let w = exp(-(length(q)-1.0)*c.r/0.0040);
        if w < 0.02 { continue; }
        let out = min(length(q),0.98);
        let round_it = asin(out)/max(out,1e-3);
        let d = dots(q*round_it*1.9+c.line*37.0,c.line);
        var cup = vec2f(soft(0.52,0.30,d)-1.3*soft(0.24,0.08,d),soft(0.26,0.10,d));
        if c.kind == 3u { cup = vec2f(1.6*grain(q*round_it*5.0,c.line)-0.5,0.0); }
        if c.kind == 1u { cup *= 0.35; }
        found += w*cup;
        sum += w;
    }
    return found/sum;
}

struct Lit { rgb: vec3f, normal: vec3f, high: f32, there: f32, glow: vec3f }

fn flesh_of(c: Body, kind: u32) -> vec3f {
    let hue_of = floor(c.line*3.0);
    var flesh = select(vec3f(0.70,0.23,0.035),vec3f(0.62,0.055,0.045),hue_of<0.5);
    flesh = select(flesh,vec3f(0.36,0.085,0.46),hue_of>1.5);
    if kind == 1u { flesh = mix(flesh,vec3f(0.92,0.78,0.66),0.62); }
    if kind == 2u { flesh = vec3f(0.74,0.72,0.66); }
    if kind == 3u { flesh = vec3f(0.075,0.095,0.022); }
    return flesh;
}

fn caustic(p: vec2f) -> f32 {
    let t = 0.11*u.beat;
    let a = p*13.0+vec2f(0.7*sin(t+p.y*5.0),0.6*cos(0.8*t+p.x*6.0));
    let web = abs(grain(a+vec2f(t,40.0),0.21)-0.5)+abs(grain(a*1.35+vec2f(60.0,t),0.67)-0.5);
    return soft(0.20,0.02,web);
}

// One stand of coral. Distant ones are drawn more simply.
fn coral(p: vec2f, pixel: f32, close: bool) -> Lit {
    gather(p);
    let here = branches(p);
    let there = soft(pixel,-pixel,here.gap);
    if there <= 0.0 { return Lit(vec3f(0.0),vec3f(0.0,0.0,1.0),0.0,0.0,vec3f(0.0)); }
    let s = max(pixel,0.0011);
    var high = vec3f(here.high,branches(p+vec2f(s,0.0)).high,branches(p+vec2f(0.0,s)).high);
    let cup = cups(p);
    if close {
        let bump = 0.0030*solid;
        high += bump*vec3f(cup.x,cups(p+vec2f(s,0.0)).x,cups(p+vec2f(0.0,s)).x);
    }
    var slope = (high.yz-high.x)/s*solid;
    slope *= min(1.0,3.2/max(length(slope),1e-4));
    let n = normalize(vec3f(-slope,1.0));

    // Blend the paint of neighbours, so a branch is one body.
    var sum = 1e-9;
    var flesh = vec3f(0.0);
    var glow = vec3f(0.0);
    var bone = 0.0;
    for(var k=0; k<count; k++) {
        let c = near[k];
        let w = exp(-(length(p-c.at)-c.r)/0.0034);
        flesh += w*mix(flesh_of(c,c.was),flesh_of(c,c.kind),part_now);
        bone += w*mix(f32(c.was==2u),f32(c.kind==2u),part_now);
        glow += w*c.glow*select(vec3f(1.0,0.72,0.35),vec3f(0.7,0.9,1.0),c.kind==2u);
        sum += w;
    }
    flesh /= sum;
    bone /= sum;
    glow *= there/sum;

    // Deep between branches it is dark. Walk towards the light for shadows.
    var open = 1.0;
    var shadow = 1.0;
    if close {
        for(var k=1; k<=6; k++) {
            let far = 0.0085*f32(k)*(1.0+0.22*f32(k));
            let at = p+LIGHT.xy*far;
            gather(at);
            let other = branches(at);
            let over = other.high-(here.high+LIGHT.z*far/max(solid,0.25));
            let cover = soft(0.003,-0.006,other.gap)*soft(0.0,0.012+0.25*far,over);
            shadow = min(shadow,1.0-0.88*cover);
            open -= 0.07*cover;
        }
    }
    // Light also fails towards the sand.
    open *= 0.40+0.60*soft(FLOOR,0.12,p.y);
    let facing = dot(n,LIGHT);
    let sun = max(facing,0.0)*shadow*(0.75+0.9*caustic(p+0.4*n.xy*0.1)*max(-n.y+0.35,0.0));
    let sky = 0.5-0.5*n.y;
    let grazing = 1.0-n.z;
    var rgb = flesh*(vec3f(2.05,1.86,1.52)*sun+vec3f(0.10,0.26,0.40)*(0.25+sky)*open+vec3f(0.16,0.12,0.07)*max(n.y,0.0)*open);
    // Thin flesh lets some light through; bare skeleton scatters more of it.
    rgb += flesh*flesh*vec3f(1.1,0.55,0.35)*pow(grazing,1.4)*(0.35+0.65*shadow)*(1.0-bone);
    rgb += vec3f(0.10,0.12,0.13)*bone*open;
    rgb *= 1.0-0.55*cup.y*select(0.35,1.0,close);
    rgb += vec3f(0.05,0.16,0.24)*pow(grazing,2.5)*sky;
    let shine = max(dot(n,normalize(LIGHT+vec3f(0.0,0.0,1.0))),0.0);
    rgb += vec3f(0.32,0.34,0.34)*pow(shine,38.0)*shadow*(1.0-0.6*bone);
    return Lit(rgb,n,here.high,there,glow);
}

fn water(p: vec2f) -> vec3f {
    let deep = mix(vec3f(0.040,0.185,0.29),vec3f(0.006,0.035,0.075),soft(-0.55,0.40,p.y));
    // Slow shafts from above.
    let lean = p.x+0.45*p.y;
    let t = 0.045*u.beat;
    let shafts = grain(vec2f(lean*7.0+t+30.0,3.0),0.4)*grain(vec2f(lean*17.0-t+60.0,9.0),0.8);
    return deep*(1.0+1.5*shafts*soft(0.30,-0.50,p.y));
}

fn seabed(p: vec2f, pixel: f32) -> vec3f {
    let far = 0.055/max(p.y-HORIZON,1e-3);
    let ground = vec2f(p.x*far*18.0,far*16.0);
    let fine = soft(0.06,0.01,pixel*far*18.0);
    let wander = 1.6*grain(ground*0.6+100.0,0.3);
    let ripple = sin(ground.y*5.0+wander*3.0+ground.x*0.5);
    let grit = mix(0.5,grain(ground*13.0+300.0,0.7),fine);
    var rgb = vec3f(0.30,0.245,0.155)*(0.52+0.16*ripple*soft(2.4,0.4,far)+0.40*grit);
    rgb *= 0.75+0.8*caustic(vec2f(p.x*far*2.4,far*2.0));
    return rgb;
}

// Places in a further stand: the same life, smaller, folded so it never ends.
fn stand(p: vec2f, shift: f32, scale_by: f32, foot: f32) -> vec2f {
    let x = (p.x+shift)*scale_by/(2.0*HALF_WIDTH)+0.5;
    let folded = abs(x-2.0*floor(0.5*x)-1.0);
    return vec2f((folded-0.5)*2.0*HALF_WIDTH*0.999,FLOOR-(foot-p.y)*scale_by);
}

struct Seen { rgb: vec3f, normal: vec3f, near: f32, there: f32, body: vec3f, glow: vec3f }

fn scene_reef(p: vec2f, pixel: f32) -> Seen {
    let haze = vec3f(0.018,0.090,0.150)*(1.25-0.9*p.y);
    var seen = Seen(water(p),vec3f(0.0,0.0,1.0),0.0,0.0,vec3f(0.0),vec3f(0.0));
    if p.y > HORIZON {
        let far = clamp(0.055/max(p.y-HORIZON,1e-3)*0.62,0.0,4.0);
        var sand = seabed(p,pixel);
        // The coral's shadow lies over the sand, away from the light.
        let back = max(FLOOR+0.004-p.y,0.0);
        gather(vec2f(p.x-1.5*back,FLOOR-3.2*back));
        let shade = branches(vec2f(p.x-1.5*back,FLOOR-3.2*back)).gap;
        sand *= 1.0-0.62*soft(0.012,-0.012,shade)*soft(0.13,0.0,back);
        seen.rgb = mix(haze,sand*vec3f(0.86,1.0,1.02),exp(-0.95*far));
        seen.near = 0.55*clamp((p.y-HORIZON)/(FLOOR-HORIZON),0.0,1.3);
        seen.normal = vec3f(0.0,-0.97,0.25);
    }
    // Two further stands, then the one in front.
    for(var k=0; k<2; k++) {
        let closer = k == 1;
        let smaller = select(3.1,1.75,closer);
        let foot = select(0.340,0.392,closer);
        let q = stand(p,select(0.61,0.27,closer),smaller,foot);
        let c = coral(q,pixel*smaller*(2.2-0.6*f32(k)),false);
        if c.there <= 0.0 { continue; }
        seen.rgb = mix(seen.rgb,mix(c.rgb+0.3*flash*c.glow,haze,select(0.86,0.62,closer)),c.there);
        seen.near = mix(seen.near,0.55*(foot-HORIZON)/(FLOOR-HORIZON)+0.4*c.high/smaller,c.there);
        seen.normal = mix(seen.normal,c.normal,c.there);
    }
    let c = coral(p,pixel,true);
    seen.rgb = mix(seen.rgb,mix(c.rgb,haze,0.05),c.there);
    seen.near = mix(seen.near,0.72+2.6*c.high,c.there);
    seen.normal = normalize(mix(seen.normal,c.normal,c.there)+vec3f(0.0,0.0,1e-5));
    seen.body = c.rgb;
    seen.there = c.there;
    seen.glow = c.glow;
    // Motes drift between the viewer and the reef.
    for(var k=0; k<2; k++) {
        let grid = p*(9.0+7.0*f32(k))+vec2f(0.05,0.03)*u.beat*(1.0+0.5*f32(k))+f32(k)*50.0+80.0;
        let i = floor(grid);
        let at = 0.2+0.6*vec2f(hash(i,0.13),hash(i,0.57));
        let wide = 0.02+0.03*hash(i,0.91);
        seen.rgb += vec3f(0.05,0.075,0.08)*soft(wide+pixel*9.0,0.0,length(grid-i-at))*hash(i,0.33);
    }
    return seen;
}

// Skin and spawn press flat walls against each other. Which cell is this, and how far is
// its edge?
fn pressed(p: vec2f) -> Surface {
    var best = -1;
    var least = 1e9;
    for(var k=0; k<count; k++) {
        let c = near[k];
        if world == 1u && c.kind == 2u { continue; }
        let d = c.at-p;
        let power = dot(d,d)-c.r*c.r;
        if power < least { least = power; best = k; }
    }
    if best < 0 { return Surface(1.0,0.0,-1); }
    let c = near[best];
    var edge = c.r-length(p-c.at);
    for(var k=0; k<count; k++) {
        let o = near[k];
        if k == best || (world == 1u && o.kind == 2u) { continue; }
        let d = o.at-p;
        let gap = length(o.at-c.at);
        if gap > c.r+o.r { continue; }
        let wall = (dot(d,d)-o.r*o.r-least)/(2.0*max(gap,1e-4));
        // Round the corners where three cells meet.
        let k_round = 0.10*c.r;
        let h = clamp(0.5+0.5*(wall-edge)/k_round,0.0,1.0);
        edge = mix(wall,edge,h)-k_round*h*(1.0-h);
    }
    // Flat on top, further in than the listed neighbours reach.
    let e = clamp(edge/(0.5*c.r),0.0,1.0);
    return Surface(-edge,c.r*0.56*sqrt(1.0-(1.0-e)*(1.0-e)),best);
}

fn leaf_height(p: vec2f) -> f32 {
    let here = pressed(p);
    if here.best < 0 { return 0.0; }
    let c = near[here.best];
    let q = rotate(p-c.at,-c.angle)/c.r;
    var high = here.high;
    let beads = soft(0.42,0.10,dots(q*4.6,c.line));
    if c.kind == 1u {
        let s = 1.3*q;
        let wide = (0.17-0.14*dry_now)*max(1.0-s.x*s.x*2.6,0.0);
        let lips = soft(0.55,0.0,abs(abs(s.y)-0.30-0.5*wide))*soft(0.85,0.45,abs(s.x));
        high = 0.45*high+c.r*(0.34*lips-0.55*soft(0.05,-0.05,abs(s.y)-wide)*soft(0.70,0.55,abs(s.x)));
    } else if c.kind == 2u {
        // Dead cells collapse and wrinkle.
        high = 0.30*high+c.r*0.20*grain(q*3.6+9.0,c.line)*soft(0.0,0.3,-here.gap/c.r);
    } else {
        high += c.r*0.035*beads;
    }
    return high;
}

fn leaf(p: vec2f, pixel: f32) -> Lit {
    gather(p);
    let here = pressed(p);
    if here.best < 0 { return Lit(vec3f(0.0),vec3f(0.0,0.0,1.0),0.0,0.0,vec3f(0.0)); }
    let s = max(pixel,0.0012);
    let high = vec3f(leaf_height(p),leaf_height(p+vec2f(s,0.0)),leaf_height(p+vec2f(0.0,s)));
    var slope = (high.yz-high.x)/s*solid;
    slope *= min(1.0,2.6/max(length(slope),1e-4));
    let n = normalize(vec3f(-slope,1.0));
    let c = near[here.best];
    let q = rotate(p-c.at,-c.angle)/c.r;
    let e = -here.gap/c.r;
    var flesh = skin(c.kind,whole(c),q,max(e,0.2),dry_now);
    if c.was != c.kind { flesh = mix(skin(c.was,whole(c),q,max(e,0.2),dry_now),flesh,part_now); }
    let there = soft(pixel,-pixel,here.gap);
    let dead = f32(c.kind==2u);
    // Creases are deep and dark. Living cells pass light on through their green.
    let open = 0.16+0.84*soft(0.0,0.34,e);
    let facing = dot(n,LIGHT);
    var rgb = flesh*(vec3f(2.5,2.35,1.9)*max(facing,0.0)*mix(open,1.0,0.4)+vec3f(0.30,0.38,0.46)*open*(0.6-0.4*n.y));
    rgb += flesh*vec3f(0.55,1.0,0.22)*pow(1.0-n.z,1.2)*open*(1.0-dead)*1.2;
    let half_way = normalize(LIGHT+vec3f(0.0,0.0,1.0));
    let wet = pow(max(dot(n,half_way),0.0),90.0)*0.85+pow(max(dot(n,half_way),0.0),14.0)*0.07;
    rgb += vec3f(1.0,0.98,0.90)*wet*(1.0-0.85*dead)*open;
    var warm = vec3f(1.0,0.72,0.35);
    if c.kind == 2u { warm = vec3f(1.0,0.35,0.12); }
    if c.kind == 1u { warm = vec3f(0.4,1.0,0.5); }
    return Lit(rgb,n,high.x,there,warm*c.glow*there*soft(1.05,0.1,length(q)));
}

fn scene_skin(p: vec2f, pixel: f32) -> Seen {
    // Under the skin lies a darker, looser layer of the same tissue.
    let below = vec2f(-p.y,p.x)*0.74+vec2f(0.05,-0.03);
    gather(below);
    let under = pressed(below);
    var rgb = vec3f(0.0035,0.0060,0.0030);
    if under.best >= 0 { rgb += vec3f(0.010,0.022,0.005)*soft(-0.004,0.03,-under.gap); }
    let c = leaf(p,pixel);
    // The layer above shades it.
    let over = p+LIGHT.xy*0.02;
    gather(over);
    rgb *= 1.0-0.7*soft(0.02,-0.01,pressed(over).gap);
    var seen = Seen(mix(rgb,c.rgb,c.there),normalize(mix(vec3f(0.0,0.0,1.0),c.normal,c.there)),0.0,c.there,c.rgb,c.glow);
    seen.near = mix(0.12,0.45+11.0*c.high,c.there);
    return seen;
}

fn jelly(p: vec2f, pixel: f32) -> Lit {
    gather(p);
    let here = pressed(p);
    var out = Lit(vec3f(0.0),vec3f(0.0,0.0,1.0),0.0,0.0,vec3f(0.0));
    if here.best >= 0 {
        let s = max(pixel,0.0012);
        var slope = (vec2f(pressed(p+vec2f(s,0.0)).high,pressed(p+vec2f(0.0,s)).high)-here.high)/s*solid;
        slope *= min(1.0,3.0/max(length(slope),1e-4));
        let n = normalize(vec3f(-slope,1.0));
        let c = near[here.best];
        // The jelly bends what is seen through it.
        let straight = (p-c.at)/c.r;
        let bent = straight*(1.0-0.20*solid*sqrt(max(1.0-dot(straight,straight),0.0)));
        let q = rotate(bent,-c.angle);
        let e = -here.gap/c.r;
        var inner = spawn(c.kind,whole(c),q,max(e,0.3),u.beat);
        if c.was != c.kind { inner = mix(spawn(c.was,whole(c),q,max(e,0.3),u.beat),inner,part_now); }
        // What sits in the middle is a ball too.
        let ball = bent/0.62;
        let round_n = vec3f(ball,sqrt(max(1.0-dot(ball,ball),0.03)));
        let core = soft(1.0,0.75,length(ball));
        let empty_egg = f32(c.kind==3u);
        inner *= mix(1.0,0.30+1.75*max(dot(normalize(round_n),LIGHT),0.0),core*(1.0-empty_egg)*min(solid,1.0));
        let there = soft(pixel,-pixel,here.gap);
        let rim = pow(1.0-n.z,2.2);
        // Light gathers on the side away from the lamp.
        let gathered = soft(0.45,0.95,dot(normalize(straight+1e-5),-normalize(LIGHT.xy))*length(straight));
        let half_way = normalize(LIGHT+vec3f(0.0,0.0,1.0));
        var rgb = inner*1.15+vec3f(0.05,0.17,0.21)*rim*(1.0-0.55*empty_egg)+vec3f(0.07,0.20,0.20)*gathered*(1.0-0.6*empty_egg);
        rgb += vec3f(0.85,0.95,1.0)*(0.9*pow(max(dot(n,half_way),0.0),160.0)+0.05*pow(max(dot(n,half_way),0.0),10.0))*(1.0-0.6*empty_egg);
        rgb *= 0.55+0.45*soft(0.0,0.16,e);
        var warm = vec3f(1.0,0.72,0.35);
        if c.kind == 1u { warm = vec3f(0.75,0.9,1.0); }
        out = Lit(rgb,n,here.high,there,warm*c.glow*there*soft(1.05,0.1,length(q)));
    }
    return out;
}

fn scene_spawn(p: vec2f, pixel: f32) -> Seen {
    // Murky water with more spawn below, out of focus.
    var rgb = behind(p)*(1.5-1.2*(p.y+0.5));
    let low = vec2f(-p.x,p.y)*0.78+vec2f(0.17,0.06);
    gather(low);
    let deep = pressed(low);
    if deep.best >= 0 {
        let c = near[deep.best];
        let far = length(low-c.at)/c.r;
        let blur = soft(0.0,0.035,-deep.gap);
        rgb = mix(rgb,vec3f(0.013,0.052,0.062)*(0.55+0.9*far*far),0.75*blur);
        rgb = mix(rgb,vec3f(0.016,0.014,0.010),0.7*soft(0.62,0.10,far)*blur*f32(c.kind!=3u));
    }
    let over = p+LIGHT.xy*0.035;
    gather(over);
    rgb *= 1.0-0.60*soft(0.03,-0.03,pressed(over).gap)*min(solid,1.0);
    let c = jelly(p,pixel);
    var seen = Seen(mix(rgb,c.rgb,c.there),normalize(mix(vec3f(0.0,0.0,1.0),c.normal,c.there)),0.0,c.there,c.rgb,c.glow);
    seen.near = mix(0.10,0.35+7.0*c.high,c.there);
    // Tadpoles swim above, and their shadows cross the eggs.
    for(var pass_by=0; pass_by<2; pass_by++) {
        let at = select(p,p+LIGHT.xy*0.022,pass_by==0);
        gather(at);
        for(var k=0; k<count; k++) {
            let t = near[k];
            if t.kind != 2u || t.r < 1e-3 { continue; }
            let q = rotate(at-t.at,-t.angle)/(1.5*t.r);
            let lash = u.beat*TAU*1.5+t.line*40.0;
            let d = tadpole(q,0.0,lash);
            if pass_by == 0 {
                seen.rgb *= 1.0-0.5*soft(0.05,-0.05,d)*min(solid,1.0);
                continue;
            }
            let swim = soft(pixel,-pixel,d*1.5*t.r);
            if swim <= 0.0 { continue; }
            // Round across the body.
            let h = 0.03;
            let slope = vec2f(tadpole(q+vec2f(h,0.0),0.0,lash)-d,tadpole(q+vec2f(0.0,h),0.0,lash)-d)/h;
            let bulge = soft(-0.20,0.0,d);
            let n = normalize(vec3f(rotate(slope,t.angle)*bulge*2.2*solid,1.0));
            let speckle = 0.75+0.5*grain(q*16.0+20.0,t.line);
            var hide = vec3f(0.115,0.066,0.030)*speckle*(0.30+1.7*max(dot(n,LIGHT),0.0));
            hide += vec3f(0.55,0.60,0.62)*pow(max(dot(n,normalize(LIGHT+vec3f(0.0,0.0,1.0))),0.0),50.0);
            // Two eyes.
            let eye = length(vec2f(q.x-0.36,abs(q.y)-0.12))-0.035;
            hide = mix(hide,vec3f(0.002),soft(0.012,-0.012,eye));
            seen.rgb = mix(seen.rgb,hide,swim);
            seen.body = mix(select(hide,seen.body,seen.there>0.0),hide,swim);
            seen.near = mix(seen.near,0.86+0.1*(1.0-bulge),swim);
            seen.normal = normalize(mix(seen.normal,n,swim));
            seen.there = max(seen.there,swim);
            seen.glow *= 1.0-swim;
        }
    }
    return seen;
}

@fragment fn fs_main(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let now = lived();
    let clock_step = now*f32(STEPS);
    step_now = min(i32(clock_step),STEPS-1);
    part_now = clock_step-f32(step_now);
    dry_now = weather(now);
    let p = rotate((pos.xy-0.5*size())/size().y,-u.roll)/magnification();
    let pixel = 1.0/(size().y*magnification());
    var seen: Seen;
    if world == 0u { seen = scene_skin(p,pixel); }
    if world == 1u { seen = scene_spawn(p,pixel); }
    if world == 2u { seen = scene_reef(p,pixel); }
    if show == 3u { return vec4f(vec3f(clamp(seen.near,0.0,1.0)),1.0); }
    if show == 4u { return vec4f(0.5+0.5*seen.normal*vec3f(1.0,-1.0,1.0),1.0); }
    if show == 1u { return vec4f(pow(clamp(turn_hue(seen.glow)*flash,vec3f(0.0),vec3f(1.0)),vec3f(1.0/2.2)),1.0); }
    let rgb = select(seen.rgb+0.45*flash*seen.glow,seen.body,show==2u);
    // The body alone is transparent around the cells, so it blends as a layer.
    let solid_here = select(1.0,seen.there,show==2u);
    if solid_here <= 0.0 { return vec4f(0.0); }
    return vec4f(pow(1.0-exp(-1.75*turn_hue(rgb)),vec3f(1.0/2.2)),solid_here);
}
