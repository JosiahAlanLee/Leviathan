// Inverse-map the previous pigment through a comb, a vortex and an
// area-preserving displacement outside each newly dropped ink disc.
@group(0) @binding(1) var pigment:texture_2d<f32>;
@group(0) @binding(2) var linear_filter:sampler;
@group(0) @binding(3) var history:texture_2d<f32>;
@fragment fn fs_main(@builtin(position) pos:vec4f)->@location(0) vec4f {
    let dims=vec2f(textureDimensions(history));
    let uv=pos.xy/dims;
    let aspect=dims/dims.y;
    let p=(uv-0.5)*aspect;
    let time=f32(u.frame)*speed/60.0;
    let dye=clamp(textureLoad(pigment,vec2i(pos.xy),0).rgb,vec3f(0.0),vec3f(1.0));
    let input_mix=guidance*drive();
    if textureLoad(history,vec2i(pos.xy),0).a<0.5 {
        let bands=0.5+0.5*sin(49.0*p.y+2.1*sin(7.0*p.x)+(hash(397u)*TAU));
        return vec4f(mix(palette(bands),dye,input_mix),1.0);
    }
    let centre=vec2f(0.36*sin(time*0.71),0.21*cos(time*0.9));
    let delta=p-centre;
    var q=centre+rot(delta,-0.083*speed*exp(-13.0*dot(delta,delta)));
    let comb=rot(q,u.roll+0.3*sin(time));
    q+=rot(vec2f(0.0,0.004*speed*sin(comb.x*TAU*f32(order)+time)), -u.roll-0.3*sin(time));
    if u.frame%interval==0u {
        let index=u.frame/interval;
        let drop=(vec2f(hash(3u*index),hash(3u*index+1u))-0.5)*aspect*0.82;
        let d=q-drop;
        let radius=0.055+0.058*hash(3u*index+2u);
        if length(d)<=radius {
            return vec4f(mix(palette(0.23+0.76*hash(index+913u)),dye,input_mix),1.0);
        }
        q=drop+d*sqrt(max(0.0,1.0-radius*radius/dot(d,d)));
    }
    let old=textureSampleLevel(history,linear_filter,q/aspect+0.5,0.0).rgb;
    return vec4f(mix(old,dye,0.012*input_mix),1.0);
}
