// SPDX-License-Identifier: BSD-3-Clause
use crate::probes::{self, NodeFrames, MIX_TAPS};
use leviathan_dsp::audio_analysis::{ProbeReading, StereoProbe, PROBE_BAND_HZ};
use leviathan_dsp::eq::MixerEq;
use leviathan_dsp::patchbay::PatchGraph;
use leviathan_dsp::MixTaps;
use serde_json::json;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) struct Selection {
    pub mixer: bool,
    pub spectrum: usize,
    pub patch: bool,
    pub all: bool,
}

impl Selection {
    pub(crate) fn is_enabled(self) -> bool {
        self.mixer || self.patch || self.all
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Frame {
    pub mix: MixTaps,
    pub nodes: NodeFrames,
    pub node_count: usize,
    pub selection: Selection,
    pub rate: u32,
    pub epoch: u64,
}

#[derive(Default)]
pub(crate) struct Snapshot {
    pub mix: [Option<ProbeReading>; MIX_TAPS],
    pub nodes: Vec<(u16, ProbeReading)>,
    pub rate: u32,
}

pub(crate) type Producer = rtrb::Producer<Frame>;
pub(crate) type Consumer = rtrb::Consumer<Snapshot>;

pub(crate) fn channel() -> io::Result<(Producer, Consumer)> {
    let (frames, input) = rtrb::RingBuffer::new(8192);
    let (output, snapshots) = rtrb::RingBuffer::new(2);
    std::thread::Builder::new()
        .name("leviathan-live-probes".into())
        .spawn(move || run(input, output))?;
    Ok((frames, snapshots))
}

type Meter = Box<StereoProbe>;

#[derive(Default)]
struct Worker {
    rate: u32,
    epoch: u64,
    selection: Selection,
    mix: Vec<Meter>,
    nodes: Vec<(u16, Meter)>,
}

impl Worker {
    fn push(&mut self, frame: Frame) {
        if frame.rate != self.rate || frame.epoch != self.epoch {
            self.rate = frame.rate;
            self.epoch = frame.epoch;
            self.mix.clear();
            self.nodes.clear();
            self.selection = Selection::default();
        }
        if (frame.selection.mixer || frame.selection.all) && self.mix.is_empty() {
            self.mix = (0..MIX_TAPS)
                .map(|_| crate::init_box(|slot| StereoProbe::init(slot, self.rate)))
                .collect();
        }
        if frame.selection != self.selection {
            if !(frame.selection.mixer || frame.selection.all) {
                self.mix.clear();
            }
            for (i, meter) in self.mix.iter_mut().enumerate() {
                meter.set_spectrum_enabled(frame.selection.all || frame.selection.spectrum == i);
            }
        }
        self.selection = frame.selection;
        for (meter, pair) in self.mix.iter_mut().zip(probes::mix_frames(frame.mix)) {
            meter.push(pair);
        }
        let nodes = &frame.nodes[..frame.node_count];
        if !self
            .nodes
            .iter()
            .map(|(id, _)| *id)
            .eq(nodes.iter().map(|(id, _)| *id))
        {
            self.nodes
                .retain(|(id, _)| nodes.iter().any(|(next, _)| next == id));
            for (i, &(id, _)) in nodes.iter().enumerate() {
                if let Some(previous) = self.nodes.iter().position(|(node, _)| *node == id) {
                    self.nodes.swap(i, previous);
                } else {
                    let mut meter = crate::init_box(|slot| StereoProbe::init(slot, self.rate));
                    meter.set_spectrum_enabled(frame.selection.all);
                    self.nodes.insert(i, (id, meter));
                }
            }
        }
        for ((_, meter), (_, pair)) in self.nodes.iter_mut().zip(nodes) {
            meter.set_spectrum_enabled(frame.selection.all);
            meter.push(*pair);
        }
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            rate: self.rate,
            mix: std::array::from_fn(|i| self.mix.get(i).map(|meter| meter.live())),
            nodes: self
                .nodes
                .iter()
                .map(|(id, meter)| (*id, meter.live()))
                .collect(),
        }
    }
}

fn run(mut input: rtrb::Consumer<Frame>, mut output: rtrb::Producer<Snapshot>) {
    let mut worker = Worker::default();
    let mut last = Instant::now();
    while !input.is_abandoned() && !output.is_abandoned() {
        // Bound each drain so publication is still possible if the producer
        // is faster than analysis. A full queue drops new frames on the RT side.
        let mut updated = false;
        for _ in 0..input.slots() {
            let Ok(frame) = input.pop() else {
                break;
            };
            worker.push(frame);
            updated = true;
        }
        if updated && last.elapsed() >= Duration::from_millis(80) {
            let _ = output.push(worker.snapshot());
            last = Instant::now();
        }
        std::thread::sleep(Duration::from_millis(4));
    }
}

pub(crate) struct SnapshotFile {
    pub(crate) path: PathBuf,
    last_attempt: Option<Instant>,
}

impl SnapshotFile {
    pub(crate) fn new(path: PathBuf) -> Self {
        Self {
            path,
            last_attempt: None,
        }
    }

    pub(crate) fn poll(
        &mut self,
        now: Instant,
        snapshot: &Snapshot,
        graph: &PatchGraph,
        eq: MixerEq,
    ) -> io::Result<()> {
        if snapshot.rate == 0
            || self
                .last_attempt
                .is_some_and(|last| now.duration_since(last) < Duration::from_millis(500))
        {
            return Ok(());
        }
        self.last_attempt = Some(now);
        write_snapshot(&self.path, snapshot, graph, eq)
    }
}

fn write_snapshot(
    path: &Path,
    snapshot: &Snapshot,
    graph: &PatchGraph,
    eq: MixerEq,
) -> io::Result<()> {
    let names = probes::patch_names(graph);
    let keys = probes::tap_keys(&names);
    let mut taps: serde_json::Map<_, _> = keys
        .iter()
        .zip(snapshot.mix.iter())
        .filter_map(|(key, reading)| {
            reading.map(|reading| (key.clone(), probes::reading_json(reading)))
        })
        .collect();
    let mut nodes = serde_json::Map::new();
    for (key, (id, name)) in keys[MIX_TAPS..].iter().zip(names) {
        if let Some((_, reading)) = snapshot.nodes.iter().find(|(node, _)| *node == id) {
            taps.insert(key.clone(), probes::reading_json(*reading));
            nodes.insert(key.clone(), json!({"id": id, "name": name}));
        }
    }
    let snapshot = json!({
        "schema_version": 1, "sample_rate": snapshot.rate, "bands_hz": PROBE_BAND_HZ,
        "taps": taps, "probe_nodes": nodes, "eq_response_db": probes::eq_curves(eq, snapshot.rate),
    });
    let mut output = probes::AtomicJson::new(path)?;
    serde_json::to_writer(output.writer(), &snapshot)?;
    output.publish()
}
