// SPDX-License-Identifier: BSD-3-Clause
use crate::{
    muse_ui::{lamp, Settings},
    plugin_ui::canvas_rack::call,
};
use eframe::egui;
use serde_json::{json, Value};
use std::{
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc, Arc,
    },
    thread,
    time::Duration,
};

fn board() -> String {
    format!("muse-{}", std::process::id())
}
fn display(mask: u64) -> Value {
    let mut s = json!({});
    for row in 0..5 {
        s[format!("light{row}")] = json!((row * 8..row * 8 + 8)
            .map(|k| format!(
                "{} {}",
                if mask & (1u64 << k) != 0 {
                    "●"
                } else {
                    "○"
                },
                lamp(k)
            ))
            .collect::<Vec<_>>()
            .join("    "));
    }
    s
}
fn draw(m: Settings, mask: u64, show: bool) -> Value {
    let mut state = display(mask);
    state["slot"] = json!(0);
    let mut items = vec![
        json!({"id":"top","content":{"kind":"markdown","markdown":"**Triadex Muse**   /   PERC modulation   ·   Select a route, source, lane and macro. Depth is bipolar."}}),
    ];
    let mut layout = vec![json!({"item":"top"})];
    for r in 0..5 {
        let id = format!("light{r}");
        items.push(
            json!({"id":id,"content":{"kind":"text","text":""},"live":{"text":{"value":id}}}),
        );
        layout.push(json!({"item":id}));
    }
    state["bank"] = json!(m.byte_bank);
    let banks = (0..=5)
        .map(|v| json!({"label":crate::muse_ui::bank(v),"value":v}))
        .collect::<Vec<_>>();
    items.push(json!({"id":"bank","content":{"kind":"choice","label":"ByteBus output","value":"bank","options":banks}}));
    layout.push(json!({"item":"bank"}));
    let opts = (0..8)
        .map(|i| json!({"label":format!("Route {}",i+1),"value":i}))
        .collect::<Vec<_>>();
    items.push(json!({"id":"slot","content":{"kind":"choice","value":"slot","options":opts}}));
    layout.push(json!({"item":"slot"}));
    let mut pages = vec![];
    for i in 0..8 {
        let mut lines = vec![];
        state[format!("src{i}")] = json!(m.lamps[i]);
        state[format!("lane{i}")] = json!(m.lanes[i] + 1);
        state[format!("knob{i}")] = json!(m.knobs[i]);
        state[format!("depth{i}")] = json!(m.depths[i] as f64 * 100.);
        for r in 0..5 {
            let id = format!("src{i}row{r}");
            let options = (r * 8..r * 8 + 8)
                .map(|k| json!({"label":lamp(k),"value":k}))
                .collect::<Vec<_>>();
            items.push(json!({"id":id,"content":{"kind":"choice","value":format!("src{i}"),"options":options}}));
            lines.push(json!({"item":id}));
        }
        for (key, prefix, start) in [("lane", "Lane ", 1), ("knob", "P", 0)] {
            let id = format!("{key}{i}");
            let options = (start..start + 8)
                .map(|k| json!({"label":format!("{prefix}{k}"),"value":k}))
                .collect::<Vec<_>>();
            items.push(json!({"id":id,"content":{"kind":"choice","value":id,"options":options}}));
            lines.push(json!({"item":id}));
        }
        let id = format!("depth{i}");
        items.push(json!({"id":id,"content":{"kind":"slider","label":"Depth (%)","value":id,"min":-100,"max":100,"step":0.1}}));
        lines.push(json!({"item":id}));
        let id = format!("glide{i}");
        state[&id] = json!(m.glide_ms[i]);
        items.push(json!({"id":id,"content":{"kind":"slider","label":"Glide (ms) · 0 uses 8 ms","value":id,"min":0,"max":8000,"step":1}}));
        lines.push(json!({"item":id}));
        pages.push(json!({"column":lines}));
    }
    layout.push(json!({"pages":pages,"page":"slot"}));
    json!({"command":"board_apply","title":"Triadex Muse   /   Lamp matrix","board":board(),"items":items,"layout":{"column":layout},"state":state,"show":show,"reset_state":true,"transient":true})
}
fn read(s: &Value, mut m: Settings) -> Option<Settings> {
    let idx = |k: String| {
        let n = s[k].as_f64()?;
        (n.fract() == 0. && (0.0..=39.).contains(&n)).then_some(n as u8)
    };
    m.byte_bank = idx("bank".into())?;
    for i in 0..8 {
        m.lamps[i] = idx(format!("src{i}"))?;
        m.lanes[i] = idx(format!("lane{i}"))?.checked_sub(1)?;
        m.knobs[i] = idx(format!("knob{i}"))?;
        let glide = s[format!("glide{i}")].as_f64()?;
        if !(0.0..=8000.).contains(&glide) {
            return None;
        }
        m.glide_ms[i] = glide.round() as u16;
        m.depths[i] = (s[format!("depth{i}")].as_f64()? / 100.) as f32;
    }
    m.config().valid().then_some(m)
}
#[derive(Default)]
pub(crate) struct Link {
    lights: Arc<AtomicU64>,
    last: Option<Settings>,
    chan: Option<(
        mpsc::SyncSender<Settings>,
        mpsc::Receiver<(Settings, Settings)>,
    )>,
}
impl Link {
    pub fn tick(&mut self, ctx: &egui::Context, m: &mut Settings, lights: u64) -> bool {
        if self.chan.is_none() {
            if !m.enabled || std::env::var("LEVIATHAN_CANVAS").as_deref() != Ok("1") {
                return false;
            }
            let (tx, rx) = mpsc::sync_channel(1);
            let (reply, recv) = mpsc::sync_channel(12);
            let bits = self.lights.clone();
            let wake = ctx.clone();
            if thread::Builder::new()
                .name("muse-canvas".into())
                .spawn(move || serve(rx, reply, bits, wake))
                .is_err()
            {
                return false;
            }
            self.chan = Some((tx, recv));
        }
        self.lights.store(lights, Ordering::Relaxed);
        let (tx, rx) = self.chan.as_ref().unwrap();
        if self.last != Some(*m) && tx.try_send(*m).is_ok() {
            self.last = Some(*m);
        }
        let mut changed = false;
        while let Ok((old, new)) = rx.try_recv() {
            if *m == old {
                *m = new;
                self.last = Some(new);
                changed = true;
            }
        }
        changed
    }
}
fn serve(
    rx: mpsc::Receiver<Settings>,
    tx: mpsc::SyncSender<(Settings, Settings)>,
    bits: Arc<AtomicU64>,
    wake: egui::Context,
) {
    let mut m = Settings::default();
    let mut visible = false;
    let mut last = 0;
    loop {
        match rx.recv_timeout(Duration::from_millis(32)) {
            Ok(new) => {
                m = new;
                if visible && !m.enabled {
                    let _ = call(json!({"command":"board_remove","board":board()}));
                }
                visible = false;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            _ => {}
        }
        if !m.enabled {
            continue;
        }
        let lights = bits.load(Ordering::Relaxed);
        if !visible {
            match call(draw(m, lights, true)) {
                Ok(_) => {
                    visible = true;
                    last = lights;
                }
                Err(e) => {
                    eprintln!("Muse board: {e}");
                    thread::sleep(Duration::from_millis(800));
                }
            }
            continue;
        }
        if last != lights
            && call(json!({"command":"state_set","board":board(),"values":display(lights)})).is_ok()
        {
            last = lights;
        }
        let Ok(res) = call(json!({"command":"state_get","board":board()})) else {
            visible = false;
            continue;
        };
        if let Some(new) = read(&res["state"], m) {
            if new != m && tx.try_send((m, new)).is_ok() {
                m = new;
                wake.request_repaint();
            }
        }
    }
    if visible {
        let _ = call(json!({"command":"board_remove","board":board()}));
    }
}
#[test]
fn matrix_all_sources() {
    let mut m = Settings::default();
    for i in 0..40 {
        m.lamps[7] = i;
        m.depths[7] = -0.6;
        m.byte_bank = 5;
        m.glide_ms[7] = 1800;
        m.lanes[7] = 7;
        let d = draw(m, 0, false);
        assert_eq!(read(&d["state"], m), Some(m));
    }
}
