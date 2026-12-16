// SPDX-License-Identifier: BSD-3-Clause
//! The render thread accumulates bits between telemetry publications. The UI
//! retains short events across repaints and expires disconnected telemetry.
use leviathan_dsp::patchbay::{CableActivity, PatchGraph, SignalKind, MAX_PATCH_CABLES};
use std::hash::{DefaultHasher, Hash, Hasher};

#[derive(Clone, Copy, Default)]
pub(crate) struct Report {
    pub key: u64,
    pub bits: CableActivity,
}

// Computed when installing a graph, never per sample. Canvas layout is irrelevant.
pub(crate) fn key(g: &PatchGraph) -> u64 {
    let mut h = DefaultHasher::new();
    g.enabled.hash(&mut h);
    g.cables[..usize::from(g.cable_count).min(MAX_PATCH_CABLES)].hash(&mut h);
    for n in g.nodes.iter().take(g.node_count as usize) {
        (n.id, n.bypassed, std::mem::discriminant(&n.module)).hash(&mut h);
    }
    h.finish()
}

#[derive(Clone, Copy, Default)]
struct Pulse {
    read_until: f64,
    active_until: f64,
    clock_until: f64,
}

pub(super) struct Monitor {
    key: Option<u64>,
    fresh_until: f64,
    pulses: [Pulse; MAX_PATCH_CABLES],
}

impl Default for Monitor {
    fn default() -> Self {
        Self {
            key: None,
            fresh_until: 0.,
            pulses: [Pulse::default(); MAX_PATCH_CABLES],
        }
    }
}

impl Monitor {
    pub(super) fn receive(&mut self, report: Report, now: f64) {
        if self.key != Some(report.key) {
            self.pulses.fill(Pulse::default());
            self.key = Some(report.key);
        }
        self.fresh_until = now + 0.35;
        let mut read = report.bits.read;
        while read != 0 {
            let i = read.trailing_zeros() as usize;
            read &= read - 1;
            let Some(p) = self.pulses.get_mut(i) else {
                continue;
            };
            p.read_until = now + 0.15;
            if report.bits.active & (1 << i) != 0 {
                p.active_until = now + 0.15;
            }
            if report.bits.clock & (1 << i) != 0 {
                p.clock_until = now + 0.15;
            }
        }
    }

    pub(super) fn view(&self, g: &PatchGraph, now: f64) -> View {
        let mut v = View::default();
        if !g.enabled || now >= self.fresh_until || self.key != Some(key(g)) {
            return v;
        }
        v.live = true;
        for (i, p) in self.pulses.iter().enumerate().take(g.cable_count as usize) {
            if p.read_until > now {
                v.bits.read |= 1 << i;
            }
            if p.active_until > now {
                v.bits.active |= 1 << i;
            }
            if p.clock_until > now {
                v.bits.clock |= 1 << i;
            }
        }
        v
    }
}

#[derive(Default)]
pub(super) struct View {
    pub live: bool,
    bits: CableActivity,
}

impl View {
    pub fn active(&self, i: usize) -> bool {
        self.bits.active & (1 << i) != 0
    }
    pub fn clock(&self, i: usize) -> bool {
        self.bits.clock & (1 << i) != 0
    }
    pub fn label(&self, g: &PatchGraph, i: usize) -> &'static str {
        if !self.live {
            return "Offline";
        }
        if self.bits.read & (1 << i) == 0 {
            return "No read";
        }
        match (g.dest_kind(g.cables[i].dest), self.active(i)) {
            (Some(SignalKind::Audio), true) => "Audio",
            (Some(SignalKind::Audio), false) => "Quiet",
            (Some(SignalKind::Gate), true) => "High",
            (Some(SignalKind::Gate), false) => "Low",
            (Some(SignalKind::Cv), true) => "CV",
            (Some(SignalKind::Cv), false) => "Near zero",
            (Some(SignalKind::ByteBus), true) if self.clock(i) => "Bus + clock",
            (Some(SignalKind::ByteBus), true) => "Bus present",
            (Some(SignalKind::ByteBus), false) => "No word",
            (None, _) => "Unknown",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use leviathan_dsp::patchbay::{PatchCable, PatchDest, PatchHost, PatchSource};
    #[test]
    fn live_cable_labels_survive_ui_drain_and_expire_on_rewire_or_timeout() {
        let mut graph = PatchGraph::default();
        graph.cable_count = 2;
        graph.cables[0] = PatchCable {
            source: PatchSource::LaneAudio(0),
            dest: PatchDest::MasterAuxReturn,
        };
        graph.cables[1] = PatchCable {
            source: PatchSource::LaneGate(0),
            dest: PatchDest::LaneGateOverride(1),
        };
        let host = crate::patch_host::PatchHostBox::new(48000.);
        host.set_graph(&graph).unwrap();
        let bank = crate::init_box(leviathan_dsp::sampler::SampleBank::init);
        let mut ui = Monitor::default();
        let step = |level| {
            let mut cv = leviathan_core::CvFrame::default();
            cv.gate_v[0] = level;
            host.process_frame(
                &cv,
                120.,
                48000.,
                &mut [[level * 0.01; 2]; leviathan_core::NUM_LANES],
                [0.; 2],
                &bank,
                None,
            );
            host.cable_report()
        };
        ui.receive(step(10.), 1.);
        ui.receive(step(0.), 1.);
        assert_eq!(ui.view(&graph, 1.1).label(&graph, 0), "Audio");
        assert_eq!(ui.view(&graph, 1.1).label(&graph, 1), "High");
        ui.receive(step(0.), 1.2);
        let quiet = ui.view(&graph, 1.2);
        assert_eq!(quiet.label(&graph, 0), "Quiet");
        assert_eq!(quiet.label(&graph, 1), "Low");
        assert_eq!(ui.view(&graph, 1.4).label(&graph, 1), "No read");
        assert!(!ui.view(&graph, 1.6).live);
        ui.receive(step(10.), 2.);
        graph.cables.swap(0, 1);
        assert!(!ui.view(&graph, 2.).live);
        host.set_graph(&graph).unwrap();
        ui.receive(step(0.), 2.);
        assert_eq!(ui.view(&graph, 2.).label(&graph, 0), "Low");
        graph.enabled = false;
        assert!(!ui.view(&graph, 2.).live);
    }
}
