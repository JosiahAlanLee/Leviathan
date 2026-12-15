//! Rigid part playback for armature.recipe.v0.1. Bind pivots are absolute.
//! Convert into the mesh's Y/Z/X basis and unit radius once at import.
use super::*;
use recipe::geometry::*;
use std::collections::BTreeSet;
use std::ops::Range;

const MAX_JOINTS: usize = 32;
const STRIDE: usize = 48;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Joint {
    name: String,
    parent: Option<String>,
    pivot: Vec3,
    #[serde(rename = "limits_deg")]
    _limits: Option<serde::de::IgnoredAny>,
    #[serde(skip)]
    parent_index: Option<usize>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
enum Ease {
    #[default]
    Smooth,
    Linear,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Track {
    joint: String,
    axis: Option<Vec3>,
    #[serde(default)]
    keys: Vec<(f32, f32)>,
    #[serde(default)]
    offset_keys: Vec<(f32, Vec3)>,
    #[serde(default)]
    ease: Ease,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Clip {
    name: String,
    frames: u32,
    fps: u32,
    #[serde(default)]
    looping: bool,
    tracks: Vec<Track>,
    #[serde(rename = "events")]
    _events: Option<serde::de::IgnoredAny>,
    #[serde(skip)]
    channels: Vec<Option<usize>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Rig {
    joints: Vec<Joint>,
    clips: Vec<Clip>,
    #[serde(rename = "allowed_overlaps")]
    _overlaps: Option<serde::de::IgnoredAny>,
    #[serde(skip)]
    draws: Vec<(Range<u32>, usize)>,
}

fn basis([x, y, z]: Vec3) -> Vec3 {
    [y, z, x]
}
fn valid_vector(v: Vec3) -> bool {
    finite3(v) && length(v) <= 32.
}
fn check_times<T>(keys: &[(f32, T)], frames: u32) -> Result<(), String> {
    if keys.iter().any(|(t, _)| !(0.0..=frames as f32).contains(t))
        || keys.windows(2).any(|p| p[0].0 >= p[1].0)
    {
        return Err("Clip keys must increase within the frame range".into());
    }
    Ok(())
}

impl Rig {
    pub(super) fn build(
        value: serde_json::Value,
        parts: Vec<(Range<u32>, String)>,
        center: Vec3,
        radius: f32,
    ) -> Result<Self, String> {
        let mut rig: Self = serde_json::from_value(value).map_err(|e| e.to_string())?;
        if !(1..=MAX_JOINTS).contains(&rig.joints.len())
            || !(1..=32).contains(&rig.clips.len())
            || parts.len() > 128
        {
            return Err("Expected 1–32 joints, 1–32 clips and at most 128 parts".into());
        }
        let mut ids = std::collections::BTreeMap::new();
        for (i, j) in rig.joints.iter_mut().enumerate() {
            j.parent_index = match &j.parent {
                Some(p) => Some(*ids.get(p).ok_or("List each parent before its children")?),
                None if i == 0 => None,
                None => return Err("Expected one root joint".into()),
            };
            j.pivot = scale(sub(basis(j.pivot), center), radius.recip());
            if j.name.is_empty()
                || ids.insert(j.name.clone(), i).is_some()
                || !valid_vector(j.pivot)
            {
                return Err("Invalid joint name, duplicate joint or out-of-range pivot".into());
            }
        }
        for (range, name) in parts {
            let joint = *ids
                .get(&name)
                .ok_or_else(|| format!("Unknown attachment {name}"))?;
            rig.draws.push((range, joint));
        }
        let mut names = BTreeSet::new();
        for c in &mut rig.clips {
            if !names.insert(&c.name)
                || c.name.is_empty()
                || !(2..=65535).contains(&c.frames)
                || !(1..=240).contains(&c.fps)
            {
                return Err("Expected unique named clips, 2–65535 frames and 1–240 fps".into());
            }
            c.channels = vec![None; rig.joints.len()];
            for (i, t) in c.tracks.iter_mut().enumerate() {
                let id = *ids
                    .get(&t.joint)
                    .ok_or_else(|| format!("Unknown track joint {}", t.joint))?;
                if c.channels[id].replace(i).is_some()
                    || (t.keys.is_empty() && t.offset_keys.is_empty())
                {
                    return Err("Expected one nonempty track per animated joint".into());
                }
                check_times(&t.keys, c.frames)?;
                check_times(&t.offset_keys, c.frames)?;
                if !t.keys.is_empty() {
                    t.axis = Some(
                        normalize(basis(t.axis.ok_or("Missing rotation axis")?))
                            .ok_or("Invalid rotation axis")?,
                    );
                    if t.keys
                        .iter()
                        .any(|(_, a)| !a.is_finite() || a.abs() > 36000.)
                    {
                        return Err("Invalid rotation".into());
                    }
                } else {
                    t.axis = None;
                }
                for (_, v) in &mut t.offset_keys {
                    *v = scale(basis(*v), radius.recip());
                    if !valid_vector(*v) {
                        return Err("Invalid joint offset".into());
                    }
                }
            }
        }
        Ok(rig)
    }
    fn pose(&self, clip: &Clip, frame: f32, out: &mut [Transform]) {
        for (i, j) in self.joints.iter().enumerate() {
            let local = clip.channels[i].map_or(Transform::REST, |t| {
                clip.tracks[t].transform(j.pivot, frame, clip.frames)
            });
            out[i] = match j.parent_index {
                Some(parent) => out[parent].compose(local),
                None => local,
            };
        }
    }
    pub(super) fn bytes(&self) -> u64 {
        (self.joints.len() * STRIDE) as u64
    }
}

// Column vectors. For a bind-space point p, the local skin transform is
// R(p - pivot) + pivot + offset. Compose with the parent's skin transform.
#[derive(Clone, Copy)]
struct Transform {
    axes: [Vec3; 3],
    translation: Vec3,
}
impl Transform {
    const REST: Self = Self {
        axes: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        translation: [0.; 3],
    };
    fn direction(self, v: Vec3) -> Vec3 {
        add(
            add(scale(self.axes[0], v[0]), scale(self.axes[1], v[1])),
            scale(self.axes[2], v[2]),
        )
    }
    fn point(self, v: Vec3) -> Vec3 {
        add(self.direction(v), self.translation)
    }
    fn compose(self, child: Self) -> Self {
        Self {
            axes: child.axes.map(|a| self.direction(a)),
            translation: self.point(child.translation),
        }
    }
    fn write(self, dst: &mut [u8]) {
        for (i, row) in dst.chunks_exact_mut(16).enumerate() {
            for (col, v) in row.chunks_exact_mut(4).zip([
                self.axes[0][i],
                self.axes[1][i],
                self.axes[2][i],
                self.translation[i],
            ]) {
                col.copy_from_slice(&v.to_le_bytes());
            }
        }
    }
}

// Armature samples authored smooth/linear keys at integer clip frames.
// Between samples a single-axis rotation follows the shortest arc.
fn sample<T: Copy + Default>(
    keys: &[(f32, T)],
    f: f32,
    ease: &Ease,
    lerp: impl Fn(T, T, f32) -> T,
) -> T {
    let i = keys.partition_point(|k| k.0 <= f);
    if i == 0 {
        return keys.first().map(|k| k.1).unwrap_or_default();
    }
    let (a, x) = keys[i - 1];
    let Some(&(b, y)) = keys.get(i) else { return x };
    let t = (f - a) / (b - a);
    lerp(
        x,
        y,
        match ease {
            Ease::Smooth => t * t * (3. - 2. * t),
            Ease::Linear => t,
        },
    )
}
fn mix(a: Vec3, b: Vec3, t: f32) -> Vec3 {
    add(a, scale(sub(b, a), t))
}
impl Track {
    fn transform(&self, pivot: Vec3, frame: f32, frames: u32) -> Transform {
        let a = frame.floor();
        let b = if a + 1. >= frames as f32 { 0. } else { a + 1. };
        let t = frame - a;
        let offset = |f| sample(&self.offset_keys, f, &self.ease, mix);
        let mut pose = Transform::REST;
        if let Some(axis) = self.axis {
            let angle = |f| sample(&self.keys, f, &self.ease, |x, y, k| x + (y - x) * k);
            let start = angle(a);
            let delta = angle(b) - start;
            let arc = if delta.abs() <= 180. {
                delta
            } else {
                (delta + 180.).rem_euclid(360.) - 180.
            };
            let r = (start + arc * t).to_radians();
            pose.axes = pose.axes.map(|v| rotate_around_axis(v, axis, r));
        }
        pose.translation = add(
            sub(pivot, pose.direction(pivot)),
            mix(offset(a), offset(b), t),
        );
        pose
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Mode {
    Once,
    Loop,
    PingPong,
    Hold,
    Lane,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Playback {
    clip: String,
    mode: Mode,
    speed: u16,
    position: u16,
    lane: u16,
}

impl Playback {
    fn new(c: &Clip) -> Self {
        Self {
            clip: c.name.clone(),
            mode: if c.looping { Mode::Loop } else { Mode::Once },
            speed: 100,
            position: 0,
            lane: 6,
        }
    }
    fn frame(&self, c: &Clip, u: &VisualUniforms) -> f32 {
        let end = f64::from(c.frames - 1);
        let time = f64::from(u.frame_index) * f64::from(c.fps) * f64::from(self.speed) / 6000.;
        match self.mode {
            Mode::Once => time.min(end) as f32,
            Mode::Loop => (time % f64::from(c.frames)) as f32,
            Mode::PingPong => (end - (time % (2. * end) - end).abs()) as f32,
            Mode::Hold => f32::from(self.position) / 100. * end as f32,
            Mode::Lane => {
                let v = match self.lane {
                    1 => u.z_norm,
                    2 => 0.5 + u.roll_rad / std::f32::consts::TAU,
                    3 => u.feedback_norm / 0.98,
                    4..=7 => u.gate_energy[self.lane as usize - 4],
                    8..=9 => 0.5 + 0.1 * u.pitch_norm[self.lane as usize - 8],
                    10 => (u.byte_mask & 255) as f32 / 255.,
                    _ => 0.,
                };
                v.clamp(0., 1.) * end as f32
            }
        }
    }
}

pub(super) fn validate(
    recipe: Option<&recipe::Recipe>,
    state: Option<&Playback>,
) -> Result<(), String> {
    let Some(p) = state else { return Ok(()) };
    let rig = recipe
        .ok_or("Select a recipe for animation")?
        .rig()?
        .ok_or("Recipe has no skeleton")?;
    if !rig.clips.iter().any(|c| c.name == p.clip)
        || !(1..=400).contains(&p.speed)
        || p.position > 100
        || !(1..=10).contains(&p.lane)
    {
        return Err("Invalid mesh clip, speed, position or control lane".into());
    }
    Ok(())
}

pub(super) fn edit(
    ui: &mut egui::Ui,
    recipe: &recipe::Recipe,
    state: &mut Option<Box<Playback>>,
    lock: Option<&mut u16>,
) {
    let rig = match recipe.rig() {
        Ok(Some(r)) => r,
        Ok(None) => return,
        Err(e) => {
            ui.label(format!("Static geometry only • {e}"));
            return;
        }
    };
    ui.horizontal_wrapped(|ui| {
        ui.label(format!("{} joints", rig.joints.len()));
        ui.selectable_value(state, None, "Rest");
        for c in &rig.clips {
            if ui
                .selectable_label(state.as_ref().is_some_and(|p| p.clip == c.name), &c.name)
                .clicked()
            {
                *state = Some(Box::new(Playback::new(c)));
            }
        }
    });
    let Some(p) = state else { return };
    ui.horizontal_wrapped(|ui| {
        use Mode::*;
        for (m, name) in [
            (Once, "Once"),
            (Loop, "Loop"),
            (PingPong, "Ping-pong"),
            (Hold, "Hold"),
            (Lane, "Lane"),
        ] {
            ui.selectable_value(&mut p.mode, m, name);
        }
        match p.mode {
            Hold => {
                ui.add(egui::Slider::new(&mut p.position, 0..=100).suffix("%"));
            }
            Lane => {
                studio::picker(ui, &mut p.lane);
                if let Some(id) = lock {
                    if ui.button("Use lane").clicked() {
                        *id = p.lane
                    }
                }
            }
            _ => {
                ui.add(
                    egui::DragValue::new(&mut p.speed)
                        .range(1..=400)
                        .prefix("Speed ")
                        .suffix("%"),
                );
            }
        }
    });
    ui.small("Apply to install. Timed clips follow the visual clock. Lane scrubs the clip from first to last frame.");
}

pub(super) struct Player {
    buffer: wgpu::Buffer,
    recipe: recipe::Recipe,
    clip: usize,
    playback: Playback,
}
impl Player {
    pub(super) fn new(device: &wgpu::Device, params: &Params) -> Option<Self> {
        let (rig, p) = params.active_clip()?;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Mesh joint transforms"),
            size: rig.bytes(),
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Some(Self {
            buffer,
            recipe: params.recipe.clone()?,
            clip: rig.clips.iter().position(|c| c.name == p.clip)?,
            playback: p.clone(),
        })
    }
    pub(super) fn draw(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        queue: &wgpu::Queue,
        u: &VisualUniforms,
    ) {
        let rig = self
            .recipe
            .rig()
            .expect("validated rig")
            .expect("selected clip");
        let c = &rig.clips[self.clip];
        let mut pose = [Transform::REST; MAX_JOINTS];
        rig.pose(c, self.playback.frame(c, u), &mut pose);
        let mut bytes = [0u8; STRIDE * MAX_JOINTS];
        for (t, dst) in pose
            .iter()
            .zip(bytes.chunks_exact_mut(STRIDE))
            .take(rig.joints.len())
        {
            t.write(dst);
        }
        queue.write_buffer(&self.buffer, 0, &bytes[..rig.bytes() as usize]);
        for (range, id) in &rig.draws {
            pass.set_vertex_buffer(1, self.buffer.slice((id * STRIDE) as u64..));
            pass.draw_indexed(range.clone(), 0, 0..1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const LEVER: &str = include_str!("recipe/lever_switch.json");

    #[test]
    fn nested_pose_matches_armature_fan_frame_18() {
        let fan = recipe::Recipe::parse(recipe::FAN.into()).unwrap();
        let parsed = fan.rig().unwrap().unwrap();
        assert_eq!(parsed.draws.len(), 14);
        assert_eq!(parsed.bytes(), 240);
        let doc: serde_json::Value = serde_json::from_str(recipe::FAN).unwrap();
        let rig = Rig::build(doc["rig"].clone(), vec![], [0.; 3], 1.).unwrap();
        let mut pose = [Transform::REST; MAX_JOINTS];
        rig.pose(&rig.clips[0], 18., &mut pose);
        // Armature rig_bundle, FOLD frame 18, left_tip skin matrix applied
        // to [0,1,0], converted to renderer basis. Root also translates.
        let point = pose[2].point(basis([0., 1., 0.]));
        assert!(length(sub(point, [1.536756, 1.5221763, -0.18528762])) < 0.00001);
    }

    #[test]
    fn time_modes_preserve_endpoints_and_loop_period() {
        let recipe = recipe::Recipe::parse(LEVER.into()).unwrap();
        let r = recipe.rig().unwrap().unwrap();
        let c = &r.clips[0];
        let mut p = Playback::new(c);
        let mut u = VisualUniforms {
            frame_index: 60,
            ..Default::default()
        };
        assert_eq!(p.frame(c, &u), 23.);
        p.mode = Mode::Loop;
        assert_eq!(p.frame(c, &u), 0.);
        p.speed = 50;
        assert_eq!(p.frame(c, &u), 12.);
        p.speed = 100;
        p.mode = Mode::PingPong;
        assert_eq!(p.frame(c, &u), 22.);
        p.mode = Mode::Hold;
        p.position = 50;
        assert_eq!(p.frame(c, &u), 11.5);
        p.mode = Mode::Lane;
        for id in 1..=10 {
            p.lane = id;
            u.byte_mask = 255;
            u.gate_energy = [1.; 4];
            u.z_norm = 1.;
            u.roll_rad = std::f32::consts::PI;
            u.feedback_norm = 0.98;
            u.pitch_norm = [5.; 4];
            assert_eq!(p.frame(c, &u), 23.);
        }
    }

    #[test]
    fn broken_rigs_stay_static_and_cannot_be_played() {
        let mut doc: serde_json::Value = serde_json::from_str(LEVER).unwrap();
        let good = recipe::Recipe::parse(LEVER.into()).unwrap();
        let mut p = Playback::new(&good.rig().unwrap().unwrap().clips[0]);
        doc["parts"][0]["attachment"] = "root".into();
        for pointer in [
            "/rig/joints/1/parent",
            "/parts/0/attachment",
            "/rig/clips/0/tracks/0/joint",
        ] {
            let mut bad = doc.clone();
            *bad.pointer_mut(pointer).unwrap() = "bad".into();
            let static_mesh = recipe::Recipe::parse(bad.to_string()).unwrap();
            assert!(validate(Some(&static_mesh), None).is_ok());
            assert!(validate(Some(&static_mesh), Some(&p)).is_err());
        }
        doc["rig"]["clips"][0]["tracks"][0]["keys"][1][0] = 0.into();
        assert!(recipe::Recipe::parse(doc.to_string())
            .unwrap()
            .rig()
            .is_err());
        p.clip = "missing".into();
        assert!(validate(Some(&good), Some(&p)).is_err());
    }
}
