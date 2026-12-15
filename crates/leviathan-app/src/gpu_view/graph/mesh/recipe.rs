//! Bounded subset of armature.recipe.v0.1. Build only at import or
//! project decode. Graph drafts share immutable geometry and save source only.
use eframe::egui;
pub(super) mod geometry;
use super::rig::Rig;
use geometry::*;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::Arc};

const LIMIT: usize = 65536;
const VERTICES: usize = 32768;
pub(super) const FAN: &str = include_str!("recipe/tidal-fan.armature.json");
pub(super) const SWITCH: &str = include_str!("recipe/lever_switch.json");

#[derive(Clone, Debug)]
pub(super) struct Recipe(Arc<Built>);

impl PartialEq for Recipe {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.0.source == other.0.source
    }
}
impl Eq for Recipe {}
#[derive(Debug)]
struct Built {
    rig: Option<Result<Rig, String>>,
    source: String,
    name: String,
    vertices: Vec<u8>,
    indices: Vec<u8>,
}

impl Serialize for Recipe {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.0.source)
    }
}
impl<'de> Deserialize<'de> for Recipe {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Self::parse(String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

#[derive(Deserialize)]
struct Document {
    schema: String,
    rig: Option<serde_json::Value>,
    name: String,
    #[serde(default)]
    detail: Detail,
    materials: Vec<Material>,
    parts: Vec<Part>,
}
#[derive(Deserialize, Default)]
struct Detail {
    #[serde(default)]
    game: BTreeMap<String, usize>,
}
#[derive(Deserialize)]
struct Material {
    name: String,
    base_color: [f32; 4],
    metallic: f32,
    roughness: f32,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Part {
    name: String,
    material: String,
    shapes: Vec<Shape>,
    attachment: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Shape {
    lathe: Option<Lathe>,
    sweep: Option<Sweep>,
    loft: Option<Loft>,
    copies: Option<Copies>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Copies {
    translate: Vec<Vec3>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Lathe {
    origin: Vec3,
    axis: Vec3,
    up: Option<Vec3>,
    stations: Vec<[f32; 2]>,
    segments: Count,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sweep {
    path: Vec<Vec3>,
    profile: Profile,
    up: Vec3,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Loft {
    sections: Vec<Section>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Section {
    origin: Vec3,
    normal: Vec3,
    up: Vec3,
    profile: Profile,
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Count {
    Number(usize),
    Key(String),
}
impl Count {
    fn get(&self, d: &Detail) -> Result<usize, String> {
        let n = match self {
            Self::Number(n) => *n,
            Self::Key(k) => *d
                .game
                .get(k)
                .ok_or_else(|| format!("Missing detail.game.{k}"))?,
        };
        if n > 96 {
            return Err("Segment count exceeds 96".into());
        }
        Ok(n)
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    circle: Option<f32>,
    ellipse: Option<[f32; 2]>,
    rect: Option<[f32; 2]>,
    beveled_rect: Option<Vec3>,
    rounded_rect: Option<Vec3>,
    segments: Option<Count>,
    corner_segments: Option<Count>,
}
impl Profile {
    fn points(&self, d: &Detail) -> Result<Vec<[f32; 2]>, String> {
        match (
            self.circle,
            self.ellipse,
            self.rect,
            self.beveled_rect,
            self.rounded_rect,
            &self.segments,
            &self.corner_segments,
        ) {
            (Some(r), None, None, None, None, Some(n), None) => profile_circle(r, n.get(d)?),
            (None, Some([x, y]), None, None, None, Some(n), None) => {
                profile_ellipse(x, y, n.get(d)?)
            }
            (None, None, Some([w, h]), None, None, None, None) => profile_rect(w, h),
            (None, None, None, Some([w, h, b]), None, None, None) => profile_beveled_rect(w, h, b),
            (None, None, None, None, Some([w, h, r]), None, Some(n)) => {
                profile_rounded_rect(w, h, r, n.get(d)?)
            }
            _ => Err("Choose one profile and its segment count".into()),
        }
    }
}
type Ring = Vec<Vec3>;
fn ring(origin: Vec3, u: Vec3, v: Vec3, points: &[[f32; 2]]) -> Ring {
    points
        .iter()
        .map(|&[x, y]| add(origin, add(scale(u, x), scale(v, y))))
        .collect()
}
impl Shape {
    fn rings(&self, d: &Detail) -> Result<Vec<Ring>, String> {
        match (&self.lathe, &self.sweep, &self.loft) {
            (Some(l), None, None) => {
                let (u, v, n) = frame_from_normal_and_up(
                    l.axis,
                    l.up.unwrap_or_else(|| {
                        if l.axis[2].abs() > 0.9 * length(l.axis) {
                            [1., 0., 0.]
                        } else {
                            [0., 0., 1.]
                        }
                    }),
                )?;
                let count = l.segments.get(d)?;
                if l.stations.len() > 256 || l.stations.windows(2).any(|w| w[1][0] <= w[0][0]) {
                    return Err("Expected up to 256 ascending lathe stations".into());
                }
                l.stations
                    .iter()
                    .map(|&[z, r]| {
                        Ok(ring(
                            add(l.origin, scale(n, z)),
                            u,
                            v,
                            &profile_circle(r, count)?,
                        ))
                    })
                    .collect()
            }
            (None, Some(s), None) => {
                if s.path.len() > 256 {
                    return Err("Sweep exceeds 256 points".into());
                }
                let p = s.profile.points(d)?;
                Ok(build_open_sweep_frames(&s.path, s.up, 0.)?
                    .into_iter()
                    .map(|f| ring(f.origin, f.u_axis, f.v_axis, &p))
                    .collect())
            }
            (None, None, Some(l)) => {
                if l.sections.len() > 128 {
                    return Err("Loft exceeds 128 sections".into());
                }
                l.sections
                    .iter()
                    .map(|s| {
                        let (u, v, _) = frame_from_normal_and_up(s.normal, s.up)?;
                        Ok(ring(s.origin, u, v, &s.profile.points(d)?))
                    })
                    .collect()
            }
            _ => Err("Expected exactly one lathe, sweep or loft".into()),
        }
    }
}

#[derive(Default)]
struct Builder {
    vertices: Vec<[f32; 8]>,
    indices: Vec<u32>,
}
impl Builder {
    fn append(&mut self, s: &Shape, d: &Detail, m: &Material) -> Result<(), String> {
        let rings = s.rings(d)?;
        if rings.len() < 2 {
            return Err("Expected two or more rings".into());
        }
        let n = rings[0].len();
        if rings.iter().any(|r| r.len() != n) {
            return Err("Loft profiles must have equal point counts".into());
        }
        let offsets = s
            .copies
            .as_ref()
            .map_or(&[[0.; 3]][..], |c| c.translate.as_slice());
        let count = n * rings.len();
        if offsets.is_empty() || offsets.len() > (VERTICES - self.vertices.len()) / count {
            return Err("Need at least one copy and at most 32768 total vertices".into());
        }
        let [r, g, b, _] = m.base_color;
        for &offset in offsets {
            let base = self.vertices.len() as u32;
            for &p in rings.iter().flatten() {
                let [x, y, z] = add(p, offset);
                self.vertices
                    .push([y, z, x, r, g, b, m.metallic, m.roughness]);
            }
            let stride = n as u32;
            for row in 0..rings.len() as u32 - 1 {
                let start = base + row * stride;
                for i in 0..stride {
                    let a = start + i;
                    let b = start + (i + 1) % stride;
                    self.indices
                        .extend([a, b, b + stride, a, b + stride, a + stride]);
                }
            }
            let end = base + count as u32 - stride;
            for i in 1..stride - 1 {
                self.indices
                    .extend([base, base + i + 1, base + i, end, end + i, end + i + 1]);
            }
        }
        Ok(())
    }
    fn normalize(&mut self) -> Result<(Vec3, f32), String> {
        if self.vertices.is_empty() {
            return Err("Recipe has no geometry".into());
        }
        let mut center = [0.; 3];
        for i in 0..3 {
            let axis = self.vertices.iter().map(|v| v[i]);
            center[i] = (axis.clone().fold(f32::INFINITY, f32::min)
                + axis.fold(f32::NEG_INFINITY, f32::max))
                * 0.5;
        }
        let mut radius = 0f32;
        for p in &mut self.vertices {
            for i in 0..3 {
                p[i] -= center[i];
            }
            if !p.iter().all(|v| v.is_finite()) {
                return Err("Non-finite mesh".into());
            }
            radius = radius.max(length([p[0], p[1], p[2]]));
        }
        if !radius.is_finite() || radius <= 0. {
            return Err("Invalid mesh radius".into());
        }
        for p in &mut self.vertices {
            for x in &mut p[..3] {
                *x /= radius
            }
        }
        for tri in self.indices.chunks_exact(3) {
            let point = |i: usize| {
                let p = self.vertices[tri[i] as usize];
                [p[0], p[1], p[2]]
            };
            if length(cross(sub(point(1), point(0)), sub(point(2), point(0)))) <= 1e-12 {
                return Err("Degenerate mesh face".into());
            }
        }
        Ok((center, radius))
    }
}
impl Recipe {
    pub(super) fn source(&self) -> &str {
        &self.0.source
    }
    pub(super) fn name(&self) -> &str {
        &self.0.name
    }
    pub(super) fn rig(&self) -> Result<Option<&Rig>, String> {
        self.0
            .rig
            .as_ref()
            .map(|r| r.as_ref().map_err(Clone::clone))
            .transpose()
    }
    pub(super) fn buffers(&self) -> (&[u8], &[u8]) {
        (&self.0.vertices, &self.0.indices)
    }
    pub(super) fn parse(source: String) -> Result<Self, String> {
        if source.len() > LIMIT {
            return Err("Recipe exceeds 64 KiB".into());
        }
        let doc: Document = serde_json::from_str(&source).map_err(|e| e.to_string())?;
        if doc.schema != "armature.recipe.v0.1" {
            return Err("Expected armature.recipe.v0.1".into());
        }
        let mut builder = Builder::default();
        let mut materials = BTreeMap::new();
        for m in &doc.materials {
            if !m
                .base_color
                .iter()
                .chain([&m.metallic, &m.roughness])
                .all(|x| (0.0..=1.).contains(x))
                || materials.insert(&m.name, m).is_some()
            {
                return Err("Expected unique materials with values in 0..1".into());
            }
        }
        let mut parts = Vec::new();
        for p in doc.parts {
            let start = builder.indices.len() as u32;
            let m = materials
                .get(&p.material)
                .ok_or_else(|| format!("Unknown material {}", p.material))?;
            for s in p.shapes {
                builder
                    .append(&s, &doc.detail, m)
                    .map_err(|e| format!("{}: {e}", p.name))?;
            }
            if doc.rig.is_some() && builder.indices.len() as u32 > start {
                parts.push((
                    start..builder.indices.len() as u32,
                    p.attachment.unwrap_or_else(|| "root".into()),
                ));
            }
        }
        let (center, radius) = builder.normalize()?;
        // Older projects could contain arbitrary ignored rig metadata. Keep
        // their static geometry available even when animation is unsupported.
        let rig = doc.rig.map(|v| Rig::build(v, parts, center, radius));
        Ok(Self(Arc::new(Built {
            rig,
            source,
            name: doc.name,
            vertices: builder
                .vertices
                .into_iter()
                .flatten()
                .flat_map(f32::to_le_bytes)
                .collect(),
            indices: builder
                .indices
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect(),
        })))
    }
}

pub(super) fn coil(turns: u32, strands: u32, thickness: u32) -> String {
    use serde_json::json;
    let mut materials = vec![];
    let mut parts = vec![];
    let steps = turns * 24;
    for k in 0..strands {
        let name = format!("strand{k}");
        let color = [
            [0.88, 0.36, 0.09, 1.],
            [0.08, 0.65, 0.74, 1.],
            [0.85, 0.76, 0.51, 1.],
            [0.66, 0.14, 0.28, 1.],
        ][k as usize];
        materials.push(json!({"name":name,"base_color":color,"metallic":0.55,"roughness":0.32}));
        let path: Vec<_> = (0..=steps)
            .map(|i| {
                let t = i as f32 / steps as f32;
                let angle = std::f32::consts::TAU * (t * turns as f32 + k as f32 / strands as f32);
                let r = 0.72 + 0.27 * (std::f32::consts::TAU * t * 2.).cos();
                [r * angle.cos(), r * angle.sin(), 2.7 * (t - 0.5)]
            })
            .collect();
        parts.push(json!({"name":name,"material":name,"shapes":[{"sweep":{"up":[0,0,1],"path":path,"profile":{"circle":thickness as f32/100.,"segments":12}}}]}));
    }
    json!({"schema":"armature.recipe.v0.1","name":"Coil","materials":materials,"parts":parts})
        .to_string()
}

#[derive(Clone, Default)]
struct Editor {
    path: String,
    error: Option<String>,
    controls: Option<(u32, u32, u32)>,
}
pub(super) fn load(path: &str) -> Result<String, String> {
    use std::io::Read;
    let path = std::path::Path::new(path.trim());
    if !path.is_file() {
        return Err("Enter the path of an Armature JSON file".into());
    }
    let mut text = String::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(LIMIT as u64 + 1).read_to_string(&mut text))
        .map_err(|e| e.to_string())?;
    Ok(text)
}
pub(super) fn edit(
    ui: &mut egui::Ui,
    current: &mut Option<Recipe>,
    playback: &mut Option<Box<super::rig::Playback>>,
) {
    let id = ui.id().with("recipe_controls");
    let mut editor = ui
        .data_mut(|d| d.remove_temp::<Editor>(id))
        .unwrap_or_default();
    // Start a new recipe bus with usable geometry, even if the next import fails.
    let mut request = current.is_none().then(|| Ok(coil(3, 3, 6)));
    ui.horizontal_wrapped(|ui| {
        let (turns, strands, radius) = editor.controls.get_or_insert((3, 3, 6));
        ui.add(egui::DragValue::new(turns).range(1..=8).prefix("Turns "));
        ui.add(
            egui::DragValue::new(strands)
                .range(1..=4)
                .prefix("Strands "),
        );
        ui.add(
            egui::DragValue::new(radius)
                .range(1..=18)
                .prefix("Radius × 0.01 "),
        );
        if ui.button("Build coil").clicked() {
            request = Some(Ok(coil(*turns, *strands, *radius)))
        }
        if ui.button("Tidal Fan").clicked() {
            request = Some(Ok(FAN.to_owned()))
        }
        if ui.button("Lever switch").clicked() {
            request = Some(Ok(SWITCH.to_owned()))
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut editor.path)
                .hint_text("Armature recipe JSON file path"),
        );
        if ui.button("Load recipe").clicked() {
            request = Some(load(&editor.path))
        }
    });
    if let Some(result) = request {
        match result.and_then(Recipe::parse) {
            Ok(built) => {
                *current = Some(built);
                *playback = None;
                editor.error = None;
            }
            Err(e) => editor.error = Some(e),
        }
    }
    if let Some(e) = &editor.error {
        ui.colored_label(egui::Color32::LIGHT_RED, e);
    }
    if let Some(r) = current {
        ui.horizontal_wrapped(|ui| {
            ui.label(format!(
                "{} · {} triangles",
                r.0.name,
                r.0.indices.len() / 12
            ));
            if ui.button("Copy recipe JSON").clicked() {
                ui.ctx().copy_text(r.0.source.clone());
            }
        });
    }
    ui.small("Lathe, loft and sweep recipes up to 64 KiB. Apply to install and embed the recipe.");
    ui.data_mut(|d| d.insert_temp(id, editor));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn armature_lever_and_embedded_round_trip() {
        let r = Recipe::parse(SWITCH.to_owned()).unwrap();
        assert_eq!(r.0.indices.len() / 12, 480);
        let encoded = serde_json::to_string(&r).unwrap();
        assert_eq!(serde_json::from_str::<Recipe>(&encoded).unwrap(), r);
        assert!(Arc::ptr_eq(&r.0, &r.clone().0));
    }
    #[test]
    fn generated_sweeps_are_bounded() {
        for (t, s, r) in [(1, 1, 1), (3, 3, 6), (8, 4, 18)] {
            let built = Recipe::parse(coil(t, s, r)).unwrap();
            if t == 3 {
                assert_eq!(built.0.indices.len() / 12, 5244);
            }
            assert_eq!(
                built.0.vertices.len() / 32,
                (24 * t as usize + 1) * 12 * s as usize
            );
        }
    }
    #[test]
    fn invalid_inputs_are_rejected() {
        for src in [
            " ".repeat(LIMIT + 1),
            SWITCH.replace("\"loft\"", "\"panel_shell\""),
            SWITCH.replacen("\"grip_rubber\"", "\"other\"", 1),
            coil(3, 1, 5).replace("\"segments\":12", "\"segments\":99999"),
        ] {
            assert!(Recipe::parse(src).is_err());
        }
        let mut j: serde_json::Value = serde_json::from_str(&coil(8, 1, 6)).unwrap();
        j["parts"][0]["shapes"][0]["copies"] = serde_json::json!({"translate":vec![[0,0,0];16]});
        assert!(Recipe::parse(j.to_string()).unwrap_err().contains("32768"));
    }
}
