// Offline developer tool. See docs/mesh.md for build instructions.
use armature_core::Role;
use armature_recipe::Recipe;
use std::{collections::BTreeMap, path::Path};

fn main() {
    let root = std::env::args().nth(1).expect("Armature checkout");
    for (name, file) in [("wing", "leaded_glass"), ("lamp", "cage_lamp")] {
        let scene = Recipe::load(&Path::new(&root).join(format!("examples/recipes/{file}.json")))
            .unwrap()
            .build_scene(false)
            .unwrap();
        let mut verts = Vec::new();
        let mut indices = Vec::new();
        for part in scene.parts {
            if part.role != Role::Surface
                || (name == "wing" && !matches!(part.name.as_str(), "wing" | "leadwork"))
            {
                continue;
            }
            let mut local = BTreeMap::new();
            for (face, tri) in part.mesh.triangles.iter().enumerate() {
                let id = part
                    .face_materials
                    .get(face)
                    .copied()
                    .unwrap_or(part.material);
                let mat = &scene.materials[id];
                for &v in tri {
                    let index = local.entry((v, id)).or_insert_with(|| {
                        let [x, y, z] = part.mesh.positions[v as usize];
                        let [r, g, b, _] = mat.base_color;
                        let index = verts.len() as u32;
                        verts.push([y, z, x, r, g, b, mat.metallic, mat.roughness]);
                        index
                    });
                    indices.push(*index);
                }
            }
        }
        let mut center = [0.; 3];
        for i in 0..3 {
            let axis = verts.iter().map(|v| v[i]);
            center[i] = (axis.clone().fold(f32::INFINITY, f32::min)
                + axis.fold(f32::NEG_INFINITY, f32::max))
                * 0.5;
        }
        let mut radius = 0f32;
        for v in &mut verts {
            for i in 0..3 {
                v[i] -= center[i];
            }
            radius = radius.max((v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt());
        }
        for v in &mut verts {
            for p in &mut v[..3] {
                *p /= radius;
            }
        }
        println!(
            "{name}: {} vertices, {} triangles",
            verts.len(),
            indices.len() / 3
        );
        let path = format!("crates/leviathan-app/src/gpu_view/graph/mesh/{name}");
        std::fs::write(
            format!("{path}.vertices"),
            verts
                .into_iter()
                .flatten()
                .flat_map(f32::to_le_bytes)
                .collect::<Vec<_>>(),
        )
        .unwrap();
        std::fs::write(
            format!("{path}.indices"),
            indices
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>(),
        )
        .unwrap();
    }
}
