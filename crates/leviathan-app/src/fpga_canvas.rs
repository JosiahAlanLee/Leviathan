// SPDX-License-Identifier: BSD-3-Clause
//! Canvas controls edit base values. Tracker locks remain downstream.
use crate::{
    perc_ui::{Engine, PercSettings},
    plugin_ui::canvas_rack::call,
};
use eframe::egui;
use leviathan_core::NUM_LANES;
use leviathan_dsp::fpga::{Patch, LABELS, PROGRAMS};
const SYNC: [&str; 2] = ["Free", "Hard sync"];
use serde_json::{json, Value};
use std::{sync::mpsc, thread, time::Duration};
type State = [Option<Patch>; NUM_LANES];
#[derive(Default)]
pub(crate) struct Link {
    channel: Option<(
        mpsc::SyncSender<State>,
        mpsc::Receiver<(usize, Patch, Patch)>,
    )>,
    last: Option<State>,
}
impl Link {
    pub(crate) fn tick(&mut self, ctx: &egui::Context, settings: &mut PercSettings) -> bool {
        let state = settings.lanes.map(|l| {
            (l.engine == Engine::Fpga).then_some(Patch {
                values: l.fpga_values,
                program: l.fpga_program,
                sync: l.fpga_sync,
                rewrite: l.fpga_rewrite,
                bank: l.fpga_bank,
            })
        });
        if self.channel.is_none() {
            if state.iter().all(Option::is_none)
                || std::env::var("LEVIATHAN_CANVAS").as_deref() != Ok("1")
            {
                return false;
            }
            let (send, rx) = mpsc::sync_channel(1);
            let (tx, recv) = mpsc::sync_channel(16);
            let repaint = ctx.clone();
            if thread::Builder::new()
                .name("fpga-canvas".into())
                .spawn(move || serve(rx, tx, repaint))
                .is_err()
            {
                return false;
            }
            self.channel = Some((send, recv));
        }
        let (send, recv) = self.channel.as_ref().unwrap();
        if self.last != Some(state) && send.try_send(state).is_ok() {
            self.last = Some(state)
        }
        let mut changed = false;
        while let Ok((i, old, new)) = recv.try_recv() {
            let l = &mut settings.lanes[i];
            if l.engine != Engine::Fpga
                || l.fpga_values != old.values
                || l.fpga_program != old.program
                || l.fpga_sync != old.sync
                || l.fpga_rewrite != old.rewrite
                || l.fpga_bank != old.bank
            {
                continue;
            }
            l.fpga_values = new.values;
            l.fpga_program = new.program;
            l.fpga_sync = new.sync;
            l.fpga_rewrite = new.rewrite;
            l.fpga_bank = new.bank;
            changed = true;
        }
        if changed {
            self.last = Some(settings.lanes.map(|l| {
                (l.engine == Engine::Fpga).then_some(Patch {
                    values: l.fpga_values,
                    program: l.fpga_program,
                    sync: l.fpga_sync,
                    rewrite: l.fpga_rewrite,
                    bank: l.fpga_bank,
                })
            }));
        }
        changed
    }
}
fn board(i: usize) -> String {
    format!("fpga-{}-{}", std::process::id(), i + 1)
}
fn draw(i: usize, p: Patch) -> Value {
    let mut state = json!({"program":p.program.to_string(),"sync":p.sync.to_string(),"rewrite":(p.rewrite as u8).to_string(),"bank":p.bank.to_string()});
    let mut items = vec![
        json!({"id":"title","content":{"kind":"markdown","markdown":"**X** Die stress   /   **Y** Pulse width   ·   8×"}}),
        json!({"id":"pad","content":{"kind":"slider","value":"p0","y_value":"p2","min":0,"max":100,"step":0.1}}),
    ];
    for (key, label, list) in [
        ("program", "Logic", &PROGRAMS[..]),
        ("sync", "Clock", &SYNC[..]),
        (
            "bank",
            "LUT input",
            &[
                "Routed bus",
                "Muse 1 · Off–C3",
                "Muse 2 · C6–B7",
                "Muse 3 · B8–B15",
                "Muse 4 · B16–B23",
                "Muse 5 · B24–B31",
            ][..],
        ),
        (
            "rewrite",
            "LUT source",
            &["Cartridge", "ByteBus (except Super NCO)"][..],
        ),
    ] {
        let options: Vec<_> = list
            .iter()
            .enumerate()
            .map(|(k, name)| json!({"value":k.to_string(),"label":name}))
            .collect();
        items.push(json!({"id":key,"content":{"kind":"choice","label":label,"value":key,"options":options}}));
    }
    for (k, v) in p.values.iter().enumerate() {
        let key = format!("p{k}");
        state[&key] = json!(*v as f64 * 100.);
        if k != 0 && k != 2 {
            items.push(json!({"id":key,"content":{"kind":"slider","value":key,"label":LABELS[k],"min":0,"max":100,"step":0.1}}));
        }
    }
    json!({"command":"board_apply","board":board(i),"title":format!("Fpga   /   Lane {}",i+1),"items":items,"state":state,"reset_state":true,"transient":true,"show":true})
}
fn read(s: &Value) -> Option<Patch> {
    let mut values = [0.; 8];
    for (k, v) in values.iter_mut().enumerate() {
        *v = (s[format!("p{k}")].as_f64()? / 100.) as f32;
    }
    let p = Patch {
        values,
        program: s["program"].as_str()?.parse().ok()?,
        bank: s["bank"].as_str()?.parse().ok()?,
        rewrite: match s["rewrite"].as_str()? {
            "0" => false,
            "1" => true,
            _ => return None,
        },
        sync: s["sync"].as_str()?.parse().ok()?,
    };
    (p == p.sanitized()).then_some(p)
}
fn serve(
    rx: mpsc::Receiver<State>,
    tx: mpsc::SyncSender<(usize, Patch, Patch)>,
    ctx: egui::Context,
) {
    let mut wanted = [None; NUM_LANES];
    let mut active = [None; NUM_LANES];
    loop {
        match rx.recv_timeout(Duration::from_millis(24)) {
            Ok(state) => wanted = state,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            _ => {}
        }
        for i in 0..NUM_LANES {
            let Some(p) = wanted[i] else {
                if active[i].take().is_some() {
                    let _ = call(json!({"command":"board_remove","board":board(i)}));
                }
                continue;
            };
            if active[i] != Some(p) {
                if call(draw(i, p)).is_ok() {
                    active[i] = Some(p)
                } else {
                    thread::sleep(Duration::from_millis(400));
                }
                continue;
            }
            let Ok(reply) = call(json!({"command":"state_get","board":board(i)})) else {
                active[i] = None;
                continue;
            };
            if let Some(q) = read(&reply["state"]) {
                if q != p && tx.try_send((i, p, q)).is_ok() {
                    active[i] = Some(q);
                    wanted[i] = Some(q);
                    ctx.request_repaint();
                }
            }
        }
    }
    for (i, p) in active.iter().enumerate() {
        if p.is_some() {
            let _ = call(json!({"command":"board_remove","board":board(i)}));
        }
    }
}
#[test]
fn board_round_trip() {
    let p = Patch {
        program: 2,
        sync: 1,
        rewrite: true,
        bank: 3,
        values: leviathan_dsp::fpga::BASE,
    };
    let mut s = draw(0, p);
    assert_eq!(read(&s["state"]), Some(p));
    s["state"]["p0"] = json!(101);
    assert_eq!(read(&s["state"]), None);
}
