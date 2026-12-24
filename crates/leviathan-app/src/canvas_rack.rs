// SPDX-License-Identifier: BSD-3-Clause
//! Linux-only audition surface. The worker owns the socket, never a plugin.
use super::*;
use serde_json::{json, Value};
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::net::UnixStream,
};
const PAGE: usize = 12;
#[derive(PartialEq, Clone, Debug)]
struct Entry {
    node: u16,
    id: u32,
    label: String,
}
type CatalogRows = Vec<Entry>;
#[derive(Default)]
pub(super) struct Link {
    started: bool,
    pub(super) clock: (f64, bool),
    recording: BTreeMap<u16, Vec<(f64, Option<(u32, f32, f32)>)>>,
    last_beat: f64,
    initial: BTreeMap<(u16, u32), f64>,
    touched: std::collections::BTreeSet<(u16, u32)>,
    sent: BTreeMap<(u16, u32), usize>,
    last_macro: Option<f32>,
    learning: bool,
    refresh: Option<Instant>,
    worker: Option<Worker>,
}
#[derive(Clone, Copy, PartialEq)]
enum Routing {
    Sine(u16, u32, f32, f32),
    Pad(f32, f32),
    Macro(f32, bool),
}
impl Routing {
    fn at(self, node: u16) -> Option<(u32, f32, f32)> {
        match self {
            Self::Sine(n, id, d, h) if n == node => Some((id, d, h)),
            Self::Pad(x, _) if node == 3 => Some((1394091005, (x - 1.) * 0.54, 0.)),
            Self::Pad(_, y) if node == 4 => Some((95852938, y * 0.52, 0.)),
            _ => None,
        }
    }
}
fn xy(rows: &[Entry]) -> bool {
    std::env::var("RETURN_CURRENT_XY").as_deref() == Ok("1")
        && rows
            .iter()
            .any(|r| r.node == 3 && r.id == 1394091005 && r.label.contains("Crossover"))
        && rows
            .iter()
            .any(|r| r.node == 4 && r.id == 95852938 && r.label.contains("Soft Vacuum"))
}
struct Worker {
    rows: CatalogRows,
    generation: u64,
    tx: mpsc::SyncSender<(u64, CatalogRows, bool)>,
    rx: mpsc::Receiver<(u64, Option<Routing>, bool, bool)>,
    armed: bool,
    play: bool,
    finish: mpsc::Sender<u64>,
    current: Option<Routing>,
}
impl Link {
    pub(super) fn connected(&self) -> bool {
        self.worker.is_some()
    }

    #[cfg(debug_assertions)]
    pub(super) fn finished(&self) -> bool {
        self.recording.is_empty() && self.worker.as_ref().is_some_and(|w| !w.armed)
    }

    pub(super) fn invalidate(&mut self) {
        if let Some(w) = &mut self.worker {
            w.current = None;
            w.armed = false;
            w.generation += 1;
            w.rows.clear();
        }
        self.recording.clear();
        self.initial.clear();
        self.sent.clear();
        self.touched.clear();
        self.last_macro = None;
        self.refresh = None;
    }
    pub(super) fn tick(
        &mut self,
        ctx: &egui::Context,
        live: &mut BTreeMap<u16, Live>,
        stored: &mut BTreeMap<u16, StoredPlugin>,
        graph: &PatchGraph,
    ) {
        if !self.started {
            self.started = true;
            if std::env::var("LEVIATHAN_CANVAS").as_deref() != Ok("1") {
                return;
            }
            let (tx, rx) = mpsc::sync_channel(1);
            let (send, recv) = mpsc::channel();
            let wake = ctx.clone();
            let (finish, done) = mpsc::channel();
            std::thread::spawn(move || serve(rx, send, wake, done));
            self.worker = Some(Worker {
                rows: vec![],
                generation: 0,
                tx,
                rx: recv,
                armed: false,
                play: true,
                finish,
                current: None,
            });
        }
        let Some(w) = &mut self.worker else { return };
        if self
            .refresh
            .is_none_or(|t| t.elapsed() >= Duration::from_millis(300))
        {
            let mut rows = vec![];
            for (node, bypass) in plugin_nodes(graph) {
                if bypass {
                    continue;
                }
                let (Some(l), Some(s)) = (live.get(&node), stored.get(&node)) else {
                    continue;
                };
                for p in l.plugin.params().iter().filter(|p| p.modulatable) {
                    rows.push(Entry {
                        node,
                        id: p.id.get(),
                        label: format!(
                            "#{}   {}    /    {}{}{}   [{}]",
                            node,
                            s.name,
                            p.group,
                            if p.group.is_empty() { "" } else { " / " },
                            p.name,
                            p.id.get()
                        )
                        .chars()
                        .take(200)
                        .collect(),
                    });
                }
            }
            if rows != w.rows || self.refresh.is_none() {
                w.current = None;
                let play = !stored
                    .values()
                    .any(|p| !p.motion.is_empty() && p.motion_bypassed);
                if w.tx
                    .try_send((w.generation + 1, rows.clone(), play))
                    .is_ok()
                {
                    w.play = play;
                    w.armed = false;
                    w.generation += 1;
                    w.rows = rows;
                    self.refresh = Some(Instant::now());
                }
            } else {
                self.refresh = Some(Instant::now());
            }
        }
        loop {
            match w.rx.try_recv() {
                Ok((g, c, arm, play)) => {
                    if g == w.generation {
                        w.armed = arm;
                        w.play = play;
                        w.current = c
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    w.current = None;
                    break;
                }
                Err(_) => break,
            }
        }
        let (beat, running) = self.clock;
        if (!self.recording.is_empty() || !self.touched.is_empty())
            && (!running || !w.armed || beat < self.last_beat)
        {
            for (id, take) in std::mem::take(&mut self.recording) {
                if let Some(spec) = stored.get_mut(&id) {
                    spec.motion = take;
                    spec.motion_bypassed = false;
                }
            }
            w.armed = false;
            w.play = true;
            let _ = w.finish.send(w.generation);
        }
        self.last_beat = beat;
        let learn = matches!(w.current, Some(Routing::Macro(_, true))) && !w.armed;
        if (!w.armed && !learn) || learn != self.learning {
            self.initial.clear();
            self.touched.clear();
        }
        self.learning = learn;
        let mac = if let Some(Routing::Macro(x, _)) = w.current {
            Some(x)
        } else {
            None
        };
        let changed = mac != self.last_macro && mac.is_some() && self.last_macro.is_some();
        self.last_macro = mac;
        for (&node, l) in live {
            let Some(spec) = stored.get_mut(&node) else {
                continue;
            };
            if l.take.is_some() {
                self.sent.retain(|&(n, _), _| n != node);
                continue;
            }
            let plugin = &mut l.plugin;
            if (learn || (w.armed && running)) && !self.initial.keys().any(|k| k.0 == node) {
                for i in 0..plugin.params().len() {
                    let id = plugin.params()[i].id.get();
                    if let Some(v) = plugin.value(i) {
                        self.initial.insert((node, id), v);
                    }
                }
            }
            let mut changes = Vec::new();
            while let Some(change) = plugin.editor_change() {
                changes.push(change);
            }
            if learn && spec.format == CLAP {
                for &(_, id, v) in &changes {
                    let Some(&start) = self.initial.get(&(node, id)) else {
                        continue;
                    };
                    let Some(p) = plugin
                        .params()
                        .iter()
                        .find(|p| p.id.get() == id && !p.read_only)
                    else {
                        continue;
                    };
                    if (start - v).abs() < 1e-7 {
                        spec.macro_ranges.remove(&id);
                    } else if spec.macro_ranges.len() < 64 || spec.macro_ranges.contains_key(&id) {
                        spec.macro_ranges.insert(id, (start, v.clamp(p.min, p.max)));
                    }
                }
                continue;
            }
            if changed {
                let x = f64::from(mac.unwrap());
                for (&id, &(lo, hi)) in &spec.macro_ranges {
                    let Some(i) = plugin.params().iter().position(|p| p.id.get() == id) else {
                        continue;
                    };
                    let v = lo + (hi - lo) * x;
                    if plugin.set(i, v) {
                        changes.push((beat, id, v));
                    }
                }
            }
            if w.armed && running {
                self.sent.clear();
                for (b, id, v) in changes {
                    let Some(&base) = self.initial.get(&(node, id)) else {
                        continue;
                    };
                    let Some(p) = plugin
                        .params()
                        .iter()
                        .find(|p| p.id.get() == id && !p.read_only)
                    else {
                        continue;
                    };
                    let v = v.clamp(p.min, p.max);
                    if !self.touched.contains(&(node, id)) {
                        if base == v || (spec.curves.len() >= 64 && !spec.curves.contains_key(&id))
                        {
                            continue;
                        }
                        self.touched.insert((node, id));
                        spec.curves.insert(id, vec![(0., base)]);
                    }
                    let points = spec.curves.get_mut(&id).unwrap();
                    let prev = points.last_mut().unwrap();
                    if prev.1 == v {
                        continue;
                    }
                    if prev.0 >= b {
                        prev.1 = v;
                    } else {
                        points.push((b, v));
                    }
                }
            } else if !w.armed && running && w.play && !changed {
                for (&id, points) in &spec.curves {
                    let i = points.partition_point(|p| p.0 <= beat).saturating_sub(1);
                    if self.sent.get(&(node, id)) != Some(&i) {
                        if let Some(index) = plugin.params().iter().position(|p| p.id.get() == id) {
                            if plugin.set(index, points[i].1) {
                                self.sent.insert((node, id), i);
                            }
                        }
                    }
                }
            } else {
                self.sent.clear();
            }

            let manual = w.current.and_then(|r| r.at(node));
            if w.armed && running && (manual.is_some() || self.recording.contains_key(&node)) {
                let points = self.recording.entry(node).or_default();
                if points.last().is_none_or(|p| p.1 != manual) {
                    if points.last().is_some_and(|p| p.0 == beat) {
                        points.pop();
                    }
                    points.push((beat, manual));
                }
            }
            let mut route = manual;
            if let Some(spec) = stored.get_mut(&node).filter(|s| !s.motion.is_empty()) {
                if !w.armed {
                    spec.motion_bypassed = !w.play;
                    if w.play {
                        let end = spec.motion.partition_point(|p| p.0 <= beat);
                        route = end.checked_sub(1).and_then(|i| spec.motion[i].1);
                    }
                }
            }
            l.plugin.audition(route);
        }
    }
}
pub(crate) fn call(request: Value) -> io::Result<Value> {
    let path = std::env::var_os("CANVAS_SOCKET")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("XDG_RUNTIME_DIR")
                .map(|d| std::path::PathBuf::from(d).join("symbios-canvas/control.sock"))
        })
        .ok_or_else(|| io::Error::other("missing runtime directory"))?;
    let mut stream = UnixStream::connect(path)?;
    stream.set_read_timeout(Some(Duration::from_millis(450)))?;
    stream.set_write_timeout(Some(Duration::from_millis(450)))?;
    writeln!(
        stream,
        "{}",
        json!({"protocol":1,"session":"leviathan","request":request})
    )?;
    let mut line = String::new();
    BufReader::new(stream.take(262144)).read_line(&mut line)?;
    let mut reply: Value = serde_json::from_str(&line)?;
    if reply["ok"] != true {
        return Err(io::Error::other(reply["error"].to_string()));
    }
    Ok(reply["result"].take())
}
fn draw(board: &str, rows: &[Entry], page: usize, reset: bool, show: bool) -> io::Result<()> {
    if xy(rows) {
        call(
            json!({"command":"board_apply","board":board,"title":"Return Current   /   XY",
                "state":{"cutoff":100,"drive":0,"active":true,"record":false,"play":true},"reset_state":reset,"show":show,"transient":true,
                "items":[
                {"id":"head","content":{"kind":"markdown","markdown":"## Return Current     /     144 BPM\n**X**   Chords · Crossover 1 (brighter right)       **Y**   PRISM · Soft Vacuum (hotter up)"}},
                {"id":"pad","content":{"kind":"slider","value":"cutoff","y_value":"drive","min":0,"max":100,"step":0.1}},
                {"id":"record","content":{"kind":"toggle","value":"record","label":"Record CLAP motion"}},
                {"id":"play","content":{"kind":"toggle","value":"play","label":"Play saved motion"}},
                {"id":"active","content":{"kind":"toggle","value":"active","label":"Apply pad to both effects"}},
                {"id":"reset","content":{"kind":"button","label":"Reset to track"},"do":[{"set":{"cutoff":100,"drive":0,"active":true}}]},
                {"id":"hint","content":{"kind":"markdown","markdown":"Drag anywhere. Release to hold. Uncheck to compare with the original routing.\nThe axes show percent of travel. Disarm before saving. Disable playback to audition manually."}}
            ]}),
        )?;
        return Ok(());
    }
    let pages = rows.len().div_ceil(PAGE).max(1);
    let mut choices = vec![json!({"value":"off","label":"Off   /   Use the patch routing"})];
    for r in rows.iter().skip(page * PAGE).take(PAGE) {
        choices.push(json!({"value":format!("{}-{}",r.node,r.id),"label":r.label}));
    }
    let hint = if rows.is_empty() {
        "Open Patch Studio (F8) and connect a CLAP effect. Only active effects with writable native modulation targets appear here."
    } else {
        "Select a destination while the track plays. The sine temporarily replaces Mod CV on that effect. Stop modulation restores the patch. Disarm to finish a take, then save the project."
    };
    let mut items = vec![
        json!({"id":"record","content":{"kind":"toggle","value":"record","label":"Record CLAP motion"}}),
        json!({"id":"play","content":{"kind":"toggle","value":"play","label":"Play saved motion"}}),
        json!({"id":"help","content":{"kind":"markdown","markdown":hint}}),
        json!({"id":"stop","content":{"kind":"button","label":"Stop modulation"},"do":[{"set":{"target":"off"}}]}),
        json!({"id":"depth","content":{"kind":"slider","label":"Depth  /  % of parameter range","value":"depth","min":-100,"max":100}}),
        json!({"id":"rate","content":{"kind":"slider","label":"Rate  /  Hz","value":"rate","min":0.05,"max":12}}),
    ];
    if pages > 1 {
        items.push(json!({"id":"page","content":{"kind":"number","value":"page","label":format!("Page  /  1 to {pages}"),"min":1,"max":pages}}));
    }
    items.push(json!({"id":"destination","content":{"kind":"choice","style":"list","label":format!("{} modulation targets    /    page {} of {}",rows.len(),page+1,pages),"options":choices,"value":"target"}}));
    call(
        json!({"command":"board_apply","board":board,"title":format!("Leviathan   /   Rack {}",std::process::id()),"state":{"record":false,"play":true,"depth":-10,"rate":1,"target":"off","page":page+1},"items":items,"reset_state":reset,"show":show,"transient":true}),
    )?;
    Ok(())
}
fn serve(
    rx: mpsc::Receiver<(u64, CatalogRows, bool)>,
    tx: mpsc::Sender<(u64, Option<Routing>, bool, bool)>,
    ctx: egui::Context,
    done: mpsc::Receiver<u64>,
) {
    let editors = std::env::var_os("LEV_EDITOR_3").is_some();
    let board = if editors {
        "editors".to_string()
    } else {
        format!("rack-{}", std::process::id())
    };
    let Ok((mut g, mut rows, mut play)) = rx.recv() else {
        return;
    };
    let mut page = 0;
    let mut redraw = true;
    let mut show = true;
    let mut last = None;
    loop {
        let mut arm = false;
        let next=(||->io::Result<_>{
            if done.try_recv()==Ok(g) {
                call(json!({"command":"state_set","board":board,"values":{"record":false,"play":true}}))?;
            }
            if editors {redraw=false;}
            if redraw {
                draw(&board,&rows,page,true,show)?;
                if !play {call(json!({"command":"state_set","board":board,"values":{"play":false}}))?;}
                redraw=false;show=false;
            }
            let reply=call(json!({"command":"state_get","board":board}))?;
            let s=&reply["state"];
            arm=s["record"]==true;
            play=s["play"]!=false;
            if editors {
                return Ok(s["macro"].as_f64().map(|v|Routing::Macro((v/100.).clamp(0.,1.) as f32,s["learn"]==true)))
            }
            if s["active"].is_boolean() {
                let axis=|key:&str| (s[key].as_f64().unwrap_or_default()/100.).clamp(0.,1.) as f32;
                return Ok((s["active"]==true && xy(&rows)).then(||Routing::Pad(axis("cutoff"),axis("drive"))))
            }
            let index=(s["page"].as_f64().unwrap_or(1.) as usize).saturating_sub(1).min(rows.len().saturating_sub(1)/PAGE);
            if index!=page{
                page=index;
                call(json!({"command":"state_set","board":board,"values":{"target":"off","page":page+1}}))?;
                draw(&board,&rows,page,false,false)?;
                return Ok(None)
            }
            let dest=s["target"].as_str().unwrap_or("");
            Ok(rows.iter().skip(page*PAGE).take(PAGE).find(|r|format!("{}-{}",r.node,r.id)==dest)
                .map(|r|Routing::Sine(r.node,r.id,s["depth"].as_f64().unwrap_or(0.) as f32/100.,s["rate"].as_f64().unwrap_or(1.) as f32)))
        })().unwrap_or_else(|err|{if !redraw{eprintln!("Canvas disconnected: {err}")}redraw=true;page=0;None});
        if Some((next, arm, play)) != last {
            if tx.send((g, next, arm, play)).is_err() {
                break;
            }
            last = Some((next, arm, play));
            ctx.request_repaint();
        }
        match rx.recv_timeout(Duration::from_millis(if redraw {
            1000
        } else if matches!(next, Some(Routing::Pad(..))) {
            8
        } else if next.is_some() {
            24
        } else {
            100
        })) {
            Ok((generation, list, enabled)) => {
                play = enabled;
                g = generation;
                rows = list;
                page = 0;
                redraw = true;
                last = None;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires Canvas and the lab CLAP fixture"]
    fn live_rack_roundtrip() {
        let path = std::env::var("CANVAS_TEST_CLAP").unwrap();
        let (p, mut s) =
            Plugin::load(std::path::Path::new(&path), "test.gain", None, 48000, false).unwrap();
        let mut graph = PatchGraph::default();
        graph.node_count = 1;
        graph.nodes[0].id = 5;
        graph.nodes[0].module = PatchModule::Plugin;
        let mut stored = BTreeMap::new();
        stored.insert(
            5,
            StoredPlugin {
                node: 5,
                format: CLAP.into(),
                name: "Live test".into(),
                id: "test.gain".into(),
                file: path,
                state: String::new(),
                edits: vec![],
                modulation: None,
                output_port: None,
                motion: vec![],
                lanes: 0,
                motion_bypassed: false,
                curves: Default::default(),
                macro_ranges: Default::default(),
            },
        );
        let mut live = BTreeMap::new();
        assert!(p.modulate(Some((3, -0.25))));
        live.insert(
            5,
            Live {
                plugin: p,
                parked: None,
                moved: None,
                unsaved: None,
                window_error: None, take: None,
            },
        );
        let mut link = Link::default();
        let ctx = egui::Context::default();
        let board = format!("rack-{}", std::process::id());
        let mut pump = || {
            for _ in 0..30 {
                link.tick(&ctx, &mut live, &mut stored, &graph);
                std::thread::sleep(Duration::from_millis(12));
            }
        };
        let mut render = || {
            let mut low = 1f32;
            let mut high = 0f32;
            for i in 0..51000 {
                s.push_with_cv(
                    [1.; 2],
                    Transport {
                        playing: true,
                        bpm: 120.,
                        beat: i as f64 / 24000.,
                    },
                    10.,
                );
                if i > 2000 {
                    low = low.min(s.output()[0]);
                    high = high.max(s.output()[0]);
                }
            }
            (low, high)
        };
        pump();
        assert_eq!(render(), (0.5, 0.5));
        call(json!({"command":"state_set","board":board,"values":{"target":"5-3","depth":-40,"rate":2}})).unwrap();
        pump();
        let (lo, hi) = render();
        println!("active {lo}..{hi}");
        assert!((lo - 0.2).abs() < 0.005 && hi > 0.995);
        call(json!({"command":"state_set","board":board,"values":{"target":"off"}})).unwrap();
        pump();
        assert_eq!(render(), (0.5, 0.5));
        call(json!({"command":"board_remove","board":board})).unwrap();
        drop(s);
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires the local Return Current session, CLAP effects and Canvas"]
fn canvas_track_audition() {
    let path = std::path::PathBuf::from(std::env::var_os("CANVAS_SONG").unwrap());
    let board = format!("rack-{}", std::process::id());
    let ctx = egui::Context::default();
    let mut link = Link::default();
    for (name, target, depth, rate) in [
        ("base", "off", 0., 1.),
        ("cut", "3-1394091005", -54., 0.6),
        ("drive", "4-95852938", 52., 1.2),
    ] {
        let song = crate::project::load(&path).unwrap();
        let settings = &song.instruments.patch_studio;
        let graph = settings.to_graph();
        let mut stored = BTreeMap::new();
        let mut live = BTreeMap::new();
        let mut stages = Vec::new();
        for spec in &settings.plugins {
            let (plugin, stage) = spec.load(48000, false).unwrap();
            stored.insert(spec.node, spec.clone());
            stages.push((spec.node, stage));
            live.insert(
                spec.node,
                Live {
                    plugin,
                    parked: None,
                    moved: None,
                    unsaved: None,
                    window_error: None, take: None,
                },
            );
        }
        assert_eq!(live.len(), 2);
        let mut pump = || {
            for _ in 0..30 {
                link.tick(&ctx, &mut live, &mut stored, &graph);
                std::thread::sleep(Duration::from_millis(12));
            }
        };
        pump();
        call(json!({"command":"state_set","board":board,"values":{"target":target,"depth":depth,"rate":rate}})).unwrap();
        pump();
        if target != "off" {
            assert!(link.worker.as_ref().unwrap().current.is_some());
        }
        crate::export::audition_frames(&song, stages, &path.with_file_name(format!("{name}.raw")));
        for p in live.values() {
            assert!(!p.plugin.failed());
        }
    }
    call(json!({"command":"board_remove","board":board})).unwrap();
}

#[cfg(test)]
#[test]
#[ignore = "requires the local Return Current session, CLAP effects and Canvas"]
fn canvas_xy_audition() {
    let path = std::path::PathBuf::from(std::env::var_os("CANVAS_SONG").unwrap());
    let board = format!("rack-{}", std::process::id());
    let ctx = egui::Context::default();
    let mut link = Link::default();
    for (name, x, y) in [
        ("neutral", 0.99, 0.99),
        ("dark", 0.01, 0.99),
        ("both", 0.01, 0.01),
        ("hot", 0.99, 0.01),
        ("reset", 0.99, 0.99),
    ] {
        let song = crate::project::load(&path).unwrap();
        let settings = &song.instruments.patch_studio;
        let graph = settings.to_graph();
        let mut stored = BTreeMap::new();
        let mut live = BTreeMap::new();
        let mut stages = Vec::new();
        for spec in &settings.plugins {
            let (plugin, stage) = spec.load(48000, false).unwrap();
            stored.insert(spec.node, spec.clone());
            stages.push((spec.node, stage));
            live.insert(
                spec.node,
                Live {
                    plugin,
                    parked: None,
                    moved: None,
                    unsaved: None,
                    window_error: None, take: None,
                },
            );
        }
        assert_eq!(live.len(), 2);
        let mut pump = || {
            for _ in 0..30 {
                link.tick(&ctx, &mut live, &mut stored, &graph);
                std::thread::sleep(Duration::from_millis(12));
            }
        };
        pump();
        let step = if name == "reset" {
            json!({"click":"reset"})
        } else {
            json!({"drag":"pad","from":[0.5,0.5],"to":[x,y]})
        };
        call(json!({"command":"stand_in","board":board,"input":[step]})).unwrap();
        pump();
        let state = call(json!({"command":"state_get","board":board})).unwrap();
        println!("{name} {state}");
        assert_eq!(
            state["state"]["cutoff"].as_f64(),
            Some(if x > 0.5 { 100. } else { 0. })
        );
        assert_eq!(
            state["state"]["drive"].as_f64(),
            Some(if y > 0.5 { 0. } else { 100. })
        );
        assert!(matches!(
            link.worker.as_ref().unwrap().current,
            Some(Routing::Pad(..))
        ));
        crate::export::audition_frames(&song, stages, &path.with_file_name(format!("{name}.raw")));
        for p in live.values() {
            assert!(!p.plugin.failed());
        }
    }
    call(json!({"command":"board_remove","board":board})).unwrap();
}
