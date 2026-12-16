//! A local recipe workbench. The working model, its undo history and its
//! camera stay private until the user explicitly stages a validated recipe.
use super::*;
use recipe::Recipe;
use serde_json::{json, Value};
mod preview;
mod shape;
use shape::{Kind, Selection};

struct Document {
    asset: Recipe,
    value: Value,
    revision: u64,
    undo: Vec<String>,
    redo: Vec<String>,
    grouping: bool,
    selection: Selection,
    message: Option<String>,
}
fn starter() -> Recipe {
    let mut value =
        json!({"schema":"armature.recipe.v0.1","name":"Vessel","parts":[],"materials":[]});
    Kind::Lathe.add(&mut value);
    Recipe::parse(value.to_string()).expect("valid starter")
}
impl Document {
    // Serde can also deserialize positional arrays into Rust structs.
    // The editor addresses fields by name, so require object notation.
    fn editable(asset: &Recipe) -> Result<Value, String> {
        let value: Value = serde_json::from_str(asset.source()).map_err(|e| e.to_string())?;
        let error = "Use named objects for Armature materials, parts and shapes";
        if !value["materials"]
            .as_array()
            .ok_or(error)?
            .iter()
            .all(Value::is_object)
        {
            return Err(error.into());
        }
        for part in value["parts"].as_array().ok_or(error)? {
            for s in part["shapes"].as_array().ok_or(error)? {
                if s["lathe"].is_object() || s["sweep"]["profile"].is_object() {
                    continue;
                }
                if !s["loft"]["sections"]
                    .as_array()
                    .ok_or(error)?
                    .iter()
                    .all(|section| section["profile"].is_object())
                {
                    return Err(error.into());
                }
            }
        }
        Ok(value)
    }
    fn new(asset: Recipe) -> Self {
        // Unknown metadata can be skipped by the typed recipe parser but
        // exceed the JSON editor's nesting or numeric limits.
        let value = match Self::editable(&asset) {
            Ok(value) => value,
            Err(e) => {
                let mut doc = Self::new(starter());
                doc.message = Some(format!("Cannot edit bus metadata ({e}). Opened Vessel."));
                return doc;
            }
        };
        Self {
            value,
            asset,
            revision: 0,
            undo: vec![],
            redo: vec![],
            grouping: false,
            selection: Selection::default(),
            message: None,
        }
    }
    fn replace(&mut self, asset: Recipe, value: Value) {
        self.value = value;
        self.asset = asset;
        self.revision += 1;
        self.message = None;
        self.selection = Selection::default();
        self.grouping = false;
    }
    fn remember(&mut self) {
        if self.undo.len() == 32 {
            self.undo.remove(0);
        }
        self.undo.push(self.asset.source().to_owned());
        self.redo.clear();
    }
    fn load(&mut self, source: Result<String, String>) {
        match source
            .and_then(Recipe::parse)
            .and_then(|a| Self::editable(&a).map(|v| (a, v)))
        {
            Ok((asset, value)) => {
                self.remember();
                self.replace(asset, value);
            }
            Err(e) => self.message = Some(e),
        }
    }
    fn history(&mut self, forward: bool) {
        let (from, to) = if forward {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        if let Some(text) = from.pop() {
            to.push(self.asset.source().to_owned());
            let value = serde_json::from_str(&text).unwrap();
            self.replace(
                Recipe::parse(text).expect("history contains only validated recipes"),
                value,
            );
        }
    }
    fn commit(&mut self, dragging: bool) {
        match Recipe::parse(self.value.to_string()) {
            Ok(asset) => {
                if !self.grouping {
                    self.remember();
                }
                self.grouping = dragging;
                self.asset = asset;
                self.revision += 1;
                self.message = None;
            }
            Err(e) => {
                self.value = serde_json::from_str(self.asset.source()).unwrap();
                self.message = Some(format!("Edit reverted • {e}"));
            }
        }
    }
    fn inspector(&mut self, ui: &mut egui::Ui) {
        if !ui.input(|i| i.pointer.primary_down()) {
            self.grouping = false;
        }
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            ui.label("Add part");
            for k in [Kind::Lathe, Kind::Sweep, Kind::Loft] {
                if ui.button(format!("+ {k:?}")).clicked() {
                    self.selection.select(k.add(&mut self.value));
                    changed = true;
                }
            }
        });
        changed |= self.selection.show(ui, &mut self.value);
        if changed {
            self.commit(ui.input(|i| i.pointer.primary_down()));
            ui.ctx().request_repaint();
        }
    }

    // Route only to the draft. Do not reset any live feedback, overwrite
    // other buses or retain a playback reference invalidated by a new recipe.
    fn stage(&self, draft: &mut (bool, Settings), bus: usize, display: bool) -> Result<(), String> {
        let mut next = draft.1.clone();
        let Some(pass) = next.passes.get_mut(bus) else {
            return Err(format!("Bus {} has been removed. Choose another destination.", LABELS[bus]));
        };
        pass.effect = Effect::Mesh;
        let m = &mut next.meshes[bus];
        m.model = Model::Recipe;
        m.recipe = Some(self.asset.clone());
        if rig::validate(m.recipe.as_ref(), m.playback.as_deref()).is_err() {
            m.playback = None;
        }
        if display {
            next.output = bus;
        }
        next.plan()?;
        *draft = (true, next);
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct Modeler {
    pub(crate) open: bool,
    document: Option<Document>,
    preview: Option<preview::Preview>,
    camera: preview::Camera,
    bus: Option<usize>,
    display: bool,
    path: String,
    error: Option<String>,
}

impl Modeler {
    pub(crate) fn launch(&mut self, bus: usize) {
        self.bus = Some(bus);
        self.open = true;
    }
    fn toolbar(doc: &mut Document, ui: &mut egui::Ui, path: &mut String) {
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(!doc.undo.is_empty(), egui::Button::new("Undo"))
                .clicked()
            {
                doc.history(false)
            }
            if ui
                .add_enabled(!doc.redo.is_empty(), egui::Button::new("Redo"))
                .clicked()
            {
                doc.history(true)
            }
            ui.separator();
            if ui.button("Vessel").clicked() {
                doc.load(Ok(starter().source().into()));
            }
            if ui.button("Coil").clicked() {
                doc.load(Ok(recipe::coil(3, 3, 6)));
            }
            if ui.button("Tidal Fan").clicked() {
                doc.load(Ok(recipe::FAN.into()));
            }
            if ui.button("Lever").clicked() {
                doc.load(Ok(recipe::SWITCH.into()));
            }
            ui.separator();
            if ui.button("Copy recipe JSON").clicked() {
                ui.ctx().copy_text(doc.asset.source().into());
            }
        });
        ui.collapsing("Import Armature recipe", |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.add(egui::TextEdit::singleline(path).hint_text("Local JSON path"));
                if ui.button("Load file").clicked() {
                    doc.load(recipe::load(path));
                }
            });
        });
    }
}

impl FeedbackViewport {
    pub(crate) fn model_window(&mut self, ctx: &egui::Context) {
        let modeler = &mut *self.modeler;
        if !modeler.open {
            modeler.preview = None;
            modeler.error = None;
            return;
        }
        let mut open = true;
        let draft = &mut self.graph_draft;
        let mut staged = None;
        egui::Window::new("Model studio")
            .open(&mut open)
            .default_size(egui::vec2(872., 660.))
            .frame(
                egui::Frame::window(&ctx.style())
                    .fill(ctx.style().visuals.window_fill().to_opaque()),
            )
            .min_width(280.)
            .vscroll(true)
            .show(ctx, |ui| {
                let Backend::Hardware(live) = &self.backend else {
                    ui.label("Model studio needs wgpu. Saved recipes are retained.");
                    return;
                };
                let bus = *modeler.bus.get_or_insert_with(|| {
                    let cfg = &draft.1;
                    if cfg.passes.get(cfg.output).is_some_and(|p| p.effect == Effect::Mesh) {
                        cfg.output
                    } else {
                        cfg.passes
                            .iter()
                            .position(|p| p.effect == Effect::Mesh)
                            .unwrap_or(0)
                    }
                });
                let doc = modeler.document.get_or_insert_with(|| {
                    modeler.display = !draft.0;
                    Document::new(draft.1.meshes[bus].recipe.clone().unwrap_or_else(starter))
                });
                Self::model_routing(
                    ui,
                    doc,
                    draft,
                    bus,
                    &mut modeler.bus,
                    &mut modeler.display,
                    &mut staged,
                );
                ui.separator();
                Modeler::toolbar(doc, ui, &mut modeler.path);
                ui.separator();
                if modeler.preview.is_none() && modeler.error.is_none() {
                    match preview::Preview::new(&live.render_state, &doc.asset, doc.revision) {
                        Ok(view) => modeler.preview = Some(view),
                        Err(e) => modeler.error = Some(e),
                    }
                }
                let mut view = |ui: &mut egui::Ui, doc: &Document| {
                    ui.horizontal_wrapped(|ui| {
                        let (v, i) = doc.asset.buffers();
                        ui.strong(doc.asset.name());
                        ui.small(format!(
                            "{} vertices · {} triangles",
                            v.len() / 32,
                            i.len() / 12
                        ));
                    });
                    if let Some(view) = &mut modeler.preview {
                        view.show(ui, doc, &mut modeler.camera);
                    }
                    if let Some(e) = &modeler.error {
                        ui.colored_label(egui::Color32::LIGHT_RED, e);
                    }
                    if let Some(e) = &doc.message {
                        ui.colored_label(egui::Color32::LIGHT_RED, e);
                    }
                };
                if ui.available_width() >= 760. {
                    ui.columns(2, |cols| {
                        view(&mut cols[0], doc);
                        doc.inspector(&mut cols[1]);
                    });
                } else {
                    view(ui, doc);
                    ui.separator();
                    doc.inspector(ui);
                }
            });
        modeler.open = open;
        if let Some(bus) = staged {
            self.studio.selected = bus;
            self.studio.open = true;
            modeler.open = false;
        }
    }
    fn model_routing(
        ui: &mut egui::Ui,
        doc: &mut Document,
        draft: &mut (bool, Settings),
        bus: usize,
        destination: &mut Option<usize>,
        display: &mut bool,
        staged: &mut Option<usize>,
    ) {
        ui.horizontal_wrapped(|ui| {
            ui.strong("Destination");
            for (i, label) in LABELS.iter().enumerate().take(draft.1.passes.len()) {
                ui.selectable_value(destination, Some(i), *label);
            }
            let bus = destination.unwrap_or(bus);
            let current = &draft.1.meshes[bus];
            if ui
                .add_enabled(current.recipe.is_some(), egui::Button::new("Load from bus"))
                .clicked()
            {
                doc.load(Ok(current.recipe.as_ref().unwrap().source().into()));
            }
            ui.checkbox(display, "Display bus");
            if ui.button(format!("Stage on {}", LABELS[bus])).clicked() {
                match doc.stage(draft, bus, *display) {
                    Ok(()) => *staged = Some(bus),
                    Err(e) => doc.message = Some(e),
                }
            }
        });
        ui.small("Staging replaces the destination in Visual Patch Studio. Apply there to go live, then save the project.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_is_one_edit_and_bad_geometry_rolls_back() {
        let mut doc = Document::new(starter());
        let initial = doc.asset.clone();
        for radius in [0.3, 0.45, 0.55] {
            doc.value["parts"][0]["shapes"][0]["lathe"]["stations"][0][1] = json!(radius);
            doc.commit(true);
        }
        assert_eq!(doc.undo.len(), 1);
        let edited = doc.asset.clone();
        assert_ne!(initial.buffers().0, edited.buffers().0);
        doc.value["parts"][0]["shapes"][0]["lathe"]["segments"] = json!(999);
        doc.commit(false);
        assert!(doc.message.is_some());
        assert_eq!(
            doc.value,
            serde_json::from_str::<Value>(edited.source()).unwrap()
        );
        doc.history(false);
        assert_eq!(doc.asset, initial);
        doc.history(true);
        assert_eq!(doc.asset, edited);
        doc.history(false);
        doc.load(Ok(recipe::FAN.into()));
        assert!(doc.redo.is_empty());
    }

    #[test]
    fn staging_preserves_rig_material_and_other_buses_or_fails_atomically() {
        let mut doc = Document::new(Recipe::parse(recipe::SWITCH.into()).unwrap());
        let rig = doc.value["rig"].clone();
        for k in [Kind::Lathe, Kind::Sweep, Kind::Loft] {
            k.add(&mut doc.value);
            doc.commit(false);
            assert_eq!(doc.message, None);
        }
        assert_eq!(doc.value["rig"], rig);
        let mut draft = (false, Settings::default());
        let m = &mut draft.1.meshes[1];
        m.material = serde_json::from_value(json!({"mode":"Paint"})).unwrap();
        m.playback = Some(
            serde_json::from_value(
                json!({"clip":"THROW_ON","mode":"Loop","speed":100,"position":0,"lane":6}),
            )
            .unwrap(),
        );
        let before = draft.1.clone();
        doc.stage(&mut draft, 1, true).unwrap();
        assert!(draft.0);
        assert_eq!(draft.1.output, 1);
        assert_eq!(draft.1.passes[0], before.passes[0]);
        assert_eq!(draft.1.meshes[1].material, before.meshes[1].material);
        assert_eq!(draft.1.meshes[1].playback, before.meshes[1].playback);
        assert_eq!(draft.1.meshes[1].recipe.as_ref(), Some(&doc.asset));
        Document::new(starter())
            .stage(&mut draft, 1, false)
            .unwrap();
        assert!(draft.1.meshes[1].playback.is_none());
        draft.1.width = 0;
        let invalid = draft.clone();
        assert!(doc.stage(&mut draft, 2, true).is_err());
        assert_eq!(draft, invalid);
    }
}
