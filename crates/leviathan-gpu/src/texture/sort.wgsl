// Stable insertion sort confined to contiguous above-threshold runs
// inside a bounded tile. Keep the original RGBA samples together.
fn sorted(p: vec2i) -> vec4f {
    let axis = select(vec2i(1,0),vec2i(0,1),vertical);
    let index = select(p.x,p.y,vertical)%span;
    let start = p-index*axis;
    let available = size()-start;
    let count = min(span,select(available.x,available.y,vertical));
    var samples: array<vec4f,16>;
    var keys: array<f32,16>;
    var first = 0;
    for(var i=0; i<count; i++) {
        let value = read_at(start+axis*i);
        let key = luma(value.rgb);
        var j = i;
        if key<threshold {
            first = i+1;
        } else {
            while j>first {
                let previous = keys[j-1];
                if select(previous<=key,previous>=key,descending) { break; }
                samples[j]=samples[j-1];
                keys[j]=previous;
                j--;
            }
        }
        samples[j]=value;
        keys[j]=key;
    }
    return samples[index];
}
