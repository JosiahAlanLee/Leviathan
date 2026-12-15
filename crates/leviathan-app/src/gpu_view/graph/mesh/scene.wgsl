struct Visual {
    beat: f32, zoom: f32, roll: f32, feedback: f32,
    gates: vec4<f32>, pitches: vec4<f32>,
    mask: u32, tick: u32, width: f32, height: f32,
}
struct Audio {
    level: f32, low: f32, mid: f32, high: f32,
    onset: f32, reactive: f32, pad: vec2<f32>,
}
@group(0) @binding(0) var<uniform> u: Visual;
@group(1) @binding(1) var<uniform> audio: Audio;

struct Surface {
    @builtin(position) clip: vec4<f32>,
    @location(0) pos: vec3<f32>,
    @location(1) color: vec3<f32>,
    @location(2) material: vec2<f32>,
}

fn rotate(p: vec2<f32>, a: f32) -> vec2<f32> {
    return p * cos(a) + vec2<f32>(-p.y, p.x) * sin(a);
}

@vertex fn vs_main(@location(0) vertex: vec3<f32>, @location(1) rgb: vec3<f32>,
                   @location(2) material: vec2<f32>, @builtin(instance_index) instance: u32) -> Surface {
    return project_mesh(vertex, rgb, material, instance);
}

@vertex fn vs_rig(@location(0) vertex: vec3<f32>, @location(1) rgb: vec3<f32>,
                  @location(2) material: vec2<f32>, @location(3) x: vec4<f32>,
                  @location(4) y: vec4<f32>, @location(5) z: vec4<f32>) -> Surface {
    let v = vec4<f32>(vertex, 1.0);
    let posed = vec3<f32>(dot(x, v), dot(y, v), dot(z, v));
    return project_mesh(posed, rgb, material, 0u);
}

fn project_mesh(vertex: vec3<f32>, rgb: vec3<f32>, material: vec2<f32>, instance: u32) -> Surface {
    var p = vertex;
    if rose {
        let petal = rotate(p.xy, radians(-44.0)) * 0.50 + vec2<f32>(0.54, 0.0);
        let angle = f32(instance) * radians(45.0);
        p = vec3<f32>(rotate(petal, angle), p.z * 0.6 + 0.05 * cos(angle * 4.0));
    }
    // Model-space controls use the original height, before the camera moves.
    // One full twist spans y = -1..1. Keep the narrow end of a taper positive.
    let h = clamp(p.y, -1.0, 1.0);
    let section = rotate(p.xz, 3.14159265 * h * drive_Twist()) * (1.0 + 0.75 * h * drive_Taper());
    p = vec3<f32>(section.x + 0.65 * h * h * drive_Bend(),
                  p.y * (1.0 + 0.65 * drive_Stretch()), section.y);
    let turn = radians(yaw + 180.0 * drive_Yaw() + orbit * f32(u.tick % 21600u) / 60.0);
    let xz = rotate(p.xz, turn);
    p = vec3<f32>(xz.x, rotate(vec2<f32>(p.y, xz.y), radians(tilt + 90.0 * drive_Tilt())));
    p = vec3<f32>(rotate(p.xy, u.roll), p.z);
    let distance_z = 3.4 - p.z;
    let focal = 2.92 * (1.0 + 0.75 * drive_Size()) * (size_pct / 100.0) * (0.92 + u.zoom * 0.38);
    let xy = p.xy * focal * vec2<f32>(u.height / u.width, 1.0);
    // Perspective depth, near = 1 and far = 6. Camera looks down -Z.
    return Surface(vec4<f32>(xy, 1.2 * (distance_z - 1.0), distance_z), p, rgb, material);
}

@fragment fn fs_main(s: Surface) -> @location(0) vec4<f32> {
    let view = normalize(vec3<f32>(0.0, 0.0, 3.4) - s.pos);
    let n = normalize(cross(dpdy(s.pos), dpdx(s.pos)));
    if finish == 3u { return vec4<f32>(0.5 + 0.5 * n, 1.0); }
    let azimuth = radians(light + 180.0 * drive_Light());
    let key = normalize(vec3<f32>(sin(azimuth), 0.65, cos(azimuth)));
    let half_dir = normalize(key + view);
    let accent = audio.reactive * (audio.level + 0.65 * audio.onset);
    var base = s.color;
    var metal = s.material.x;
    var rough = s.material.y;
    if finish == 1u {
        base = vec3<f32>(0.78, 0.35, 0.12);
        metal = 0.86;
        rough = 0.30;
    } else if finish == 2u {
        base = vec3<f32>(0.74, 0.84, 0.88);
        metal = 0.0;
        rough = 0.42;
    }
    let diffuse = max(0.0, dot(n, key));
    let spec = pow(max(dot(n, half_dir), 0.0), mix(160.0, 8.0, rough));
    let edge = pow(1.0 - clamp(dot(n, view), 0.0, 1.0), 3.0);
    let sky = vec3<f32>(0.24, 0.55, 0.84);
    let warm = vec3<f32>(1.0, 0.89, 0.74);
    let illumination = (0.24 + 0.12*n.y) * sky + warm * diffuse * (1.1 - metal * 0.6);
    let reflected = spec * mix(vec3<f32>(0.45), base, metal) * 2.0 + sky * edge * (0.42 + metal);
    let lit = (base * illumination + reflected) * (power / 100.0) * (1.0 + drive_Power()) * (1.0 + accent);
    return vec4<f32>(lit, 1.0);
}
