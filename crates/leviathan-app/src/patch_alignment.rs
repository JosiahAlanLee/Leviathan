// SPDX-License-Identifier: BSD-3-Clause
//! Feed-forward latency alignment. Each audio cable and implicit dry lane
//! has a line. Planning runs on graph/stage changes, never per sample.
use leviathan_core::NUM_LANES;
use leviathan_dsp::patchbay::{
    PatchDest, PatchGraph, PatchModule, PatchSource, SignalKind, MAX_PATCH_CABLES,
    MAX_PATCH_NODES, MAX_PLUGIN_SLOTS,
};

pub(super) const MAX_STAGE: usize = 8192;
pub(super) const CAPACITY: usize = MAX_STAGE * MAX_PLUGIN_SLOTS;
const LINES: usize = MAX_PATCH_CABLES + NUM_LANES;

#[derive(Default, Copy, Clone)]
struct Line {
    delay: usize,
    position: usize,
    valid: usize,
}

pub(super) struct Alignment {
    pub(super) generation: u64,
    lines: [Line; LINES],
    samples: Box<[[f32; 2]]>,
    routes: [Option<leviathan_dsp::patchbay::PatchCable>; MAX_PATCH_CABLES],
}

impl Alignment {
    pub(super) fn new() -> Self {
        Self {
            generation: 0,
            lines: [Line::default(); LINES],
            samples: vec![[0.; 2]; LINES * CAPACITY].into_boxed_slice(),
            routes: [None; MAX_PATCH_CABLES],
        }
    }

    pub(super) fn reset(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        for line in &mut self.lines {
            line.valid = 0;
            line.position = 0;
        }
    }

    pub(super) fn plan(&mut self, graph: &PatchGraph, latency: impl Fn(u16) -> usize) {
        let mut arrival = [0; MAX_PATCH_NODES];
        let mut delays = [0; LINES];
        let mut routes = [None; MAX_PATCH_CABLES];
        let cables = &graph.cables[..usize::from(graph.cable_count)];
        for (i, c) in cables.iter().enumerate() {
            // Never lengthen an intentional feedback edge, or a CV/gate wire.
            if !graph.delayed_cables[i] && graph.dest_kind(c.dest) == Some(SignalKind::Audio) {
                routes[i] = Some(*c);
            }
        }
        let source_time = |source, times: &[usize; MAX_PATCH_NODES]| match source {
            PatchSource::NodeOut { node_id, .. } => graph.node_index(node_id).map_or(0, |i| times[i]),
            _ => 0,
        };
        for &index in &graph.exec_order[..usize::from(graph.node_count)] {
            let i = usize::from(index);
            let node = &graph.nodes[i];
            let inputs = routes.iter().enumerate().filter_map(|(ci, cable)| {
                let cable = cable.as_ref()?;
                match cable.dest {
                    PatchDest::NodeIn { node_id, .. } if node_id == node.id =>
                        Some((ci, source_time(cable.source, &arrival))),
                    _ => None,
                }
            });
            let latest = inputs.clone().map(|(_, t)| t).max().unwrap_or(0);
            for (ci, t) in inputs {
                delays[ci] = latest - t;
            }
            arrival[i] = latest;
            if !node.bypassed && matches!(node.module, PatchModule::Plugin) {
                arrival[i] += latency(node.id);
            }
        }
        // All lane returns and the auxiliary return meet at the mixer. Ignore
        // unplugged branches so editing an unused effect adds no dry latency.
        let outputs = routes.iter().enumerate().filter_map(|(ci, cable)| {
            let cable = cable.as_ref()?;
            match cable.dest {
                PatchDest::LaneAudioReturn(_) | PatchDest::MasterAuxReturn =>
                    Some((ci, source_time(cable.source, &arrival))),
                _ => None,
            }
        });
        let longest = outputs.clone().map(|(_, t)| t).max().unwrap_or(0);
        for (ci, t) in outputs {
            delays[ci] = longest - t;
        }
        delays[MAX_PATCH_CABLES..].fill(longest);
        for (i, (line, delay)) in self.lines.iter_mut().zip(delays).enumerate() {
            if line.delay != delay || (i < MAX_PATCH_CABLES && routes[i] != self.routes[i]) {
                *line = Line { delay, ..Default::default() };
            }
        }
        self.routes = routes;
    }

    /// Samples every lane, and so the mix, is held back by.
    #[inline]
    pub(super) fn latency(&self) -> usize { self.lines[MAX_PATCH_CABLES].delay }

    #[inline]
    pub(super) fn tick(&mut self, index: usize, input: [f32; 2]) -> [f32; 2] {
        let line = &mut self.lines[index];
        if line.delay == 0 { return input; }
        let cell = &mut self.samples[index * CAPACITY + line.position];
        let output = if line.valid == line.delay {
            *cell
        } else {
            line.valid += 1;
            [0.; 2]
        };
        *cell = input;
        line.position += 1;
        if line.position == line.delay { line.position = 0; }
        output
    }
}
