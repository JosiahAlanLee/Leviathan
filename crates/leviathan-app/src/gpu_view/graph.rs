use super::*;
mod audio;
mod chladni;
pub(crate) mod colony;
pub(crate) mod pond;
mod field;
mod flow;
mod inspector;
mod light;
mod lookup;
mod matte;
pub(crate) mod media;
mod mesh;
pub(crate) use mesh::modeler::Modeler;
mod process;
mod source;
pub(crate) mod studio;
mod texture;
mod time;
mod trace;
mod veins;
use leviathan_gpu::render_graph::{Plan, Route, MAX_BUSES, MAX_DELAY};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// One setting for each possible bus, on the heap. Saved projects list values up to
/// the last that differs from its default, and four-bus projects load unchanged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PerBus<T>(Vec<T>);

impl<T: Default> Default for PerBus<T> {
    fn default() -> Self {
        Self((0..MAX_BUSES).map(|_| T::default()).collect())
    }
}

impl<T> std::ops::Deref for PerBus<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        &self.0
    }
}

impl<T> std::ops::DerefMut for PerBus<T> {
    fn deref_mut(&mut self) -> &mut [T] {
        &mut self.0
    }
}

impl<'a, T> IntoIterator for &'a PerBus<T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl<T: Default + PartialEq> PerBus<T> {
    pub(super) fn is_default(&self) -> bool {
        self.0.iter().all(|v| *v == T::default())
    }
}

impl<T: Serialize + Default + PartialEq> Serialize for PerBus<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let default = T::default();
        let used = self.0.iter().rposition(|v| *v != default).map_or(0, |i| i + 1);
        self.0[..used].serialize(serializer)
    }
}

impl<'de, T: Deserialize<'de> + Default> Deserialize<'de> for PerBus<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut values = Vec::<T>::deserialize(deserializer)?;
        if values.len() > MAX_BUSES {
            return Err(serde::de::Error::custom(format!("more than {MAX_BUSES} visual buses")));
        }
        values.resize_with(MAX_BUSES, T::default);
        Ok(Self(values))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Effect {
    Scene,
    Mesh,
    Mobius,
    Chladni,
    Aquifer,
    Copy,
    Echo,
    Process,
    Matte,
    Lookup,
    Remap,
    Flow,
    Smear,
    TimeMachine,
    Light,
    Veins,
    Colony,
    Pond,
    Media,
    Source(source::Kind),
    Texture(texture::Kind),
    Field(field::Kind),
    Audio(audio::Kind),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Pass {
    effect: Effect,
    source: usize,
    delay: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Settings {
    width: u32,
    height: u32,
    half_float: bool,
    /// One pass per bus: the bus count.
    passes: Vec<Pass>,
    #[serde(default, skip_serializing_if = "PerBus::is_default")]
    generators: PerBus<source::Params>,
    #[serde(default, skip_serializing_if = "PerBus::is_default")]
    processors: PerBus<process::Params>,
    #[serde(default, skip_serializing_if = "PerBus::is_default")]
    textures: PerBus<texture::Params>,
    #[serde(default, skip_serializing_if = "PerBus::is_default")]
    fields: PerBus<field::Params>,
    #[serde(default, skip_serializing_if = "PerBus::is_default")]
    meshes: PerBus<mesh::Params>,
    #[serde(default, skip_serializing_if = "PerBus::is_default")]
    chladni: PerBus<chladni::Params>,
    #[serde(default, skip_serializing_if = "PerBus::is_default")]
    mattes: PerBus<matte::Params>,
    #[serde(default, skip_serializing_if = "PerBus::is_default")]
    audio: PerBus<audio::Params>,
    #[serde(default, skip_serializing_if = "PerBus::is_default")]
    flows: PerBus<flow::Params>,
    #[serde(default, skip_serializing_if = "PerBus::is_default")]
    smears: PerBus<flow::Smear>,
    #[serde(default, skip_serializing_if = "PerBus::is_default")]
    lookups: PerBus<lookup::Lookup>,
    #[serde(default, skip_serializing_if = "PerBus::is_default")]
    remaps: PerBus<lookup::Remap>,
    #[serde(default, skip_serializing_if = "PerBus::is_default")]
    times: PerBus<time::Params>,
    #[serde(default, skip_serializing_if = "PerBus::is_default")]
    lights: PerBus<light::Params>,
    #[serde(default, skip_serializing_if = "PerBus::is_default")]
    veins: PerBus<veins::Params>,
    #[serde(default, skip_serializing_if = "PerBus::is_default")]
    colonies: PerBus<colony::Params>,
    #[serde(default, skip_serializing_if = "PerBus::is_default")]
    ponds: PerBus<pond::Params>,
    /// The project's media list: files that Media buses show.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    clips: Vec<media::Clip>,
    #[serde(default, skip_serializing_if = "PerBus::is_default")]
    media: PerBus<media::Params>,
    /// Memory every Media bus's decoded frames share, in MiB.
    #[serde(default = "default_media_memory", skip_serializing_if = "is_default_media_memory")]
    media_memory_mib: u32,
    #[serde(default, skip_serializing_if = "studio::Transition::is_default")]
    transition: studio::Transition,
    output: usize,
}

impl Default for Settings {
    fn default() -> Self {
        use Effect::*;
        Self {
            width: GPU_WIDTH,
            height: GPU_HEIGHT,
            half_float: true,
            fields: Default::default(),
            meshes: Default::default(),
            chladni: Default::default(),
            mattes: Default::default(),
            audio: Default::default(),
            flows: Default::default(),
            smears: Default::default(),
            lookups: Default::default(),
            remaps: Default::default(),
            times: Default::default(),
            lights: Default::default(),
            veins: Default::default(),
            colonies: Default::default(),
            ponds: Default::default(),
            clips: Vec::new(),
            media: Default::default(),
            media_memory_mib: media::DEFAULT_MEMORY_MIB,
            textures: Default::default(),
            generators: Default::default(),
            processors: Default::default(),
            passes: vec![
                Pass {
                    effect: Scene,
                    source: 0,
                    delay: 1,
                },
                Pass {
                    effect: Echo,
                    source: 0,
                    delay: 0,
                },
                Pass {
                    effect: Chladni,
                    source: 1,
                    delay: 0,
                },
                Pass {
                    effect: Echo,
                    source: 2,
                    delay: 2,
                },
            ],
            transition: Default::default(),
            output: 3,
        }
    }
}

fn uses_input(effect: Effect, settings: texture::Params, field: field::Params, mesh: &mesh::Params) -> bool {
    match effect {
        Effect::Source(_) | Effect::Audio(_) | Effect::Media | Effect::Veins | Effect::Colony | Effect::Pond => false,
        Effect::Mesh => mesh.uses_input(),
        Effect::Field(k) => field.uses_input(k),
        Effect::Texture(kind) => settings.uses_input(kind),
        _ => true,
    }
}

impl Settings {
    pub(crate) fn plan(&self) -> Result<Plan, String> {
        let n = self.passes.len();
        if !(1..=MAX_BUSES).contains(&n) {
            return Err(format!("A visual graph has 1 to {MAX_BUSES} buses"));
        }
        self.transition.validate(n)?;
        for params in self.textures.iter().take(n) {
            params.validate()?;
        }
        for params in self.generators.iter().take(n) {
            params.validate()?;
        }
        for params in self.audio.iter().take(n) {
            params.validate()?;
        }
        for (i, p) in self.passes.iter().enumerate() {
            if !uses_input(p.effect, self.textures[i], self.fields[i], &self.meshes[i])
                && (p.source >= n || p.delay > MAX_DELAY || (p.delay == 0 && p.source >= i))
            {
                return Err("Invalid stored route for procedural source".into());
            }
        }
        let mut secondary = vec![None; n];
        let mut tertiary = vec![None; n];
        for (i, settings) in self.processors.iter().enumerate().take(n) {
            settings.validate(i)?;
            if self.passes[i].effect == Effect::Process {
                secondary[i] = settings.route();
            }
        }
        for (i, settings) in self.mattes.iter().enumerate().take(n) {
            settings.validate(i)?;
            if self.passes[i].effect == Effect::Matte {
                (secondary[i], tertiary[i]) = settings.routes();
            }
        }
        for (i, (flow, smear)) in self.flows.iter().zip(&self.smears).enumerate().take(n) {
            flow.validate()?;
            smear.validate(i)?;
            match self.passes[i].effect {
                // Flow also reads the frame before its input's.
                Effect::Flow if self.passes[i].delay >= MAX_DELAY => {
                    return Err(format!("Flow on bus {} needs a delay below {MAX_DELAY}", LABELS[i]));
                }
                Effect::Flow => secondary[i] = flow::Params::route(self.passes[i]),
                Effect::Smear => secondary[i] = smear.route(),
                _ => {}
            }
        }
        for (i, (lookup, remap)) in self.lookups.iter().zip(&self.remaps).enumerate().take(n) {
            lookup.validate(i)?;
            remap.validate(i)?;
            match self.passes[i].effect {
                Effect::Lookup => secondary[i] = lookup.route(),
                Effect::Remap => secondary[i] = remap.route(),
                _ => {}
            }
        }
        if self.clips.len() > media::MAX_CLIPS {
            return Err(format!("A project lists at most {} media files", media::MAX_CLIPS));
        }
        for clip in &self.clips {
            clip.validate()?;
        }
        for (i, params) in self.media.iter().enumerate().take(n) {
            params.validate(i, &self.clips)?;
        }
        for (i, params) in self.times.iter().enumerate().take(n) {
            params.validate(i)?;
            if self.passes[i].effect == Effect::TimeMachine {
                secondary[i] = params.route();
            }
        }
        for (i, params) in self.lights.iter().enumerate().take(n) {
            params.validate(i)?;
            if self.passes[i].effect == Effect::Light {
                (secondary[i], tertiary[i]) = params.routes();
            }
        }
        let inputs: Vec<Route> = (0..n)
            .map(|i| {
                let p = self.passes[i];
                if uses_input(p.effect, self.textures[i], self.fields[i], &self.meshes[i]) {
                    (p.source, p.delay)
                } else {
                    (0, 1)
                }
            })
            .collect();
        // Name both buses when a route points past the last one, after a bus is removed.
        for i in 0..n {
            for (source, _) in std::iter::once(inputs[i]).chain(secondary[i]).chain(tertiary[i]) {
                if source >= n {
                    let missing = LABELS.get(source).copied().unwrap_or("?");
                    return Err(format!("Bus {} reads bus {missing}, which isn't in the graph", LABELS[i]));
                }
            }
        }
        let plan = Plan::with_routes(self.width, self.height, self.half_float, &inputs, &secondary, &tertiary, self.output)?;
        let mut storage = 0;
        for (i, params) in self.fields.iter().enumerate().take(n) {
            params.validate()?;
            if self.passes[i].effect == Effect::Field(field::Kind::Physarum) {
                storage += params.storage(self.width, self.height);
            }
        }
        for params in self.chladni.iter().take(n) {
            params.validate()?;
        }
        for (i, params) in self.meshes.iter().enumerate().take(n) {
            params.validate()?;
            if self.passes[i].effect == Effect::Mesh {
                storage += params.storage(self.width, self.height);
            }
        }
        for (i, params) in self.times.iter().enumerate().take(n) {
            if self.passes[i].effect == Effect::TimeMachine {
                storage += params.storage(self.width, self.height);
            }
        }
        for (i, params) in self.lights.iter().enumerate().take(n) {
            if self.passes[i].effect == Effect::Light { storage += params.storage(); }
        }
        for (i, params) in self.veins.iter().enumerate().take(n) {
            params.validate()?;
            if self.passes[i].effect == Effect::Veins { storage += params.storage(self.width, self.height); }
        }
        for (i, params) in self.colonies.iter().enumerate().take(n) {
            params.validate()?;
            if self.passes[i].effect == Effect::Colony { storage += params.storage(); }
        }
        for (i, params) in self.ponds.iter().enumerate().take(n) {
            params.validate()?;
            if self.passes[i].effect == Effect::Pond { storage += params.storage(); }
        }
        for (_, params) in self.media_shown() {
            storage += params.storage(&self.clips, self.width, self.height);
        }
        media::check_memory(self.media_shown(), &self.clips, self.width, self.height, self.media_memory_mib)?;
        plan.reserve(storage)
    }

    /// The Media buses, with their settings.
    fn media_shown(&self) -> impl Iterator<Item = (usize, media::Params)> + '_ {
        self.passes.iter().enumerate().filter(|(_, p)| p.effect == Effect::Media).map(|(i, _)| (i, self.media[i]))
    }

    /// Forget media files no Media bus shows.
    fn tidy_media(&mut self) {
        let shown = self.passes.iter().map(|p| p.effect == Effect::Media);
        media::tidy(&mut self.clips, &mut self.media, shown);
    }

    /// Relative media paths in a project file are relative to its folder.
    pub(crate) fn resolve_media(&mut self, project: &std::path::Path) {
        media::resolve_in(&mut self.clips, &project_dir(project));
    }

    /// Media inside the project's folder is saved relative to it, so the folder can move.
    pub(crate) fn relative_media(&mut self, project: &std::path::Path) {
        media::relative_to(&mut self.clips, &project_dir(project));
    }

    /// A new last bus, copying the one before it this tick.
    fn add_bus(&mut self) {
        let last = self.passes.len() - 1;
        self.passes.push(Pass { effect: Effect::Copy, source: last, delay: 0 });
    }

    /// Remove the last bus and forget its settings. Routes that read it are left for
    /// plan() to name, rather than silently rewired.
    fn remove_bus(&mut self) {
        if self.passes.len() < 2 {
            return;
        }
        self.passes.pop();
        let gone = self.passes.len();
        self.generators[gone] = Default::default();
        self.processors[gone] = Default::default();
        self.textures[gone] = Default::default();
        self.fields[gone] = Default::default();
        self.meshes[gone] = Default::default();
        self.chladni[gone] = Default::default();
        self.mattes[gone] = Default::default();
        self.audio[gone] = Default::default();
        self.flows[gone] = Default::default();
        self.smears[gone] = Default::default();
        self.lookups[gone] = Default::default();
        self.remaps[gone] = Default::default();
        self.times[gone] = Default::default();
        self.lights[gone] = Default::default();
        self.veins[gone] = Default::default();
        self.colonies[gone] = Default::default();
        self.ponds[gone] = Default::default();
        self.media[gone] = Default::default();
        self.tidy_media();
        self.output = self.output.min(gone - 1);
        self.transition.fit(gone);
    }
}

fn default_media_memory() -> u32 {
    media::DEFAULT_MEMORY_MIB
}

fn is_default_media_memory(mib: &u32) -> bool {
    *mib == media::DEFAULT_MEMORY_MIB
}

fn project_dir(project: &std::path::Path) -> std::path::PathBuf {
    let dir = project.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(std::path::Path::new("."));
    media::canonical(dir).unwrap_or_else(|_| dir.to_path_buf())
}

const LABELS: [&str; MAX_BUSES] = ["A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P"];

impl FeedbackViewport {
    pub(crate) fn graph_controls(&mut self, ui: &mut egui::Ui, saved: &mut Option<Box<Settings>>) {
        ui.collapsing("Multipass feedback", |ui| self.edit_graph(ui, saved, false));
        if let Some(error) = &self.graph_error {
            ui.colored_label(egui::Color32::LIGHT_RED, error);
        }
    }

    fn edit_graph(&mut self, ui: &mut egui::Ui, saved: &mut Option<Box<Settings>>, studio: bool) {
        if matches!(self.backend, Backend::Software { .. }) {
            ui.label("Multipass requires wgpu. Saved routing is retained.");
            return;
        }
        let library = match &self.backend {
            Backend::Hardware(gpu) => gpu.media.clone(),
            _ => Default::default(),
        };
        let draft = &mut self.graph_draft;
        ui.checkbox(&mut draft.0, "Enable multipass buses");
        let cfg = &mut draft.1;
        if draft.0 {
            ui.horizontal_wrapped(|ui| {
                for (w, h) in [(640, 360), (960, 540), (1280, 720), (1920, 1080)] {
                    if ui
                        .selectable_label((cfg.width, cfg.height) == (w, h), format!("{w}×{h}"))
                        .clicked()
                    {
                        (cfg.width, cfg.height) = (w, h);
                    }
                }
                ui.checkbox(&mut cfg.half_float, "RGBA16F");
                ui.menu_button("Examples", |ui| {
                    if ui
                        .button("Optical-flow smear")
                        .on_hover_text("B measures how A moves; C drags A's past along that motion. Shows C.")
                        .clicked()
                    {
                        flow::smear_example(cfg);
                        ui.close_menu();
                    }
                    if ui
                        .button("Lamps among scales")
                        .on_hover_text("A draws lamps that brighten with lanes 1 to 4, B draws glassy scales, and C lights B with A. Shows C.")
                        .clicked()
                    {
                        light::lamps_example(cfg);
                        ui.close_menu();
                    }
                    if ui
                        .button("Lit leaf")
                        .on_hover_text("A draws the signals in a leaf's veins, B the leaf, and C lights the leaf with them. Shows C.")
                        .clicked()
                    {
                        veins::leaf_example(cfg);
                        ui.close_menu();
                    }
                });
            });
            ui.small(
                "Delay in ticks. Zero reads an earlier bus this tick. Scene uses the active WGSL.",
            );
            if studio {
                self.studio.diagram(ui, cfg);
            }
            let buses = cfg.passes.len();
            let only_media = cfg.passes.iter().filter(|p| p.effect == Effect::Media).count() == 1;
            let media_used = media::memory_used(cfg.media_shown(), &cfg.clips, cfg.width, cfg.height);
            for (i, p) in cfg.passes.iter_mut().enumerate() {
                if studio && self.studio.selected != i {
                    continue;
                }
                ui.horizontal_wrapped(|ui| {
                    ui.strong(LABELS[i]);
                    egui::ComboBox::from_id_salt(("effect", i))
                        .width(116.0)
                        .selected_text(p.effect.label())
                        .show_ui(ui, |ui| {
                            use Effect::*;
                            for e in [Scene, Mobius, Chladni, Aquifer, Copy, Echo, Process, Matte, Lookup, Remap] {
                                ui.selectable_value(&mut p.effect, e, e.label());
                            }
                            ui.separator();
                            ui.strong("Motion and time");
                            for e in [Flow, Smear, TimeMachine] {
                                ui.selectable_value(&mut p.effect, e, e.label());
                            }
                            ui.separator();
                            ui.strong("Fields and 3D");
                            ui.selectable_value(&mut p.effect, Mesh, "Mesh");
                            ui.selectable_value(&mut p.effect, Light, "Light");
                            for k in field::ALL {
                                ui.selectable_value(&mut p.effect, Field(k), k.label());
                            }
                            ui.separator();
                            ui.strong("Texture and simulation");
                            for kind in texture::ALL {
                                ui.selectable_value(&mut p.effect, Texture(kind), kind.label());
                            }
                            ui.separator();
                            ui.strong("Audio");
                            for kind in audio::ALL {
                                ui.selectable_value(&mut p.effect, Audio(kind), kind.label());
                            }
                            ui.separator();
                            ui.strong("Sources");
                            ui.selectable_value(&mut p.effect, Media, "Media");
                            ui.selectable_value(&mut p.effect, Veins, "Veins");
                            ui.selectable_value(&mut p.effect, Colony, "Colony");
                            ui.selectable_value(&mut p.effect, Pond, "Iron pond");
                            for kind in source::ALL {
                                ui.selectable_value(
                                    &mut p.effect,
                                    Source(kind),
                                    Source(kind).label(),
                                );
                            }
                        });
                    if !uses_input(p.effect, cfg.textures[i], cfg.fields[i], &cfg.meshes[i]) {
                        return;
                    }
                    ui.label(if p.effect == Effect::Mesh { "Texture from" } else { "from" });
                    for (j, label) in LABELS.iter().enumerate().take(buses) {
                        ui.selectable_value(&mut p.source, j, *label);
                    }
                    let min = u8::from(p.source >= i);
                    p.delay = p.delay.max(min);
                    ui.add(
                        egui::DragValue::new(&mut p.delay)
                            .range(min..=MAX_DELAY)
                            .prefix("Delay "),
                    );
                });
                if p.effect == Effect::Mesh {
                    if !studio && ui.button(format!("Model studio · {}", LABELS[i])).clicked() {
                        self.modeler.launch(i);
                    }
                    let lock = studio.then_some(&mut self.studio.parameter);
                    ui.push_id(("mesh", i), |ui| cfg.meshes[i].edit(ui, lock));
                }
                if p.effect == Effect::Chladni {
                    ui.push_id(("chladni", i), |ui| cfg.chladni[i].edit(ui));
                }
                if let Effect::Field(kind) = p.effect {
                    ui.push_id(("field", i), |ui| cfg.fields[i].edit(ui, kind));
                }
                if let Effect::Texture(kind) = p.effect {
                    ui.push_id(("texture", i), |ui| cfg.textures[i].edit(ui, kind));
                }
                if p.effect == Effect::Process {
                    ui.push_id(("process", i), |ui| cfg.processors[i].edit(ui, i, buses));
                }
                if p.effect == Effect::Matte {
                    ui.push_id(("matte", i), |ui| cfg.mattes[i].edit(ui, i, buses));
                }
                if p.effect == Effect::Lookup {
                    ui.push_id(("lookup", i), |ui| cfg.lookups[i].edit(ui, i, buses));
                }
                if p.effect == Effect::Remap {
                    ui.push_id(("remap", i), |ui| cfg.remaps[i].edit(ui, i, buses));
                }
                if p.effect == Effect::Flow {
                    ui.push_id(("flow", i), |ui| cfg.flows[i].edit(ui));
                }
                if p.effect == Effect::Smear {
                    ui.push_id(("smear", i), |ui| cfg.smears[i].edit(ui, i, buses));
                }
                if p.effect == Effect::TimeMachine {
                    ui.push_id(("time", i), |ui| cfg.times[i].edit(ui, i, buses));
                }
                if p.effect == Effect::Light {
                    ui.push_id(("light", i), |ui| cfg.lights[i].edit(ui, i, buses));
                }
                if p.effect == Effect::Veins {
                    ui.push_id(("veins", i), |ui| cfg.veins[i].edit(ui));
                }
                if p.effect == Effect::Colony {
                    let asked = ui.push_id(("colony", i), |ui| cfg.colonies[i].edit(ui)).inner;
                    if let Some(notes) = asked { self.colony_notes = Some(Box::new((cfg.colonies[i].clone(), notes))); }
                }
                if p.effect == Effect::Pond {
                    let asked = ui.push_id(("pond", i), |ui| cfg.ponds[i].edit(ui)).inner;
                    match asked {
                        Some(pond::Ask::Write(bytes)) => self.pond_bytes = Some(Box::new((cfg.ponds[i].clone(), bytes))),
                        Some(pond::Ask::Listen(ear)) => self.pond_ear = Some((i, ear)),
                        None => {}
                    }
                }
                if p.effect == Effect::Media {
                    let mut editing = media::Editing {
                        clips: &mut cfg.clips,
                        library: &library,
                        only: only_media,
                        limit_mib: &mut cfg.media_memory_mib,
                        used: media_used,
                        size: [cfg.width, cfg.height],
                    };
                    ui.push_id(("media", i), |ui| cfg.media[i].edit(ui, i, &mut editing));
                }
                if let Effect::Source(kind) = p.effect {
                    ui.push_id(("generator", i), |ui| cfg.generators[i].edit(ui, kind));
                }
                if let Effect::Audio(kind) = p.effect {
                    ui.push_id(("audio", i), |ui| cfg.audio[i].edit(ui, kind));
                }
            }
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(buses < MAX_BUSES, egui::Button::new("Add bus"))
                    .on_hover_text(format!("A new bus after {}, copying it. Up to {MAX_BUSES}.", LABELS[buses - 1]))
                    .clicked()
                {
                    cfg.add_bus();
                }
                if ui
                    .add_enabled(buses > 1, egui::Button::new(format!("Remove {}", LABELS[buses - 1])))
                    .on_hover_text("Removes the last bus and its settings.")
                    .clicked()
                {
                    cfg.remove_bus();
                    self.studio.selected = self.studio.selected.min(cfg.passes.len() - 1);
                }
            });
            let buses = cfg.passes.len();
            ui.horizontal_wrapped(|ui| {
                ui.label("Display and scan");
                for (i, label) in LABELS.iter().enumerate().take(buses) {
                    ui.selectable_value(&mut cfg.output, i, *label);
                }
            });
            cfg.transition.edit(ui, cfg.output, buses);
            match cfg.plan() {
                Ok(p) => {
                    ui.small(format!(
                        "Targets and state {:.1} MiB",
                        p.target_bytes as f64 / 1048576.0
                    ));
                }
                Err(e) => {
                    ui.colored_label(egui::Color32::LIGHT_RED, e);
                    return;
                }
            }
        }
        if ui.button("Apply and clear history").clicked() {
            cfg.tidy_media();
            *saved = draft.0.then(|| Box::new(cfg.clone()));
            self.graph_dirty = true;
        }
    }

    /// Waits for the applied graph's media to decode, for a render.
    #[cfg_attr(target_os = "android", allow(dead_code))]
    pub(crate) fn wait_for_media(&self) -> Result<(), String> {
        match &self.backend {
            Backend::Hardware(gpu) => gpu.graph.as_ref().map_or(Ok(()), |g| g.wait_for_media(media::DECODE_TIME + std::time::Duration::from_secs(30))),
            _ => Ok(()),
        }
    }

    pub(crate) fn restore_graph(&mut self, settings: Option<Settings>) {
        self.modeler = Default::default();
        self.graph_draft = (settings.is_some(), settings.unwrap_or_default());
        self.graph_dirty = true;
    }

    // Swap before preparing the preview so egui never draws a retired texture ID.
    pub(crate) fn sync_graph(&mut self, saved: &mut Option<Box<Settings>>) {
        if !std::mem::take(&mut self.graph_dirty) {
            return;
        }
        self.graph_error = None;
        let Backend::Hardware(gpu) = &mut self.backend else {
            return;
        };
        let (w, h) = saved.as_deref().map_or((GPU_WIDTH, GPU_HEIGHT), |cfg| (cfg.width, cfg.height));
        if saved.is_none() && gpu.graph.is_none() {
            self.clear_feedback();
            return;
        }
        let device = &gpu.render_state.device;
        device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mut next = GpuPingPong::new(&gpu.render_state, w, h);
        next.media = gpu.media.clone();
        let shader = self
            .active_shader
            .as_ref()
            .map_or(FEEDBACK_SHADER_WGSL, |s| s.wgsl.as_str());
        let result = if let Some(cfg) = saved.as_deref().cloned() {
            Graph::new(&next, cfg, shader).map(|graph| next.graph = Some(graph))
        } else {
            next.replace_shader(shader)
        };
        let validation = block_on_wgpu_error(device, device.pop_error_scope());
        let allocation = block_on_wgpu_error(device, device.pop_error_scope());
        if let Some(error) = result
            .err()
            .or_else(|| allocation.or(validation).map(|e| e.to_string()))
        {
            self.graph_error = Some(error);
            *saved = gpu.graph.as_ref().map(|g| Box::new(g.cfg.clone()));
            return;
        }
        self.status_label = format!(
            "wgpu {} {w}×{h}",
            if saved.is_some() {
                "multipass"
            } else {
                "ping-pong"
            }
        );
        **gpu = next;
        self.clear_feedback();
    }
}

// Exact texel copies keep the presentation conversion independent of UV conventions.
const TRANSFER: &str = r#"
@group(0) @binding(0) var<uniform> controls: vec4<f32>;
@group(0) @binding(1) var routed: texture_2d<f32>;
@group(0) @binding(3) var history: texture_2d<f32>;
@vertex fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((i<<1u)&2u), f32(i&2u));
    return vec4<f32>(p*2.0-1.0,0.0,1.0);
}
@fragment fn fs_main(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(p.xy);
    let value = textureLoad(routed,pixel,0);
    return value;
}
"#;

/// Two layers of numbers that never change, for binding 8.
fn numbers(rs: &egui_wgpu::RenderState, label: &str, width: u32, height: u32, bytes: &[u8]) -> wgpu::TextureView {
    let size = wgpu::Extent3d { width, height, depth_or_array_layers: 2 };
    let texture = rs.device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    rs.queue.write_texture(
        wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
        bytes,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(width * 8), rows_per_image: Some(height) },
        size,
    );
    texture.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() })
}

pub(super) struct Graph {
    pub(super) kinetic: wgpu::Buffer,
    pub(super) helix: wgpu::Buffer,
    cfg: Settings,
    layout: wgpu::PipelineLayout,
    format: wgpu::TextureFormat,
    scene: wgpu::RenderPipeline,
    stages: Vec<Option<wgpu::RenderPipeline>>,
    colonies: Vec<Option<Box<field::Colony>>>,
    meshes: Vec<Option<Box<mesh::Stage>>>,
    times: Vec<Option<Box<time::Stage>>>,
    media: Vec<Option<Box<media::Stage>>>,
    lights: Vec<Option<Box<light::Stage>>>,
    present: wgpu::RenderPipeline,
    inspection: Option<inspector::Bindings>,
    /// Each bus's history ring, as long as Plan::ring says.
    views: Vec<Vec<wgpu::TextureView>>,
    /// Each bus's bind groups, one per tick of the plan's period.
    inputs: Vec<Vec<wgpu::BindGroup>>,
    outputs: Vec<wgpu::BindGroup>,
    /// The tick, modulo the plan's period.
    write: usize,
}

impl Graph {
    pub(super) fn new(gpu: &GpuPingPong, cfg: Settings, shader: &str) -> Result<Self, String> {
        let plan = cfg.plan()?;
        if (gpu.width, gpu.height) != (cfg.width, cfg.height) {
            return Err("Graph and presentation dimensions differ".into());
        }
        let rs = &gpu.render_state;
        let device = &rs.device;
        let format = if cfg.half_float {
            wgpu::TextureFormat::Rgba16Float
        } else {
            gpu.tex_format
        };
        let [uniform, input, sampling] = feedback_entries();
        let history = wgpu::BindGroupLayoutEntry {
            binding: 3,
            ..input
        };
        let secondary = wgpu::BindGroupLayoutEntry {
            binding: 4,
            ..input
        };
        let third = wgpu::BindGroupLayoutEntry {
            binding: 7,
            ..input
        };
        // A Time Machine's stored frames and their place; other buses bind stand-ins.
        let frames = wgpu::BindGroupLayoutEntry {
            binding: 8,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2Array,
                multisampled: false,
            },
            count: None,
        };
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("feedback bus layout"),
            entries: &[uniform, input, sampling, history, secondary,
                wgpu::BindGroupLayoutEntry { binding: 5, ..uniform },
                wgpu::BindGroupLayoutEntry { binding: 6, ..uniform }, third, frames,
                wgpu::BindGroupLayoutEntry { binding: 9, ..uniform }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("feedback graph"),
            bind_group_layouts: &[&bgl, &gpu.pipeline.get_bind_group_layout(1)],
            push_constant_ranges: &[],
        });
        let compile = |src: &str| GpuPingPong::compile_pipeline(rs, &layout, format, src);
        let scene = compile(shader)?;
        let present =
            GpuPingPong::compile_pipeline(rs, &layout, gpu.tex_format, &cfg.transition.shader())?;
        let n = cfg.passes.len();
        let mut meshes: Vec<_> = (0..n).map(|_| None).collect();
        let mut times: Vec<Option<Box<time::Stage>>> = (0..n).map(|_| None).collect();
        let mut media: Vec<Option<Box<media::Stage>>> = (0..n).map(|_| None).collect();
        let mut stages: Vec<_> = (0..n).map(|_| None).collect();
        for (i, p) in cfg.passes.iter().enumerate() {
            stages[i] = Some(match p.effect {
                Effect::Mesh => {
                    meshes[i] = Some(Box::new(mesh::Stage::new(rs, &layout, format, cfg.width, cfg.height, &cfg.meshes[i])?));
                    continue;
                }
                Effect::Media => {
                    media[i] = Some(Box::new(media::Stage::new(
                        rs, &layout, format, &gpu.media, cfg.media[i], &cfg.clips, cfg.width, cfg.height,
                    )?));
                    continue;
                }
                Effect::TimeMachine => {
                    times[i] = Some(Box::new(time::Stage::new(rs, &layout, format, cfg.times[i], cfg.width, cfg.height)?));
                    continue;
                }
                Effect::Scene | Effect::Light | Effect::Field(field::Kind::Physarum) => continue,
                Effect::Field(kind) => compile(&cfg.fields[i].shader(kind))?,
                Effect::Texture(kind) => compile(&cfg.textures[i].shader(kind))?,
                Effect::Source(kind) => compile(&cfg.generators[i].shader(kind))?,
                Effect::Audio(kind) => compile(&cfg.audio[i].shader(kind))?,
                Effect::Veins => compile(&cfg.veins[i].shader())?,
                Effect::Colony => compile(&cfg.colonies[i].shader())?,
                Effect::Pond => compile(&cfg.ponds[i].shader())?,
                Effect::Mobius => compile(FEEDBACK_SHADER_WGSL)?,
                Effect::Chladni => compile(&cfg.chladni[i].shader())?,
                Effect::Aquifer => compile(AQUIFER_SWARM_SHADER_WGSL)?,
                Effect::Copy => compile(TRANSFER)?,
                Effect::Process => compile(&cfg.processors[i].shader())?,
                Effect::Matte => compile(&cfg.mattes[i].shader())?,
                Effect::Lookup => compile(&cfg.lookups[i].shader())?,
                Effect::Remap => compile(&cfg.remaps[i].shader())?,
                Effect::Flow => compile(&cfg.flows[i].shader())?,
                Effect::Smear => compile(&cfg.smears[i].shader())?,
                Effect::Echo => compile(&TRANSFER.replace(
                    "return value;",
                    "return mix(value,textureLoad(history,pixel,0),clamp(controls.w,0.0,1.0));",
                ))?,
            });
        }
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::MirrorRepeat,
            address_mode_v: wgpu::AddressMode::MirrorRepeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let views: Vec<Vec<_>> = (0..n).map(|bus| {
            (0..plan.ring(bus))
                .map(|_| {
                    device
                        .create_texture(&wgpu::TextureDescriptor {
                            label: Some("visual bus history"),
                            size: wgpu::Extent3d {
                                width: cfg.width,
                                height: cfg.height,
                                depth_or_array_layers: 1,
                            },
                            mip_level_count: 1,
                            sample_count: 1,
                            dimension: wgpu::TextureDimension::D2,
                            format,
                            usage: wgpu::TextureUsages::TEXTURE_BINDING
                                | wgpu::TextureUsages::RENDER_ATTACHMENT,
                            view_formats: &[],
                        })
                        .create_view(&Default::default())
                })
                .collect()
        }).collect();
        let mut colonies: Vec<_> = (0..n).map(|_| None).collect();
        for (i, pass) in cfg.passes.iter().enumerate() {
            if pass.effect == Effect::Field(field::Kind::Physarum) {
                colonies[i] = Some(Box::new(field::Colony::new(
                    gpu,
                    format,
                    &plan,
                    &views,
                    i,
                    cfg.fields[i],
                )?));
            }
        }
        let mut lights: Vec<Option<Box<light::Stage>>> = (0..n).map(|_| None).collect();
        for (i, pass) in cfg.passes.iter().enumerate() {
            if pass.effect == Effect::Light {
                lights[i] = Some(Box::new(light::Stage::new(rs, &layout, format, cfg.lights[i], &plan, &views, &sampler, i)?));
            }
        }
        let kinetic = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Kinetic Sculpture"),
            size: 17 * 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let helix = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Double Helix pickup"),
            size: 64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let no_frames = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("no time machine frames"),
                size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: time::STORE_FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                ..Default::default()
            });
        let no_store = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("no time machine store"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM,
            mapped_at_creation: false,
        });
        let bind_all = |source: &wgpu::TextureView,
                        previous: &wgpu::TextureView,
                        auxiliary: &wgpu::TextureView,
                        third: &wgpu::TextureView,
                        frames: &wgpu::TextureView,
                        store: &wgpu::Buffer| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("visual bus inputs"),
                layout: &bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: gpu.uniform_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(source),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(&sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(previous),
                    },
                    wgpu::BindGroupEntry {
                        binding: 6,
                        resource: kinetic.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: helix.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::TextureView(auxiliary),
                    },
                    wgpu::BindGroupEntry {
                        binding: 7,
                        resource: wgpu::BindingResource::TextureView(third),
                    },
                    wgpu::BindGroupEntry {
                        binding: 8,
                        resource: wgpu::BindingResource::TextureView(frames),
                    },
                    wgpu::BindGroupEntry {
                        binding: 9,
                        resource: store.as_entire_binding(),
                    },
                ],
            })
        };
        let bind = |source: &wgpu::TextureView,
                    previous: &wgpu::TextureView,
                    auxiliary: &wgpu::TextureView,
                    third: &wgpu::TextureView| {
            bind_all(source, previous, auxiliary, third, &no_frames, &no_store)
        };
        // Veins, colonies and ponds are worked out here, once, and read by their shaders.
        let mut stills = Vec::with_capacity(n);
        for (i, pass) in cfg.passes.iter().enumerate() {
            stills.push(match pass.effect {
                Effect::Veins => Some(veins::grow(rs, cfg.veins[i], cfg.width, cfg.height)),
                Effect::Colony => Some(colony::live(rs, &cfg.colonies[i])?),
                Effect::Pond => Some(pond::fill(rs, &cfg.ponds[i])?),
                _ => None,
            });
        }
        let inputs = (0..n).map(|bus| {
            let still = stills[bus].as_ref().unwrap_or(&no_frames);
            (0..plan.period())
                .map(|w| {
                    let (source, slot, previous) = plan.reads(bus, w);
                    let (aux, tap) = plan.second_read(bus, w);
                    let (matte, matte_tap) = plan.third_read(bus, w);
                    bind_all(
                        &views[source][slot],
                        &views[bus][previous],
                        &views[aux][tap],
                        &views[matte][matte_tap],
                        still,
                        &no_store,
                    )
                })
                .collect()
        }).collect();
        // A Time Machine draws twice a tick: it stores its input with the bus's usual
        // inputs, then shows the stored frames through these.
        for (bus, time) in times.iter_mut().enumerate() {
            if let Some(time) = time {
                time.groups = (0..plan.period())
                    .map(|w| {
                        let (source, slot, previous) = plan.reads(bus, w);
                        let (aux, tap) = plan.second_read(bus, w);
                        let (matte, matte_tap) = plan.third_read(bus, w);
                        bind_all(
                            &views[source][slot],
                            &views[bus][previous],
                            &views[aux][tap],
                            &views[matte][matte_tap],
                            &time.frames,
                            &time.uniform,
                        )
                    })
                    .collect();
            }
        }
        for (bus, stage) in media.iter_mut().enumerate() {
            if let Some(stage) = stage {
                stage.groups = (0..plan.period())
                    .map(|w| {
                        let (source, slot, previous) = plan.reads(bus, w);
                        let (aux, tap) = plan.second_read(bus, w);
                        let (matte, matte_tap) = plan.third_read(bus, w);
                        bind_all(
                            &views[source][slot],
                            &views[bus][previous],
                            &views[aux][tap],
                            &views[matte][matte_tap],
                            &stage.picture,
                            &no_store,
                        )
                    })
                    .collect();
            }
        }
        for (bus, stage) in lights.iter_mut().enumerate() {
            if let Some(stage) = stage {
                stage.groups = (0..plan.period())
                    .map(|w| {
                        let (source, slot, previous) = plan.reads(bus, w);
                        let (aux, tap) = plan.second_read(bus, w);
                        let (ground, ground_tap) = plan.third_read(bus, w);
                        bind_all(
                            &views[source][slot],
                            &views[bus][previous],
                            &views[aux][tap],
                            &views[ground][ground_tap],
                            stage.picture(),
                            &no_store,
                        )
                    })
                    .collect();
            }
        }
        let target = cfg.transition.target(cfg.output);
        let outputs = (0..plan.period())
            .map(|w| {
                let v = &views[cfg.output][plan.slot(cfg.output, w)];
                bind(v, v, &views[target][plan.slot(target, w)], v)
            })
            .collect();
        Ok(Self {
            kinetic,
            helix,
            cfg,
            layout,
            format,
            scene,
            stages,
            colonies,
            meshes,
            times,
            media,
            lights,
            present,
            inspection: None,
            views,
            inputs,
            outputs,
            write: 0,
        })
    }

    /// Waits for every Media bus's picture to decode, so a render starts with them; the
    /// files that are missing or unreadable.
    pub(super) fn wait_for_media(&self, timeout: std::time::Duration) -> Result<(), String> {
        let until = std::time::Instant::now() + timeout;
        let mut errors: Vec<String> = self.media.iter().flatten().filter_map(|stage| stage.wait(until).err()).collect();
        // Buses showing the same file report it once.
        errors.sort();
        errors.dedup();
        if errors.is_empty() {
            Ok(())
        } else {
            Err(format!("Media can't be read: {}", errors.join("; ")))
        }
    }

    pub(super) fn replace(&mut self, rs: &egui_wgpu::RenderState, src: &str) -> Result<(), String> {
        self.scene = GpuPingPong::compile_pipeline(rs, &self.layout, self.format, src)?;
        Ok(())
    }

    pub(super) fn clear(&mut self, rs: &egui_wgpu::RenderState) {
        for colony in self.colonies.iter_mut().flatten() {
            colony.clear();
        }
        for time in self.times.iter_mut().flatten() {
            time.clear();
        }
        // A cleared simulation has alpha zero. Its first step seeds even
        // when a score reset occurs at a nonzero transport tick.
        clear_targets(
            rs,
            self.views.iter().enumerate().flat_map(|(i, ring)| {
                let seed =
                    matches!(self.cfg.passes[i].effect,Effect::Texture(kind) if kind.simulation()) || self.cfg.passes[i].effect==Effect::Field(field::Kind::Marble);
                let colour = if seed {
                    wgpu::Color::TRANSPARENT
                } else {
                    wgpu::Color::BLACK
                };
                ring.iter().map(move |view| (view, colour))
            }),
        );
        self.write = 0;
    }

    pub(super) fn encode(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        audio: &wgpu::BindGroup,
        dst: &wgpu::TextureView,
        queue: &wgpu::Queue,
        uniforms: &VisualUniforms,
    ) {
        let w = self.write;
        for i in 0..self.views.len() {
            let view = &self.views[i][w % self.views[i].len()];
            if let Some(mesh) = &self.meshes[i] {
                mesh.encode(encoder, view, &self.inputs[i][w], audio, queue, uniforms);
                continue;
            }
            if let Some(colony) = &mut self.colonies[i] {
                colony.encode(encoder, w, view, audio);
                continue;
            }
            if let Some(stage) = &mut self.media[i] {
                stage.encode(encoder, queue, view, w, uniforms, audio);
                continue;
            }
            if let Some(stage) = &self.lights[i] {
                stage.encode(encoder, view, w, audio);
                continue;
            }
            if let Some(time) = &mut self.times[i] {
                time.encode(encoder, queue, view, &self.inputs[i][w], w, audio);
                continue;
            }
            draw(
                encoder,
                view,
                self.stages[i].as_ref().unwrap_or(&self.scene),
                &self.inputs[i][w],
                audio,
                self.cfg.passes[i].effect.vertices(),
            );
        }
        draw(encoder, dst, &self.present, &self.outputs[w], audio, 3);
        self.write = (w + 1) % self.outputs.len();
    }
}

#[test]
#[ignore = "requires a wgpu adapter"]
fn graph_reads_current_then_delayed_frames_and_resets() {
    let rs = super::tests::headless_render_state();
    let mut gpu = GpuPingPong::new(&rs, 64, 36);
    let mut cfg = Settings {
        width: 64,
        height: 36,
        ..Default::default()
    };
    gpu.graph = Some(Graph::new(&gpu, cfg.clone(), FEEDBACK_SHADER_WGSL).unwrap());
    gpu.replace_shader(AQUIFER_SWARM_SHADER_WGSL).unwrap();
    gpu.step_composition(
        &Default::default(),
        &Default::default(),
        &Default::default(),
        None,
        None,
    );
    // A writes white, B reads A immediately, C taps B two ticks back,
    // D mixes C with its own previous output.
    cfg.passes[1].effect = Effect::Copy;
    cfg.passes[2] = Pass {
        effect: Effect::Copy,
        source: 1,
        delay: 2,
    };
    cfg.passes[3].delay = 0;
    let white = TRANSFER.replace("return value;", "return vec4<f32>(1.0);");
    for fp in [false, true] {
        cfg.half_float = fp;
        gpu.graph = Some(Graph::new(&gpu, cfg.clone(), &white).unwrap());
        for _ in 0..2 {
            gpu.graph.as_mut().unwrap().clear(&rs);
            for expected in [0, 0, 128, 191, 223] {
                gpu.step(
                    &VisualUniforms {
                        feedback_norm: 0.5,
                        ..Default::default()
                    },
                    &Default::default(),
                    &Default::default(),
                    None,
                    Some(Default::default()),
                );
                let _ = rs.device.poll(wgpu::Maintain::Wait);
                let read = gpu.optical_readback.as_mut().unwrap();
                let (_, rx) = read.pending.take().unwrap();
                rx.recv().unwrap().unwrap();
                let pixel = read.buffer.slice(..).get_mapped_range()[0];
                read.buffer.unmap();
                assert!(
                    (i32::from(pixel) - expected).abs() <= 1,
                    "got {pixel}, expected {expected}"
                );
            }
        }
    }
}

#[cfg(test)]
mod bus_tests {
    use super::*;

    #[test]
    fn four_bus_projects_load_and_graphs_grow_to_sixteen() {
        // A project saved before more buses: every per-bus list has four entries.
        let mut legacy = serde_json::to_value(Settings::default()).unwrap();
        let mut slow = serde_json::to_value(Settings::default().processors[0]).unwrap();
        slow["delay"] = 3.into();
        let default = serde_json::to_value(Settings::default().processors[0]).unwrap();
        legacy["processors"] = serde_json::json!([default, default, slow, default]);
        let cfg: Settings = serde_json::from_value(legacy).unwrap();
        assert_eq!(cfg.passes.len(), 4);
        assert_eq!(serde_json::to_value(cfg.processors[2]).unwrap()["delay"], 3);
        assert!(cfg.processors[3..].iter().all(|p| *p == Default::default()));
        // Saved again, the list stops at the last bus that differs from its default.
        let saved = serde_json::to_value(&cfg).unwrap();
        assert_eq!(saved["processors"].as_array().unwrap().len(), 3);
        assert_eq!(serde_json::from_value::<Settings>(saved).unwrap(), cfg);

        let mut cfg = Settings::default();
        while cfg.passes.len() < MAX_BUSES {
            cfg.add_bus();
        }
        cfg.output = MAX_BUSES - 1;
        cfg.lookups[15] = serde_json::from_value(serde_json::json!({"table": "Bus", "table_bus": 0, "table_delay": 4})).unwrap();
        cfg.passes[15].effect = Effect::Lookup;
        let plan = cfg.plan().unwrap();
        assert_eq!(plan.buses(), MAX_BUSES);
        // Each added bus copies the one before it this tick.
        assert_eq!(cfg.passes[9], Pass { effect: Effect::Copy, source: 8, delay: 0 });
        let saved = serde_json::to_string(&cfg).unwrap();
        assert_eq!(serde_json::from_str::<Settings>(&saved).unwrap(), cfg);
        cfg.add_bus();
        assert!(cfg.plan().is_err());
        let mut too_many = serde_json::to_value(Settings::default()).unwrap();
        too_many["mattes"] = serde_json::json!(vec![serde_json::Value::Null; MAX_BUSES + 1]);
        assert!(serde_json::from_value::<Settings>(too_many).is_err());
    }

    #[test]
    fn removing_a_bus_forgets_it_and_names_routes_left_behind() {
        let mut cfg = Settings::default();
        cfg.add_bus();
        cfg.passes[4] = Pass { effect: Effect::Lookup, source: 3, delay: 0 };
        cfg.lookups[4] = serde_json::from_value(serde_json::json!({"steps": 4})).unwrap();
        cfg.output = 4;
        assert!(cfg.plan().is_ok());
        cfg.remove_bus();
        assert_eq!((cfg.passes.len(), cfg.output), (4, 3));
        assert!(cfg.lookups.is_default());
        // A route to the removed bus is named rather than rewired.
        cfg.add_bus();
        cfg.passes[1].source = 4;
        cfg.passes[1].delay = 1;
        cfg.remove_bus();
        assert_eq!(cfg.plan().unwrap_err(), "Bus B reads bus E, which isn't in the graph");
        // One bus is the floor, and a transition that is off ignores its destination.
        let mut one = Settings { passes: vec![Pass { effect: Effect::Scene, source: 0, delay: 1 }], output: 0, ..Default::default() };
        assert!(one.plan().is_ok());
        one.remove_bus();
        assert_eq!(one.passes.len(), 1);
    }

    #[test]
    #[ignore = "requires a wgpu adapter"]
    fn sixteen_buses_deliver_every_delay_exactly() {
        let rs = super::super::tests::headless_render_state();
        let mut gpu = GpuPingPong::new(&rs, 64, 36);
        // A writes this tick's number; the rest copy down the chain with delays 3, 1, 5
        // and 2, so the rings differ in length (A 4, E 6, J 3, the rest 2).
        let mut cfg = Settings { width: 64, height: 36, ..Default::default() };
        cfg.passes = vec![Pass { effect: Effect::Scene, source: 0, delay: 1 }];
        for bus in 1..MAX_BUSES {
            let delay = match bus {
                1 => 3,
                3 => 1,
                5 => 5,
                10 => 2,
                _ => 0,
            };
            cfg.passes.push(Pass { effect: Effect::Copy, source: bus - 1, delay });
        }
        cfg.output = MAX_BUSES - 1;
        let tick = TRANSFER.replace("return value;", "return vec4<f32>(controls.xxx, 1.0);");
        let run = |gpu: &mut GpuPingPong, cfg: &Settings, lag: u32| {
            let mut graph = Graph::new(gpu, cfg.clone(), &tick).unwrap();
            graph.clear(&rs);
            gpu.graph = Some(graph);
            for t in 0..40_u32 {
                gpu.step(
                    &VisualUniforms { beat: t as f32 / 255.0, ..Default::default() },
                    &Default::default(),
                    &Default::default(),
                    None,
                    Some(Default::default()),
                );
                let _ = rs.device.poll(wgpu::Maintain::Wait);
                let read = gpu.optical_readback.as_mut().unwrap();
                let (_, rx) = read.pending.take().unwrap();
                rx.recv().unwrap().unwrap();
                let pixel = read.buffer.slice(..).get_mapped_range()[0];
                read.buffer.unmap();
                assert_eq!(u32::from(pixel), t.saturating_sub(lag), "tick {t}, lag {lag}");
            }
        };
        let plan = cfg.plan().unwrap();
        assert_eq!((0..MAX_BUSES).map(|b| plan.ring(b)).filter(|&r| r > 2).collect::<Vec<_>>(), [4, 6, 3]);
        for half_float in [false, true] {
            cfg.half_float = half_float;
            run(&mut gpu, &cfg, 11);
        }
        // L looks its table up in A nine ticks back: an auxiliary read from a deep ring.
        cfg.passes[11].effect = Effect::Lookup;
        cfg.lookups[11] = serde_json::from_value(serde_json::json!({"table": "Bus", "table_bus": 0, "table_delay": 9})).unwrap();
        run(&mut gpu, &cfg, 9);
    }
}
