fn wave_field(p:vec2f,t:f32)->vec3f {
    var sum=0.0;
    for(var i=0;i<order;i++){
        let a=PI*f32(i)/f32(order);
        sum+=cos(dot(p,vec2f(cos(a),sin(a)))*39.0+t*cos(3.0*a)+TAU*hash(u32(i)));
    }
    let v=sum/sqrt(f32(order));
    return palette(0.46+0.29*v+0.19*cos(11.0*v));
}
fn multiply(a:vec2f,b:vec2f)->vec2f {
    return vec2f(a.x*b.x-a.y*b.y,a.y*b.x+a.x*b.y);
}
fn divide(a:vec2f,b:vec2f)->vec2f {
    return multiply(a,vec2f(b.x,-b.y))/max(1e-9,dot(b,b));
}
// Hyperbolic translation followed by reflections in a triangle with
// angles pi/order, pi/3 and pi/2 in the Poincare disc (order >= 7).
fn hyperbolic(p:vec2f,t:f32)->vec3f {
    if dot(p,p)>=1.0 {return vec3f(0.004,0.006,0.012);}
    let shift=0.61*sin(t);
    var z=divide(p+vec2f(shift,0.0),vec2f(1.0,0.0)+shift*p);
    let a=PI/f32(order);
    let centre=inverseSqrt(1.0-4.0*sin(a)*sin(a));
    let c=vec2f(centre,0.0);
    let r2=centre*centre-1.0;
    var n=0.0;
    for(var i=0;i<32;i++){
        let phi=abs(fract(atan2(z.y,z.x+1e-8)/(2.0*a)+0.5)-0.5)*2.0*a;
        z=length(z)*vec2f(cos(phi),sin(phi));
        let d=z-c;
        if dot(d,d)>=r2 {break;}
        z=c+d*(r2/max(dot(d,d),1e-8));
        n+=1.0;
    }
    let edge=min(min(z.y,z.x*sin(a)-z.y*cos(a)),length(z-c)-sqrt(r2));
    let fill=0.28+0.37*fract(n*0.382)+0.14*cos(21.0*length(z));
    return palette(mix(1.0,fill,smoothstep(0.0,0.014,edge)));
}
fn newton(p:vec2f,t:f32)->vec3f {
    var z=p;
    let target_root=vec2f(cos(t),sin(t));
    var steps=0.0;
    for(var i=0;i<26;i++){
        let z2=multiply(z,z);
        let error=multiply(z2,z)-target_root;
        if dot(error,error)<0.00001 {break;}
        z-=divide(error,3.0*z2);
        steps+=1.0;
    }
    let hue=atan2(z.y,z.x+1e-8)-t/3.0;
    return (0.52+0.46*cos(hue+vec3f(0.1,2.4,3.8)))*(0.5+0.5*cos(steps*0.91));
}
fn interference(p:vec2f,t:f32)->vec3f {
    var sum=0.0;
    for(var i=0;i<order;i++){
        let a=TAU*f32(i)/f32(order);
        let centre=rot(vec2f(0.59+0.2*sin(t+3.0*a),0.0),a);
        sum+=sin(52.0*distance(p,centre)-t);
    }
    return palette(0.5+0.35*sum/sqrt(f32(order)));
}
