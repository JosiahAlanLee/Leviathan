// SPDX-License-Identifier: BSD-3-Clause
//! Third-party plugins behind Patch Studio's `Plugin` nodes: the menu of what
//! is installed, their parameters, and their place in the project file.
#[cfg(target_os = "linux")]
#[path = "canvas_rack.rs"]
pub(crate) mod canvas_rack;
use crate::audio::AudioCommand;
use crate::project::Project;
use eframe::egui;
use leviathan_dsp::patchbay::{PatchGraph, PatchModule, MAX_PATCH_NODES};
use leviathan_plugins::{Info, Load, Loading, Plugin, Scan, Stage, Transport, AU, BLOCK, VST3};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Hidden command-line flag: describe one plugin file, then exit.
pub(crate) const SCAN_FLAG: &str = "--scan-plugin-file";
const CLAP: &str = "clap";
/// Read a plugin's state back once its controls have been still this long.
const SETTLE: Duration = Duration::from_millis(500);

/// Audio halves for an offline render, by node ID.
pub(crate) type Stages = Vec<(u16, Box<Stage>)>;

fn is_zero(lanes: &u8) -> bool { *lanes == 0 }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StoredPlugin {
    pub node: u16,
    pub format: String,
    pub id: String,
    pub name: String,
    /// File name only. A full path would not survive another machine, and
    /// would publish the author's folders with the project.
    pub file: String,
    /// The plugin's own saved state, in base64.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub state: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edits: Vec<(u32, f64)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modulation: Option<(u32, f32)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_port: Option<usize>,
    /// Tracker lanes that play this plugin, one bit each.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub lanes: u8,
    /// Beat, then optional (stable parameter ID, normalized depth, Hz).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub motion: Vec<(f64, Option<(u32, f32, f32)>)>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub motion_bypassed: bool,
    /// Absolute values per stable parameter id, in transport beats. VST3 uses
    /// normalized values; CLAP and Audio Units use each parameter's native units.
    #[serde(default,skip_serializing_if="BTreeMap::is_empty")]
    pub curves:BTreeMap<u32,Vec<(f64,f64)>>,
    #[serde(default,skip_serializing_if="BTreeMap::is_empty")]
    pub macro_ranges:BTreeMap<u32,(f64,f64)>,
}

impl StoredPlugin {
    pub fn valid_motion(&self) -> bool {
        self.macro_ranges.len()<=64 && self.macro_ranges.iter().all(|(&id,&(a,b))|id!=u32::MAX && a.is_finite() && b.is_finite())
        && self.curves.len()<=64 && self.curves.iter().all(|(&id,p)| id!=u32::MAX && !p.is_empty() &&
            p.windows(2).all(|w|w[0].0<w[1].0) && p.iter().all(|&(b,v)|b.is_finite() && b>=0. && v.is_finite()))
            && self.motion.windows(2).all(|w| w[0].0 < w[1].0)
            && self.motion.iter().all(|(beat, route)| beat.is_finite() && *beat >= 0.
                && route.is_none_or(|(id,d,h)| id != u32::MAX && (-1.0..=1.).contains(&d)
                    && (h == 0. || (0.05..=12.).contains(&h))))
    }

    /// Load it, waiting for a plugin that takes its time.
    fn load(&self, rate: u32, offline: bool) -> Result<(Plugin, Box<Stage>), String> {
        let loaded = match self.start(rate, offline)? {
            Load::Ready(plugin, stage) => Ok((plugin, stage)),
            Load::Later(loading) => loading.wait(),
        };
        self.finish(loaded, offline)
    }

    /// Begin loading it. Whatever comes of that goes to `finish`.
    fn start(&self, rate: u32, offline: bool) -> Result<Load, String> {
        if ![CLAP, VST3, AU].contains(&self.format.as_str()) {
            return Err(format!("{} uses the {:?} format, which this version cannot load.", self.name, self.format));
        }
        if self.format == AU && cfg!(not(target_os = "macos")) {
            return Err(format!("{} is an Audio Unit, which only works on macOS.", self.name));
        }
        if self.format != CLAP {
            let format = format_name(&self.format);
            if !self.macro_ranges.is_empty() {
                return Err(format!("{} uses {format} macro learning, which is not implemented yet.", self.name));
            }
            if self.output_port.is_some_and(|port| port != 0) {
                return Err(format!("{} uses an auxiliary {format} output, which is not implemented yet.", self.name));
            }
        }
        let state = if self.state.is_empty() { None } else {
            Some(crate::pcm::decode_bytes(&self.state).map_err(|e| format!("{} has damaged settings: {e}", self.name))?)
        };
        let mut problem = format!("{} is not installed ({}).", self.name, self.file);
        for path in leviathan_plugins::find(&self.file) {
            if leviathan_plugins::format_for_path(&path) != Some(self.format.as_str()) {
                continue;
            }
            match Plugin::start(&path, &self.id, state.as_deref(), &self.edits, rate, offline) {
                Ok(load) => return Ok(load),
                Err(error) => problem = self.failure(&error),
            }
        }
        Err(problem)
    }

    fn failure(&self, error: &str) -> String { format!("{} did not load: {error}", self.name) }

    /// Check a loaded plugin against the project and give it the project's routes.
    fn finish(&self, loaded: Result<(Plugin, Stage), String>, offline: bool) -> Result<(Plugin, Box<Stage>), String> {
        let (plugin, mut stage) = loaded.map_err(|error| self.failure(&error))?;
        if self.output_port.is_some_and(|port| !stage.select_output(port)) {
            drop(stage);
            return Err(format!("{} has no such output port.", self.name));
        }
        if stage.latency() as usize > crate::patch_host::MAX_STAGE {
            drop(stage);
            return Err(format!("{} needs {} samples of delay. The host supports {} per plugin.",
                self.name, plugin.latency(), crate::patch_host::MAX_STAGE));
        }
        plugin.set_lanes(self.lanes);
        if !plugin.modulate(self.modulation) {
            drop(stage);
            return Err(format!("{} no longer supports the saved Mod CV target.", self.name));
        }
        // Canvas handles live overdubs. Otherwise the stage reads the
        // immutable take directly from its own block transport.
        let canvas = cfg!(target_os="linux") && std::env::var("LEVIATHAN_CANVAS").as_deref()==Ok("1");
        if !self.motion_bypassed && (offline || !canvas) {
            let mut points = Vec::with_capacity(self.motion.len());
            for &(beat, route) in &self.motion {
                let native = if let Some((id, depth, hz)) = route {
                    let Some(p) = plugin.params().iter().find(|p| p.id.get()==id && p.modulatable) else {
                        drop(stage);
                        return Err(format!("{} cannot modulate saved parameter {id}", self.name));
                    };
                    Some((id, (p.max-p.min) as f32 * depth, hz))
                } else { None };
                points.push((beat, native));
            }
            stage.set_motion(points)
                .map_err(|error| format!("{} cannot restore its motion: {error}", self.name))?;
        }
        if offline || !canvas {
            for (&id,points) in &self.curves {
                let Some(p)=plugin.params().iter().find(|p|p.id.get()==id && !p.read_only) else {
                    drop(stage);return Err(format!("{} missing automated parameter {id}",self.name));
                };
                stage.add_curve(p.id,points.iter().map(|&(b,v)|(b,v.clamp(p.min,p.max))).collect())
                    .map_err(|error| format!("{} cannot restore its automation: {error}", self.name))?;
            }
        }
        Ok((plugin, Box::new(stage)))
    }
}

/// The formats this system can load, for messages.
#[cfg(not(target_os = "android"))]
const FORMATS: &str = if cfg!(target_os = "macos") { "CLAP, VST3 or Audio Unit" } else { "CLAP or VST3" };

fn format_name(format: &str) -> String {
    if format == AU { "Audio Unit".into() } else { format.to_uppercase() }
}

fn plugin_nodes(graph: &PatchGraph) -> impl Iterator<Item = (u16, bool)> + '_ {
    graph.nodes[..usize::from(graph.node_count).min(MAX_PATCH_NODES)].iter()
        .filter(|node| matches!(node.module, PatchModule::Plugin))
        .map(|node| (node.id, node.bypassed))
}

/// Load a project's plugins for a file render. Call on the thread that will
/// keep the `Plugin`s. Fails rather than quietly rendering without one.
pub(crate) fn prepare_offline(project: &Project, rate: u32) -> Result<(Vec<Plugin>, Stages), String> {
    let settings = &project.instruments.patch_studio;
    let graph = settings.to_graph();
    let (mut plugins, mut stages) = (Vec::new(), Vec::new());
    if graph.is_empty() {
        return Ok((plugins, stages));
    }
    for (node, _) in plugin_nodes(&graph).filter(|(_, bypassed)| !bypassed) {
        let stored = settings.plugins.iter().find(|p| p.node == node)
            .ok_or_else(|| format!("Plugin #{node} has no plugin chosen. Bypass or remove it to export."))?;
        let (plugin, stage) = stored.load(rate, true).map_err(|e| format!("{e} Bypass or remove it to export."))?;
        plugins.push(plugin);
        stages.push((node, stage));
    }
    Ok((plugins, stages))
}

#[derive(Default)]
struct WindowTake {
    base: BTreeMap<u32, f64>,
    touched: std::collections::BTreeSet<u32>,
    last: Option<f64>,
}

impl WindowTake {
    fn point(&mut self, spec: &mut StoredPlugin, beat: f64, id: u32, value: f64) {
        let Some(&start) = self.base.get(&id) else { return };
        if !beat.is_finite() || beat < 0. || !value.is_finite() { return; }
        if !self.touched.contains(&id) {
            if start == value || (spec.curves.len() >= 64 && !spec.curves.contains_key(&id)) {
                return;
            }
            self.touched.insert(id);
            spec.curves.insert(id, vec![(0., start)]);
        }
        let Some(points) = spec.curves.get_mut(&id) else { return };
        if let Some(prev) = points.last_mut() {
            if beat < prev.0 || prev.1 == value { return; }
            if beat == prev.0 {
                prev.1 = value;
                return;
            }
        }
        points.push((beat, value));
    }
}

impl Live {
    fn arm_window(&mut self) {
        while self.plugin.editor_change().is_some() {}
        let mut take = WindowTake::default();
        for i in 0..self.plugin.params().len() {
            let p = &self.plugin.params()[i];
            if p.read_only { continue; }
            let (id, lo, hi) = (p.id.get(), p.min, p.max);
            if let Some(v) = self.plugin.value(i).filter(|v| v.is_finite()) {
                take.base.insert(id, v.clamp(lo, hi));
            }
        }
        // Suspend earlier automation while writing. Canvas also yields this node.
        let _ = self.plugin.replace_curves(&BTreeMap::new());
        self.take = Some(take);
    }

    fn finish_window(&mut self, spec: &StoredPlugin) {
        self.take = None;
        self.unsaved = Some(Instant::now());
        if std::env::var("LEVIATHAN_CANVAS").as_deref() != Ok("1") {
            if let Err(error) = self.plugin.replace_curves(&spec.curves) {
                self.window_error = Some(error);
            }
        }
    }

    fn record_window(&mut self, spec: &mut StoredPlugin, (beat, playing): (f64, bool)) {
        let Some(take) = &mut self.take else { return };
        let rewind = take.last.is_some_and(|last| beat < last);
        while let Some((at, id, v)) = self.plugin.editor_change() {
            if !playing || rewind { continue; }
            if let Some(p) = self.plugin.params().iter().find(|p| p.id.get() == id && !p.read_only) {
                take.point(spec, at, id, v.clamp(p.min, p.max));
            }
        }
        if rewind || (!playing && take.last.is_some()) || !self.plugin.editor_open() {
            self.finish_window(spec);
        } else if playing {
            take.last = Some(beat);
        }
    }
}

struct Live {
    plugin: Plugin,
    /// Kept here only while there is no audio device to run it.
    parked: Option<Box<Stage>>,
    /// The control last moved. Shown until the plugin has caught up.
    moved: Option<(usize, f64, Instant)>,
    unsaved: Option<Instant>,
    /// Why the plugin's own window last failed to open.
    window_error: Option<String>,
    take: Option<WindowTake>,
}

#[derive(Default)]
enum Catalog {
    #[default]
    Unread,
    Reading(mpsc::Receiver<Scan>),
    Ready(Scan),
}

#[derive(Default)]
pub struct PluginRack {
    #[cfg(target_os = "linux")]
    canvas: canvas_rack::Link,
    /// The beat, and whether the song is playing.
    clock: (f64, bool),
    /// Everything chosen this session, so undoing a delete brings it back.
    stored: BTreeMap<u16, StoredPlugin>,
    live: BTreeMap<u16, Live>,
    /// On their way. Dropping one gives it up.
    loading: BTreeMap<u16, Loading>,
    errors: BTreeMap<u16, String>,
    /// Waiting for the audio thread to give up their other halves.
    closing: Vec<Plugin>,
    device: (u32, bool),
    catalog: Catalog,
    menu_filter: String,
    filter: String,
}

impl PluginRack {
    #[cfg(target_os="linux")]
    #[cfg(debug_assertions)]
    pub fn motion_finished(&self) -> bool {
        self.canvas.finished()
    }

    pub fn transport(&mut self, cv: &leviathan_core::CvFrame) {
        self.clock = (cv.beat, cv.run_v > 2.5);
        #[cfg(target_os = "linux")]
        {
            self.canvas.clock = self.clock;
        }
    }

    pub fn choose(&mut self, node: u16, info: &Info) {
        self.stored.insert(node, StoredPlugin {
            node,
            format: info.format.clone(),
            id: info.id.clone(),
            name: info.name.clone(),
            file: info.path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            state: String::new(), edits: Vec::new(), modulation: None, output_port: None, lanes: 0, motion: vec![], motion_bypassed: false, curves:Default::default(), macro_ranges:Default::default(),
        });
    }

    /// Let one more tracker lane play the plugin at `node`.
    pub fn play_from(&mut self, node: u16, lane: usize) {
        if let Some(stored) = self.stored.get_mut(&node) { stored.lanes |= 1 << lane; }
    }

    pub fn stored(&self, graph: &PatchGraph) -> Vec<StoredPlugin> {
        plugin_nodes(graph).filter_map(|(node, _)| self.stored.get(&node).cloned()).collect()
    }

    /// Replace everything with a loaded project's plugins. They start on the
    /// next `poll`; the audio thread drops the old ones with the old project.
    pub fn restore(&mut self, plugins: &[StoredPlugin]) {
        self.stored = plugins.iter().map(|p| (p.node, p.clone())).collect();
        self.errors.clear();
        self.close_all();
    }

    fn close_all(&mut self) {
        self.loading.clear();
        #[cfg(target_os = "linux")]
        self.canvas.invalidate();
        // `parked` halves drop here, before the plugins they belong to.
        self.closing.extend(std::mem::take(&mut self.live).into_values().map(|mut live| {
            live.plugin.close_editor();
            live.plugin
        }));
    }

    /// Read every running plugin's settings, so a save includes the latest.
    pub fn capture(&mut self) -> Result<(), String> {
        let nodes: Vec<u16> = self.live.keys().copied().collect();
        for node in nodes {
            self.capture_node(node);
            if let Some(error) = self.errors.get(&node) { return Err(error.clone()); }
        }
        Ok(())
    }

    fn capture_node(&mut self, node: u16) {
        let (Some(live), Some(stored)) = (self.live.get_mut(&node), self.stored.get_mut(&node)) else { return };
        live.unsaved = None;
        match live.plugin.snapshot() {
            Ok((state, edits)) => {
                stored.state = state.map_or_else(String::new, |bytes| crate::pcm::encode_bytes(&bytes));
                stored.edits = edits;
                self.errors.remove(&node);
            }
            Err(error) => { self.errors.insert(node, format!("Could not read its settings: {error}")); }
        }
    }

    /// Once per frame: run what the graph asks for, close what it no longer has.
    pub fn poll(&mut self, ctx: &egui::Context, graph: &PatchGraph, rate: u32, running: bool) -> Vec<AudioCommand> {
        let mut commands = Vec::new();
        if self.device != (rate, running) {
            // A new device means a new sample rate or a new, empty audio thread.
            let _ = self.capture();
            self.close_all();
            self.device = (rate, running);
        }
        self.closing.retain_mut(|plugin| !plugin.collect_retired());

        let wanted: Vec<u16> = plugin_nodes(graph).map(|(node, _)| node).collect();
        let removed: Vec<u16> = self.live.keys().copied().filter(|node| !wanted.contains(node)).collect();
        for node in removed {
            self.unload(node, &mut commands);
        }
        self.errors.retain(|node, _| wanted.contains(node));
        self.loading.retain(|node, _| {
            let keep = wanted.contains(node);
            // If this was a reload, the old audio half is still there.
            if !keep && running { commands.push(AudioCommand::RemovePlugin(*node)); }
            keep
        });
        for node in wanted {
            if self.live.contains_key(&node) || self.errors.contains_key(&node) {
                continue;
            }
            let loaded = match (self.stored.get(&node), self.loading.get_mut(&node)) {
                (None, _) => Err("No plugin chosen.".into()),
                (Some(stored), Some(loading)) => {
                    let Some(loaded) = loading.poll() else { continue };
                    self.loading.remove(&node);
                    stored.finish(loaded, false)
                }
                (Some(stored), None) => match stored.start(rate, false) {
                    Ok(Load::Ready(plugin, stage)) => stored.finish(Ok((plugin, stage)), false),
                    Ok(Load::Later(loading)) => { self.loading.insert(node, loading); continue; }
                    Err(error) => Err(error),
                },
            };
            match loaded {
                Ok((plugin, stage)) => {
                    let mut live = Live { plugin, parked: None, moved: None, unsaved: Some(Instant::now()), window_error: None, take: None };
                    #[cfg(target_os = "linux")]
                    let stage = {
                        let mut stage = stage;
                        if let Ok(slot) = std::env::var(format!("LEV_EDITOR_{node}")) {
                            if let Ok(xid) = slot.parse() {
                                eprintln!("Editor {node} {:?}", live.plugin.attach_editor(xid, &mut stage));
                            }
                        }
                        stage
                    };
                    if running {
                        commands.push(AudioCommand::InstallPlugin { node, stage });
                    } else {
                        live.parked = Some(stage);
                    }
                    self.live.insert(node, live);
                }
                Err(error) => {
                    self.errors.insert(node, error);
                    // After a failed reload the old audio half is still there.
                    if running { commands.push(AudioCommand::RemovePlugin(node)); }
                }
            }
        }

        let mut settled = Vec::new();
        for (&node, live) in &mut self.live {
            if let Some(stage) = &mut live.parked {
                // Controls only take effect when the plugin processes.
                for _ in 0..BLOCK { stage.push([0.0; 2], Transport::default()); }
            }
            let was_open = live.plugin.editor_open();
            let mut dirty = live.plugin.idle();
            if let Some(spec) = self.stored.get_mut(&node) {
                live.record_window(spec, self.clock);
            }
            // Not every editor reports its changes, so look once it closes.
            dirty |= was_open && !live.plugin.editor_open();
            if let Some(stored) = self.stored.get(&node) {
                // Revalidate after a parameter rescan, even with the inspector closed.
                if stored.modulation.is_some() { live.plugin.modulate(stored.modulation); }
            }
            if dirty {
                live.unsaved = Some(Instant::now());
            }
            if live.unsaved.is_some_and(|at| at.elapsed() >= SETTLE) {
                settled.push(node);
            }
        }
        #[cfg(target_os = "linux")]
        self.canvas.tick(ctx, &mut self.live, &mut self.stored, graph);
        #[cfg(target_os = "linux")]
        let canvas = self.canvas.connected();
        #[cfg(not(target_os = "linux"))]
        let canvas = false;
        if !canvas {
            for live in self.live.values_mut().filter(|l| l.take.is_none()) {
                while live.plugin.editor_change().is_some() {}
            }
        }
        for node in settled {
            self.capture_node(node);
        }
        if !self.live.is_empty() || !self.loading.is_empty() || !self.closing.is_empty() {
            // Plugins expect their main-thread time even when the user is idle.
            ctx.request_repaint_after(Duration::from_millis(if std::env::var_os("LEV_EDITOR_3").is_some(){12}
                else if self.live.values().any(|live| live.plugin.editor_open()) {16} else {50}));
        }
        commands
    }

    fn unload(&mut self, node: u16, commands: &mut Vec<AudioCommand>) {
        self.capture_node(node);
        #[cfg(target_os = "linux")]
        self.canvas.invalidate();
        if let Some(mut live) = self.live.remove(&node) {
            live.plugin.close_editor();
            if live.parked.is_none() {
                commands.push(AudioCommand::RemovePlugin(node));
            }
            self.closing.push(live.plugin);
        }
    }

    /// The "+ Plugins" menu. Returns the plugin picked, if any.
    #[cfg(not(target_os = "android"))]
    pub fn menu(&mut self, ui: &mut egui::Ui) -> Option<Info> {
        if let Catalog::Reading(receiver) = &self.catalog {
            match receiver.try_recv() {
                Ok(scan) => self.catalog = Catalog::Ready(scan),
                Err(mpsc::TryRecvError::Disconnected) => self.catalog = Catalog::Ready(Scan::default()),
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        let mut picked = None;
        let mut rescan = false;
        ui.set_min_width(280.0);
        match &self.catalog {
            Catalog::Unread => rescan = true,
            Catalog::Reading(_) => {
                ui.horizontal(|ui| { ui.spinner(); ui.label("Looking for plugins…"); });
                ui.ctx().request_repaint_after(Duration::from_millis(100));
            }
            Catalog::Ready(scan) => {
                let usable = |info: &&Info| info.effect || info.instrument;
                if scan.plugins.iter().any(|info| usable(&info)) {
                    ui.add(egui::TextEdit::singleline(&mut self.menu_filter).hint_text("Filter"));
                    let filter = self.menu_filter.to_lowercase();
                    egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                        for (heading, instruments) in [("Instruments", true), ("Effects", false)] {
                            let mut shown = scan.plugins.iter().filter(usable).filter(|info| info.instrument == instruments
                                && format!("{} {}", info.name, info.vendor).to_lowercase().contains(&filter)).peekable();
                            if shown.peek().is_none() { continue; }
                            ui.strong(heading);
                            for info in shown {
                                let vendor = if info.vendor.is_empty() { String::new() } else { format!(" · {}", info.vendor) };
                                let label = format!("{} · {}{}", info.name, format_name(&info.format), vendor);
                                if ui.button(label).clicked() { picked = Some(info.clone()); }
                            }
                        }
                    });
                } else {
                    ui.label(format!("No {FORMATS} instruments or effects found."));
                }
                let others = scan.plugins.iter().filter(|info| !usable(info)).count();
                if others > 0 {
                    ui.small(format!("{others} note tools or other plugins are installed that Leviathan cannot use yet."));
                }
                if !scan.failed.is_empty() {
                    let details: Vec<String> = scan.failed.iter().map(|(path, why)| format!("{}: {why}", path.display())).collect();
                    ui.small(format!("{} files could not be read", scan.failed.len())).on_hover_text(details.join("\n"));
                }
                ui.separator();
                rescan = ui.button("Look again").clicked();
            }
        }
        if rescan {
            let (sender, receiver) = mpsc::channel();
            let ctx = ui.ctx().clone();
            std::thread::spawn(move || {
                let scan = std::env::current_exe().map_or_else(
                    |_| Scan::default(), |program| leviathan_plugins::scan(&program, SCAN_FLAG));
                let _ = sender.send(scan);
                ctx.request_repaint();
            });
            self.catalog = Catalog::Reading(receiver);
        }
        picked
    }

    pub fn inspector(&mut self, ui: &mut egui::Ui, node: u16) {
        if let Some(stored) = self.stored.get(&node) {
            ui.strong(&stored.name);
        }
        let mut reload = false;
        if self.loading.contains_key(&node) {
            ui.horizontal(|ui| { ui.spinner(); ui.label("Loading…"); });
        }
        if let Some(error) = self.errors.get(&node) {
            ui.colored_label(ui.visuals().error_fg_color, error);
            if !self.live.contains_key(&node) {
                ui.small("Audio passes through unchanged. The saved settings are kept.");
                if let Some(stored) = self.stored.get_mut(&node) {
                    if stored.modulation.is_some() && ui.button("Clear Mod CV and retry").clicked() {
                        stored.modulation = None;
                        reload = true;
                    }
                }
            }
            reload |= ui.button("Try again").clicked();
        }
        if let Some(live) = self.live.get_mut(&node) {
            if live.plugin.failed() {
                ui.colored_label(ui.visuals().error_fg_color, "The plugin reported an error and is silent.");
                reload |= ui.button("Reload").clicked();
            } else if live.plugin.wants_restart() {
                ui.label("The plugin needs reloading to apply a change.");
                reload |= ui.button("Reload").clicked();
            }
            let latency = live.plugin.latency();
            ui.small(format!("Delay: {latency} samples ({:.1} ms). Parallel audio paths are aligned automatically.",
                f64::from(latency) * 1000.0 / f64::from(self.device.0.max(1))));
            if live.plugin.has_editor() {
                let open = live.plugin.editor_open();
                if ui.button(if open { "Close plugin window" } else { "Open plugin window" }).clicked() {
                    live.window_error = None;
                    if open {
                        live.plugin.close_editor();
                        live.unsaved = Some(Instant::now());
                    } else {
                        let name = self.stored.get(&node).map_or("Plugin", |stored| stored.name.as_str());
                        live.window_error = live.plugin.open_editor(&format!("{name} · #{node}")).err();
                    }
                }
                if live.plugin.editor_open() {
                    if let Some(take) = &live.take {
                        ui.small(format!("{} · {} parameters", if self.clock.1 { "Recording" } else { "Armed" }, take.touched.len()));
                        if ui.button("Finish automation").clicked() {
                            if let Some(spec) = self.stored.get(&node) { live.finish_window(spec); }
                        }
                    } else if ui.button("Record window automation").on_hover_text(
                        "Start playback and move controls. Replaces only touched curves. Stop, rewind or close to finish."
                    ).clicked() {
                        live.arm_window();
                    }
                }
                if let Some(error) = &live.window_error {
                    ui.small(format!("The window did not open: {error}. The controls below still work."));
                }
            }
            if let Some(stored) = self.stored.get_mut(&node).filter(|_| live.plugin.takes_notes()) {
                ui.label("Played by tracker lanes");
                ui.horizontal(|ui| {
                    for lane in 0..leviathan_core::NUM_LANES {
                        let mut on = stored.lanes & (1 << lane) != 0;
                        if ui.toggle_value(&mut on, (lane + 1).to_string())
                            .on_hover_text(format!("Lane {} plays this plugin instead of its own voice.", lane + 1)).changed() {
                            stored.lanes ^= 1 << lane;
                        }
                    }
                });
                live.plugin.set_lanes(stored.lanes);
                ui.small("Each lane plays one note at a time. Use several for chords, or the V/Oct, Gate and Vel jacks.");
            }
            if let Some(stored) = self.stored.get_mut(&node) {
                if live.plugin.output_count() > 1 || stored.output_port.is_some() {
                    let old = stored.output_port;
                    egui::ComboBox::from_id_salt(("audio_port", node))
                        .selected_text(old.map_or_else(|| "Main output".to_owned(), |i| format!("Output {}", i+1)))
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut stored.output_port, None, "Main output");
                            for port in 0..live.plugin.output_count() {
                                ui.selectable_value(&mut stored.output_port, Some(port), format!("Output {}", port+1));
                            }
                        });
                    reload |= old != stored.output_port;
                }
                let params = live.plugin.params();
                if params.iter().any(|p| p.modulatable) || stored.modulation.is_some() {
                    let route = &mut stored.modulation;
                    let selected = route.and_then(|(id, _)| params.iter().find(|p| p.id.get() == id));
                    ui.label("Mod CV destination");
                    egui::ComboBox::from_id_salt(("plugin_mod", node)).width(145.).wrap_mode(egui::TextWrapMode::Truncate)
                        .selected_text(selected.map_or("Unassigned", |p| p.name.as_str()))
                        .show_ui(ui, |ui| {
                            ui.selectable_value(route, None, "Unassigned");
                            for p in params.iter().filter(|p| p.modulatable) {
                                let label = if p.group.is_empty() { p.name.clone() }
                                    else { format!("{} / {}", p.group, p.name) };
                                let depth = route.map_or(0.25, |(_, depth)| depth);
                                ui.selectable_value(route, Some((p.id.get(), depth)), label);
                            }
                        });
                    if let Some((_, depth)) = route {
                        ui.add(egui::Slider::new(depth, -1.0..=1.0).text("Depth at 10 V"));
                    }
                    if !live.plugin.modulate(*route) { ui.small("Mod CV target unavailable."); }
                } else {
                    ui.small("No native Mod CV targets.");
                }
            }
            controls(ui, live, &mut self.filter);
            if live.plugin.format() != CLAP {
                ui.small(format!("{} macro learning is not implemented yet.", format_name(live.plugin.format())));
            }
        }
        if reload {
            self.errors.remove(&node);
            // `poll` sees it missing and loads it again with its settings. The
            // audio thread swaps the old half out when the new one arrives.
            self.capture_node(node);
            #[cfg(target_os = "linux")]
        self.canvas.invalidate();
        if let Some(mut live) = self.live.remove(&node) {
                live.plugin.close_editor();
                self.closing.push(live.plugin);
            }
        }
    }
}

fn controls(ui: &mut egui::Ui, live: &mut Live, filter: &mut String) {
    if live.plugin.params().is_empty() {
        ui.small("This plugin has no adjustable parameters.");
        return;
    }
    if live.plugin.params().len() > 12 {
        ui.add(egui::TextEdit::singleline(filter).hint_text("Filter parameters"));
    } else {
        filter.clear();
    }
    let wanted = filter.to_lowercase();
    let shown: Vec<usize> = live.plugin.params().iter().enumerate()
        .filter(|(_, p)| format!("{} {}", p.group, p.name).to_lowercase().contains(&wanted))
        .map(|(i, _)| i).collect();
    let height = ui.spacing().interact_size.y;
    // Only visible rows ask the plugin for values: some have thousands.
    egui::ScrollArea::vertical().id_salt("plugin_params").max_height(320.0).show_rows(ui, height, shown.len(), |ui, rows| {
        for &index in &shown[rows] {
            let param = live.plugin.params()[index].clone();
            let recent = live.moved.filter(|(i, _, at)| *i == index && at.elapsed() < Duration::from_millis(250));
            let mut value = match recent {
                Some((_, value, _)) => value,
                None => live.plugin.value(index).unwrap_or(param.default),
            };
            ui.horizontal(|ui| {
                let mut slider = egui::Slider::new(&mut value, param.min..=param.max).show_value(false);
                if param.stepped { slider = slider.step_by(1.0); }
                let response = ui.add_enabled(!param.read_only, slider);
                let reset = !param.read_only && response.double_clicked();
                if reset { value = param.default; }
                if (response.changed() || reset) && live.plugin.set(index, value) {
                    live.moved = Some((index, value, Instant::now()));
                    live.unsaved = Some(Instant::now());
                }
                let text = live.plugin.value_text(index, value).unwrap_or_else(|| format!("{value:.3}"));
                let name = ui.label(format!("{}: {text}", param.name));
                if !param.group.is_empty() { name.on_hover_text(&param.group); }
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plugin_project() -> Project {
        let mut graph = PatchGraph::default();
        graph.node_count = 1;
        graph.nodes[0].id = 5;
        graph.nodes[0].module = PatchModule::Plugin;
        let cc = eframe::CreationContext::_new_kittest(egui::Context::default());
        let app = crate::LeviathanApp::with_audio(&cc, |_, _, _, _, _| Err("Offline test clock".into()));
        let mut project = app.project_snapshot();
        project.instruments.patch_studio = crate::patch_studio_ui::PatchSettings::from_graph(&graph, Default::default());
        project.instruments.patch_studio.plugins = vec![StoredPlugin {
            node: 5, format: CLAP.into(), id: "test.absent".into(), name: "Absent".into(),
            file: "leviathan-test-absent.clap".into(), state: "AQID".into(), edits: vec![(3, 0.5)], modulation: Some((3, -0.25)), output_port: None, lanes: 0, motion: vec![], motion_bypassed: false, curves:Default::default(), macro_ranges:Default::default(),
        }];
        project
    }

    #[test]
    fn window_take_keeps_other_parameters_and_coalesces_block_edits() {
        let mut song = plugin_project();
        let spec = &mut song.instruments.patch_studio.plugins[0];
        spec.curves.insert(9, vec![(0., 0.1)]);
        spec.curves.insert(3, vec![(0., 0.2)]);
        let mut take = WindowTake::default();
        take.base.insert(3, 0.5);
        take.point(spec, 1., 3, 0.5);
        assert!(take.touched.is_empty());
        for (b, v) in [(1., 0.3), (1., 0.8), (2., 0.8), (3., 0.4), (4., f64::NAN)] {
            take.point(spec, b, 3, v);
        }
        assert_eq!(spec.curves[&3], [(0., 0.5), (1., 0.8), (3., 0.4)]);
        assert_eq!(spec.curves[&9], [(0., 0.1)]);
        assert!(spec.valid_motion());
    }

    #[test]
    fn embedded_performances_roundtrip_and_reject_bad_beats() {
        let mut song = plugin_project();
        let points = vec![(0., Some((3, -0.45, 0.))), (1.25, Some((5, 0.3, 1.2))), (2., None)];
        let stored = &mut song.instruments.patch_studio.plugins[0];
        stored.motion = points.clone();
        stored.lanes = 0b1000_0001;
        stored.macro_ranges.insert(3, (1., 0.));
        stored.curves.insert(3, vec![(0., 1.), (1., 0.)]);
        let sc = serde_json::from_str::<crate::sc_snapshot::Snapshot>(r#"{"active":true,"replace":true,"double":false,"lane":"6","color":20,"decay":30,"gain":5,"air":40,"depth":0,"rate":1,"def":"rcMix","play_motion":true,"motion":[[0,20,30,40,5,0,1]]}"#).unwrap();
        song.instruments.supercollider = Some(Box::new(sc.clone()));
        let bytes = crate::project::encode(song).unwrap();
        let mut loaded = crate::project::decode(&bytes).unwrap();
        assert_eq!(loaded.instruments.supercollider.as_deref(), Some(&sc));
        let plugin = &mut loaded.instruments.patch_studio.plugins[0];
        assert_eq!(plugin.motion, points);
        assert_eq!(plugin.lanes, 0b1000_0001);
        assert_eq!(plugin.macro_ranges[&3], (1., 0.));
        assert_eq!(plugin.curves[&3], [(0., 1.), (1., 0.)]);
        plugin.motion[1].0 = 0.;
        assert!(crate::project::encode(loaded).is_err());
    }

    #[test]
    fn vst3_format_and_unsupported_project_settings_are_explicit() {
        let info = Info {
            id: "0123456789ABCDEF0123456789ABCDEF".into(),
            name: "VST3 test".into(),
            vendor: String::new(),
            format: VST3.into(),
            path: "LeviathanTestGain.vst3".into(),
            effect: true,
            instrument: false,
        };
        let mut rack = PluginRack::default();
        rack.choose(5, &info);
        let mut stored = rack.stored[&5].clone();
        assert_eq!(stored.format, VST3);
        stored.modulation = Some((3, 0.5));
        stored.motion = vec![(0.0, Some((3, 0.5, 0.0)))];
        let error = stored.load(48_000, false).err().unwrap();
        assert!(error.contains("not installed"), "{error}");
        stored.macro_ranges.insert(3, (0.0, 1.0));
        let error = stored.load(48_000, false).err().unwrap();
        assert!(error.contains("macro learning"), "{error}");
        stored.macro_ranges.clear();
        stored.modulation = None;
        stored.motion.clear();
        stored.state = "AQID".into();
        stored.edits = vec![(3, 0.5)];
        stored.curves.insert(3, vec![(0.0, 0.5), (1.0, 1.0)]);
        let error = stored.load(48_000, false).err().unwrap();
        assert!(error.contains("not installed"), "{error}");
    }

    #[test]
    fn an_audio_unit_is_saved_under_its_stand_in_name() {
        let info = Info {
            id: "aufx none none".into(), name: "Absent".into(), vendor: String::new(), format: AU.into(),
            path: "aufx none none.audiounit".into(), effect: true, instrument: false,
        };
        let mut rack = PluginRack::default();
        rack.choose(5, &info);
        let mut stored = rack.stored[&5].clone();
        assert_eq!((stored.format.as_str(), stored.file.as_str()), (AU, "aufx none none.audiounit"));
        let error = stored.load(48_000, false).err().unwrap();
        let reason = if cfg!(target_os = "macos") { "not installed" } else { "only works on macOS" };
        assert!(error.contains(reason), "{error}");
        stored.macro_ranges.insert(3, (0.0, 1.0));
        assert!(stored.load(48_000, false).is_err());
    }

    #[test]
    fn a_new_instrument_is_played_and_heard_by_the_selected_lane() {
        let info = Info {
            id: "test.synth".into(), name: "Synth".into(), vendor: String::new(), format: CLAP.into(),
            path: "leviathan-test-absent.clap".into(), effect: false, instrument: true,
        };
        let mut studio = crate::patch_studio_ui::PatchStudioUi::default();
        studio.tracker_lane = 4;
        assert!(studio.add_plugin(&info));
        let saved = studio.snapshot();
        assert_eq!(saved.plugins[0].lanes, 1 << 4);
        let graph = saved.to_graph();
        assert!(graph.enabled);
        assert_eq!(graph.cable_count, 1);
        assert_eq!(graph.cables[0].dest, leviathan_dsp::patchbay::PatchDest::LaneAudioReturn(4));
        // An effect is left for the user to wire.
        assert!(studio.add_plugin(&Info { effect: true, instrument: false, ..info }));
        assert_eq!((studio.snapshot().plugins[1].lanes, studio.snapshot().to_graph().cable_count), (0, 1));
    }

    #[test]
    fn a_plugin_that_takes_its_time_can_arrive_fail_or_be_given_up() {
        use std::cell::Cell;
        use std::rc::Rc;
        let ctx = egui::Context::default();
        let mut project = plugin_project();
        project.instruments.patch_studio.plugins[0].modulation = None;
        let settings = &project.instruments.patch_studio;
        let graph = settings.to_graph();
        let installs = |commands: &[AudioCommand]| commands.iter().any(|c| matches!(c, AudioCommand::InstallPlugin { node: 5, .. }));
        let removes = |commands: &[AudioCommand]| commands.iter().any(|c| matches!(c, AudioCommand::RemovePlugin(5)));
        // 0 is still loading, 1 done and 2 failed. The token shows when it is let go.
        let start = |outcome: &Rc<Cell<u8>>| {
            let outcome = Rc::clone(outcome);
            Loading::new(move || match outcome.get() {
                0 => None,
                1 => Some(Ok(leviathan_plugins::load_test_gain(None))),
                _ => Some(Err("it was too slow".into())),
            })
        };
        let mut rack = PluginRack::default();
        rack.poll(&ctx, &PatchGraph::default(), 48_000, true);
        rack.restore(&settings.plugins);

        let outcome = Rc::new(Cell::new(0));
        rack.loading.insert(5, start(&outcome));
        for _ in 0..3 { assert!(rack.poll(&ctx, &graph, 48_000, true).is_empty()); }
        assert!(rack.live.is_empty() && rack.errors.is_empty());
        rack.capture().unwrap();
        assert_eq!(rack.stored(&graph), settings.plugins, "a save meanwhile keeps the settings");
        outcome.set(1);
        assert!(installs(&rack.poll(&ctx, &graph, 48_000, true)));
        assert!(rack.live.contains_key(&5) && rack.loading.is_empty());
        rack.restore(&settings.plugins);

        let outcome = Rc::new(Cell::new(0));
        rack.loading.insert(5, start(&outcome));
        outcome.set(2);
        assert!(removes(&rack.poll(&ctx, &graph, 48_000, true)));
        assert_eq!(rack.errors[&5], "Absent did not load: it was too slow");
        assert!(rack.loading.is_empty());

        // The node is deleted, another project opens, or the device changes.
        for step in 0..3 {
            rack.restore(&settings.plugins);
            let outcome = Rc::new(Cell::new(0));
            rack.loading.insert(5, start(&outcome));
            assert_eq!(Rc::strong_count(&outcome), 2);
            match step {
                0 => assert!(removes(&rack.poll(&ctx, &PatchGraph::default(), 48_000, true))),
                1 => rack.restore(&[]),
                _ => { rack.poll(&ctx, &graph, 44_100, true); }
            }
            assert_eq!(Rc::strong_count(&outcome), 1, "step {step}");
        }
    }

    #[test]
    fn a_missing_plugin_keeps_its_settings_and_stops_an_export() {
        let project = plugin_project();
        let text = crate::project::encode(plugin_project()).unwrap();
        let restored = crate::project::decode(&text).unwrap();
        assert_eq!(restored.instruments.patch_studio, project.instruments.patch_studio);

        let mut studio = crate::patch_studio_ui::PatchStudioUi::default();
        studio.restore(&restored.instruments.patch_studio);
        let commands = studio.poll_plugins(&egui::Context::default(), 48_000, true);
        assert!(!commands.iter().any(|c| matches!(c, AudioCommand::InstallPlugin { .. })));
        assert!(studio.plugins.errors[&5].contains("not installed"));
        assert_eq!(studio.snapshot().plugins, project.instruments.patch_studio.plugins);

        let error = prepare_offline(&project, 48_000).err().unwrap();
        assert!(error.contains("Absent is not installed"), "{error}");
        let mut bypassed = project;
        bypassed.instruments.patch_studio.nodes[0].bypassed = true;
        assert!(prepare_offline(&bypassed, 48_000).is_ok());
    }
}
