// Each invocation owns one position, heading and local tick. Integer
// deposits commute, so collisions cannot lose visits or bias steering.
@group(0) @binding(1) var food: texture_2d<f32>;
@group(0) @binding(3) var trail: texture_2d<f32>;
@group(0) @binding(5) var<storage, read_write> agents: array<vec4f>;
@group(0) @binding(6) var<storage, read_write> deposits: array<atomic<u32>>;
fn unit(a:f32)->vec2f {return vec2f(cos(a),sin(a));}
fn wrap(p:vec2f,n:vec2f)->vec2f {return fract(p/n)*n;}
fn sense(p:vec2f, a:f32, n:vec2f)->f32 {
    let q = vec2i(wrap(p+unit(a)*sensor,n));
    let strength = textureLoad(trail,q,0).g;
    let attract = dot(textureLoad(food,q,0).rgb,vec3f(0.2126,0.7152,0.0722));
    return strength + clamp(attract,0.0,1.0)*guidance*drive();
}
@compute @workgroup_size(64)
fn move_agents(@builtin(global_invocation_id) id:vec3u){
    let i = id.x;
    if i>=arrayLength(&agents) { return; }
    let n = vec2f(textureDimensions(trail));
    let old = agents[i];
    var p = old.xy;
    var a = old.z;
    if old.w==0.0 {
        p = vec2f(hash(i*3u+1u),hash(i*3u+2u))*n;
        a = hash(i*3u+3u)*TAU;
    }
    let jitter = hash(i+u32(old.w)*0x6c8e9cf5u)-0.5;
    let mid = sense(p,a,n);
    let l = sense(p,a-angle,n);
    let r = sense(p,a+angle,n);
    if mid<min(l,r) {
        a += select(-turn,turn,jitter>0.0);
    } else if mid<max(l,r) {
        a += select(-turn,turn,r>l);
    }
    a = fract((a+jitter*0.12)/TAU)*TAU;
    p = wrap(p+unit(a)*speed,n);
    agents[i]=vec4f(p,a,1.0+(old.w%1048576.0));
    let cell=min(vec2u(p),vec2u(n)-1u);
    atomicAdd(&deposits[cell.y*u32(n.x)+cell.x],1u);
}
