// The life drawn flat, as if cut from paper. Comes after colony_cells.wgsl.
@fragment fn fs_main(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let now = lived();
    let clock_step = now*f32(STEPS);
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
        var cells: array<Cell,16>;
        var count = 0;
        var best = -1;
        var least = 1e9;
        let list = (tile.y*TILES.x+tile.x)*4;
        for(var k=0; k<16; k++) {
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
            var inside_rgb = paint(c.kind,c,q,e,weather(now));
            if c.was != c.kind { inside_rgb = mix(paint(c.was,c,q,e,weather(now)),inside_rgb,part); }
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
