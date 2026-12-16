struct Visual {
    beat: f32, zoom: f32, roll: f32, feedback: f32,
    gates: vec4<f32>, pitches: vec4<f32>,
    mask: u32, tick: u32, width: f32, height: f32,
}
struct Audio {
    level: f32, low: f32, mid: f32, high: f32,
    onset: f32, reactive: f32, pad: vec2<f32>,
    prism: array<vec4<f32>, 7>,
}
@group(0) @binding(0) var<uniform> u: Visual;
@group(0) @binding(1) var bus_image: texture_2d<f32>;
@group(0) @binding(2) var bus_sampler: sampler;
@group(0) @binding(3) var previous_mesh: texture_2d<f32>;
@group(1) @binding(1) var<uniform> audio: Audio;

struct Surface {
    @builtin(position) clip: vec4<f32>,
    @location(0) pos: vec3<f32>,
    @location(1) color: vec3<f32>,
    @location(2) material: vec2<f32>,
    @location(3) rest: vec3<f32>,
}

fn rotate(p: vec2<f32>, a: f32) -> vec2<f32> {
    return p * cos(a) + vec2<f32>(-p.y, p.x) * sin(a);
}

@vertex fn vs_main(@location(0) vertex: vec3<f32>, @location(1) rgb: vec3<f32>,
                   @location(2) material: vec2<f32>, @builtin(instance_index) instance: u32) -> Surface {
    return project_mesh(vertex, vertex, rgb, material, instance);
}

@vertex fn vs_rig(@location(0) vertex: vec3<f32>, @location(1) rgb: vec3<f32>,
                  @location(2) material: vec2<f32>, @location(3) x: vec4<f32>,
                  @location(4) y: vec4<f32>, @location(5) z: vec4<f32>) -> Surface {
    let v = vec4<f32>(vertex, 1.0);
    let posed = vec3<f32>(dot(x, v), dot(y, v), dot(z, v));
    return project_mesh(posed, vertex, rgb, material, 0u);
}

fn project_mesh(vertex: vec3<f32>, rest: vec3<f32>, rgb: vec3<f32>, material: vec2<f32>, instance: u32) -> Surface {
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
    p = vec3<f32>(rotate(p.xy, select(0.0, u.roll, follow_roll)), p.z);
    let distance_z = 3.4 - p.z;
    let focal = 2.92 * (1.0 + 0.75 * drive_Size()) * (size_pct / 100.0) * (0.92 + u.zoom * 0.38);
    let xy = p.xy * focal * vec2<f32>(u.height / u.width, 1.0);
    // Perspective depth, near = 1 and far = 6. Camera looks down -Z.
    return Surface(vec4<f32>(xy, 1.2 * (distance_z - 1.0), distance_z), p, rgb, material, rest);
}

// The shared sampler mirrors outside the image. Level zero is explicit
// because the render targets have no mip chain.
fn image_at(centered: vec2<f32>) -> vec3<f32> {
    let scale = clamp(tiles * exp2(2.0 * drive_Tiles()), 0.1, 8.0);
    let angle = radians(spin + 180.0 * drive_Spin());
    let uv = 0.5 + rotate(centered, angle) * scale;
    return textureSampleLevel(bus_image, bus_sampler, uv, 0.0).rgb;
}

fn map_image(s: Surface, view: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    if mapping == 1u {
        return image_at(s.clip.xy / vec2<f32>(u.width, u.height) - 0.5);
    }
    if mapping == 2u {
        let ray = reflect(-view, n);
        return image_at(ray.xy * vec2<f32>(0.5, -0.5));
    }
    // Rest-space triplanar mapping follows hinges and deformation. Both
    // coordinates and blend weights must be independent of the posed normal.
    let r = s.rest * vec3<f32>(0.5, -0.5, 0.5);
    let d = cross(dpdx(r), dpdy(r));
    let w = d * d;
    let weights = w / max(1e-25, w.x + w.y + w.z);
    return image_at(r.zy) * weights.x + image_at(r.xz) * weights.y + image_at(r.xy) * weights.z;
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
    var ink = vec3<f32>(0.0);
    let amount = clamp(texture_mix + drive_TextureMix(), 0.0, 1.0);
    if texture_mode != 0u {
        ink = map_image(s, view, n);
        if texture_mode == 1u { base = mix(base, ink, amount); }
    }
    let diffuse = max(0.0, dot(n, key));
    let spec = pow(max(dot(n, half_dir), 0.0), mix(160.0, 8.0, rough));
    let edge = pow(1.0 - clamp(dot(n, view), 0.0, 1.0), 3.0);
    let sky = vec3<f32>(0.24, 0.55, 0.84);
    let warm = vec3<f32>(1.0, 0.89, 0.74);
    let illumination = (0.24 + 0.12*n.y) * sky + warm * diffuse * (1.1 - metal * 0.6);
    let reflected = spec * mix(vec3<f32>(0.45), base, metal) * 2.0 + sky * edge * (0.42 + metal);
    let lit = (base * illumination + reflected) * (power / 100.0) * (1.0 + drive_Power()) * (1.0 + accent);
    if texture_mode == 0u { return vec4<f32>(lit, 1.0); }
    var colour = lit;
    if texture_mode == 2u { colour += ink * amount; }
    if texture_mode == 3u { colour = mix(lit, ink, amount); }
    // Read only the last completed frame. Fragments outside the current
    // silhouette remain clear even when the mesh moves.
    let history = clamp(memory_mix + drive_History(), 0.0, 0.98);
    if history > 0.0 {
        let prior = textureLoad(previous_mesh, vec2<i32>(s.clip.xy), 0).rgb;
        colour = mix(colour, prior, history);
    }
    return vec4<f32>(clamp(colour, vec3<f32>(0.0), vec3<f32>(16.0)), 1.0);
}

struct HelixState {
    geometry: vec4<f32>,
    a: vec4<f32>,
    b: vec4<f32>,
    cursor: vec4<f32>,
}
@group(0) @binding(5) var<uniform> helix: HelixState;

// Mirror helix::Strand::scan. All times come from the audio thread.
@vertex fn vs_helix(@builtin(vertex_index) corner: u32, @builtin(instance_index) id: u32) -> Surface {
    let second = id >= 256u;
    let j = f32(id % 256u);
    let t = j / 256.0;
    let g = select(vec4<f32>(4.5, 0.0, 0.57, 0.8), helix.geometry, helix.geometry.x > 0.0);
    let hit = select(helix.a, helix.b, second);
    let delta = abs(j - hit.x);
    let d = min(delta, 256.0 - delta);
    let tau = 6.283185307;
    let wave = hit.y * g.w * 0.10 * exp(-d / 22.0 - hit.z * 3.0) * sin(tau * (d / 48.0 - hit.z * 3.0));
    let phase = t * g.x + g.y + select(0.0, 0.5, second) + wave;
    let angle = tau * phase;
    let width = 0.5 + 0.5 * sin(tau * (3.0 * phase + 5.0 * t));
    let length = 0.5 + 0.5 * cos(tau * (2.0 * phase - 7.0 * t));
    let side = 2.0 * vec3<f32>(f32(corner & 1u), f32((corner >> 1u) & 1u), f32(corner >> 2u)) - 1.0;
    let pulse = hit.y * exp(-hit.z * 7.0 - d * 0.38);
    let radial = vec2<f32>(sin(angle), cos(angle));
    let yz = radial * (0.48 + 0.08 * pulse + side.y * (0.072 + 0.14 * length))
           + vec2<f32>(radial.y, -radial.x) * side.z * (0.024 + 0.048 * width);
    let p = vec3<f32>((j / 255.0 - 0.5) * 2.98 + side.x * 0.0044, yz);
    let pigment = select(vec3<f32>(0.04, 0.76, 0.84), vec3<f32>(1.0, 0.27, 0.095), second);
    let front = smoothstep(0.97 - 2.0 * g.z, 1.03 - 2.0 * g.z, radial.y);
    let pickup = helix.cursor.w * exp(-abs(j - helix.cursor.x));
    let rgb = pigment * (0.42 + 0.28 * width + 0.52 * front) + vec3<f32>(2.5 * pulse + 0.6 * pickup);
    return project_mesh(p, p, rgb, vec2<f32>(0.38, 0.3), id);
}

// The same indexed cube builds a hinge rail, a blade and a weighted tip.
// Each column of the audio lattice wraps around a horizontal ring.
@group(0) @binding(6) var<uniform> sculpture: array<vec4<u32>, 17>;

@vertex fn vs_kinetic(@builtin(vertex_index) corner: u32, @builtin(instance_index) part: u32) -> Surface {
    let id = part % 256u;
    let ring = f32(id / 32u);
    let column = f32(id % 32u);
    let word = sculpture[id / 16u][(id / 4u) % 4u];
    let byte = (word >> (8u * (id % 4u))) & 255u;
    let swing = select((f32(byte) - 128.0) / 127.0, 0.0, byte == 0u);
    var flash = 0.0;
    for (var i = 0u; i < 4u; i++) {
        let strike = sculpture[16][i];
        if (strike & 255u) == id {
            flash = max(flash, f32(strike >> 8u) / 255.0);
        }
    }
    let side = 2.0 * vec3<f32>(f32(corner & 1u), f32((corner >> 1u) & 1u), f32(corner >> 2u)) - 1.0;
    let angle = (column + ring * 0.42) * 0.19634954;
    let radial = vec3<f32>(cos(angle), 0.0, sin(angle));
    let tangent = vec3<f32>(-radial.z, 0.0, radial.x);
    let up = vec3<f32>(0.0, 1.0, 0.0);
    let waist = sin(ring * 0.897598);
    let radius = 0.31 + 0.28 * (0.5 + 0.5 * waist);
    let pivot = radial * radius + up * (ring - 3.5) * 0.182;
    let tilt_angle = 1.45 * swing + 0.12 * cos(ring * 1.7);
    let axis = radial * cos(tilt_angle) + up * sin(tilt_angle);
    let normal = up * cos(tilt_angle) - radial * sin(tilt_angle);
    let span = 0.35 + 0.11 * sin(3.0 * angle + ring * 0.67);
    var p = pivot + tangent * side.x * radius * 0.102 + radial * side.y * 0.016 + up * side.z * 0.014;
    var rgb = vec3<f32>(0.72, 0.39, 0.14);
    if part >= 256u && part < 512u {
        p = pivot + axis * (side.x + 1.0) * span * 0.5 + tangent * side.y * 0.038 + normal * side.z * 0.013;
        rgb = mix(vec3<f32>(0.14, 0.22, 0.57), vec3<f32>(0.31, 0.93, 0.76), ring / 7.0);
        rgb += abs(swing) * vec3<f32>(0.55, 0.44, 0.24);
    }
    if part >= 512u {
        p = pivot + axis * (span + 0.03 + side.x * 0.031) + tangent * side.y * 0.043 + normal * side.z * 0.038;
        rgb = vec3<f32>(1.0, 0.48, 0.14);
    }
    rgb = mix(rgb, vec3<f32>(4.0, 2.6, 1.3), flash);
    return project_mesh(p, p, rgb, vec2<f32>(0.43, 0.27), id);
}
