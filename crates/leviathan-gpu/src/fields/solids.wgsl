fn box_sdf(p:vec3f,b:vec3f)->f32 {
    let q=abs(p)-b;
    return length(max(q,vec3f(0.0)))+min(max(q.x,max(q.y,q.z)),0.0);
}
fn ring(p:vec3f)->f32 {
    return length(vec2f(length(p.xy)-0.62,p.z))-0.13;
}
fn links(p:vec3f,t:f32)->f32 {
    let b=p-vec3f(0.37,0.0,0.0);
    return min(ring(p+vec3f(0.37,0.0,0.0)),ring(vec3f(b.x,rot(b.yz,1.57+0.4*sin(t)))));
}
fn sponge(p:vec3f,t:f32)->f32 {
    var d=box_sdf(p,vec3f(0.72));
    var scale=1.0/0.72;
    for(var i=0;i<3;i++){
        let q=abs(fract(p*scale*0.5+0.5)*2.0-1.0);
        let cross_section=min(max(q.x,q.y),min(max(q.y,q.z),max(q.x,q.z)));
        d=max(d,(1.0/3.0-cross_section)/scale);
        scale*=3.0;
    }
    return d;
}
fn gyroid(p:vec3f,t:f32)->f32 {
    let q=p*6.0+vec3f(0.0,0.0,t);
    let surface=abs(dot(sin(q),cos(q.yzx)))-0.24;
    return max(length(p)-1.0,surface/18.0);
}
fn blobs(p:vec3f,t:f32)->f32 {
    var d=5.0;
    for(var i=0;i<6;i++){
        let a=TAU*f32(i)/6.0;
        let c=vec3f(0.64*cos(a+t),0.48*sin(2.0*a+t),0.43*cos(3.0*a-0.7*t));
        let b=length(p-c)-0.37;
        let h=max(0.0,0.28-abs(d-b));
        d=min(d,b)-h*h/1.12;
    }
    return d;
}
fn scene(p:vec3f,t:f32)->f32 {
    let a=vec3f(rot(p.xz,0.57*t+0.52),p.y).xzy;
    let q=vec3f(a.x,rot(a.yz,0.38*t+0.43));
    return MODEL(q,t);
}
fn solid(uv:vec2f,t:f32)->vec3f {
    let eye=vec3f(0.0,0.0,3.55);
    let ray=normalize(vec3f(uv,-2.48));
    let sky=vec3f(0.006,0.012,0.032)+0.035*max(ray.y+0.4,0.0);
    let disc=dot(eye,ray)*dot(eye,ray)-dot(eye,eye)+2.25;
    if disc<0.0 {return sky;}
    var travel=-dot(eye,ray)-sqrt(disc);
    for(var i=0;i<80;i++){
        let p=eye+travel*ray;
        let d=scene(p,t);
        if d<0.0015 {
            let e=vec2f(0.002,0.0);
            let grad=vec3f(scene(p+e.xyy,t)-scene(p-e.xyy,t),
                scene(p+e.yxy,t)-scene(p-e.yxy,t),scene(p+e.yyx,t)-scene(p-e.yyx,t));
            let n=grad/max(length(grad),0.00001);
            let key=normalize(vec3f(-0.63,-0.79,0.48));
            let diffuse=max(0.0,dot(n,key));
            let spec=pow(max(0.0,dot(reflect(ray,n),key)),30.0);
            let rim=pow(1.0-clamp(dot(n,-ray),0.0,1.0),3.0);
            let occlusion=clamp(scene(p+0.12*n,t)/0.12,0.0,1.0);
            let base=mix(vec3f(0.055,0.45,0.50),vec3f(0.96,0.51,0.16),smoothstep(-0.56,0.63,p.y));
            return (0.24+0.76*occlusion)*(base*(0.17+diffuse)+0.72*spec+vec3f(0.21,0.5,0.7)*rim);
        }
        travel+=d;
        if travel>5.1 {break;}
    }
    return sky;
}
