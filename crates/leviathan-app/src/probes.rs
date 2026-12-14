// SPDX-License-Identifier: BSD-3-Clause
use leviathan_core::{SongStatus, NUM_LANES};
use leviathan_dsp::audio_analysis::{BallisticMaxima, ProbeReading, StereoProbe, PROBE_BAND_HZ};
use leviathan_dsp::eq::MixerEq;
use leviathan_dsp::patchbay::{PatchGraph, PatchModule, MAX_PATCH_NODES};
use leviathan_dsp::MixTaps;
use serde::Serialize;
use serde_json::{json, Value};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub(crate) const MIX_TAPS: usize = NUM_LANES + 3;
pub(crate) const MASTER: usize = NUM_LANES + 2;
pub(crate) const FX: usize = NUM_LANES;
pub(crate) const AUX: usize = NUM_LANES + 1;

pub(crate) fn mix_name(index: usize) -> String {
    match index {
        MASTER => "master".into(),
        FX => "fx_return".into(),
        AUX => "aux_return".into(),
        lane => format!("lane{}", lane + 1),
    }
}

pub(crate) fn mix_frames(taps: MixTaps) -> [[f32; 2]; MIX_TAPS] {
    std::array::from_fn(|i| match i {
        MASTER => taps.master,
        FX => taps.fx_return,
        AUX => taps.aux_return,
        lane => taps.lanes[lane],
    })
}

pub(crate) fn reading_json(r: ProbeReading) -> Value {
    json!({
        "peak_dbfs": r.peak_dbfs,
        "true_peak_dbtp": r.true_peak_dbtp,
        "fast_peak_dbfs": r.fast_peak_dbfs,
        "hold_dbfs": r.hold_dbfs,
        "rms_dbfs": r.rms_dbfs,
        "vu_dbfs": r.vu_dbfs,
        "clipped": r.clipped,
        "dc_offset": r.dc_offset,
        "correlation": r.correlation,
        "crest_db": r.crest_db,
        "momentary_lufs": r.momentary_lufs,
        "short_term_lufs": r.short_term_lufs,
        "integrated_lufs": r.integrated_lufs,
        "lra_lu": r.lra_lu,
        "spectrum_dbfs": r.spectrum_dbfs,
        "centroid_hz": r.centroid_hz,
        "band_shares": {
            "sub": r.band_shares[0], "low": r.band_shares[1], "low_mid": r.band_shares[2],
            "high": r.band_shares[3], "air": r.band_shares[4],
        },
    })
}

fn offline_reading_json(reading: ProbeReading, maxima: BallisticMaxima) -> Value {
    let mut json = reading_json(reading);
    let fields = json.as_object_mut().expect("probe reading is an object");
    for name in ["momentary_lufs", "short_term_lufs", "vu_dbfs", "fast_peak_dbfs", "hold_dbfs"] {
        fields.remove(name);
    }
    fields.insert("max_momentary_lufs".into(), json!(maxima.momentary_lufs));
    fields.insert("max_short_term_lufs".into(), json!(maxima.short_term_lufs));
    fields.insert("max_vu_dbfs".into(), json!(maxima.vu_dbfs()));
    json
}

pub(crate) fn eq_curves(eq: MixerEq, rate: u32) -> Value {
    let maps = eq
        .lanes
        .into_iter()
        .enumerate()
        .chain([(MASTER, eq.master)]);
    Value::Object(
        maps.filter(|(_, eq)| eq.enabled)
            .map(|(i, eq)| (mix_name(i), json!(eq.response(rate as f32))))
            .collect(),
    )
}

pub(crate) fn patch_names(graph: &PatchGraph) -> Vec<(u16, String)> {
    graph.nodes[..usize::from(graph.node_count)]
        .iter()
        .filter_map(|node| {
            let PatchModule::Probe { name } = node.module else {
                return None;
            };
            Some((node.id, name.as_str().to_string()))
        })
        .collect()
}

pub(crate) fn tap_keys(nodes: &[(u16, String)]) -> Vec<String> {
    let mut keys: Vec<String> = (0..MIX_TAPS).map(mix_name).collect();
    for (id, name) in nodes {
        let duplicate = nodes
            .iter()
            .any(|(other, other_name)| id != other && name == other_name);
        let mut key = name.clone();
        if duplicate || keys.contains(&key) {
            key = format!("{name}#{id}");
            while keys.contains(&key) || nodes.iter().any(|(_, name)| name == &key) {
                key.push('#');
            }
        }
        keys.push(key);
    }
    keys
}

type PatchFrames = [(u16, [f32; 2]); MAX_PATCH_NODES];
pub(crate) type NodeFrames = PatchFrames;

pub(crate) type AtomicJson = AtomicOutput;

pub(crate) struct AtomicOutput {
    destination: PathBuf,
    temporary: PathBuf,
    writer: Option<BufWriter<File>>,
}

impl AtomicOutput {
    pub(crate) fn new(destination: &Path) -> io::Result<Self> {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let parent = destination.parent().unwrap_or_else(|| Path::new("."));
        let sequence = SERIAL.fetch_add(1, Ordering::Relaxed);
        let temporary = parent.join(format!(
            ".leviathan-probe-{}-{sequence}.tmp",
            std::process::id()
        ));
        let writer = BufWriter::new(
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary)?,
        );
        Ok(Self {
            destination: destination.to_owned(),
            temporary,
            writer: Some(writer),
        })
    }

    pub(crate) fn writer(&mut self) -> &mut BufWriter<File> {
        self.writer.as_mut().expect("staged writer is open")
    }

    pub(crate) fn read_back(&mut self) -> io::Result<File> {
        self.writer().flush()?;
        File::open(&self.temporary)
    }

    pub(crate) fn publish(mut self) -> io::Result<()> {
        let mut writer = self.writer.take().expect("staged writer is open");
        writer.flush()?;
        drop(writer);
        fs::rename(&self.temporary, &self.destination)
    }
}

impl Drop for AtomicOutput {
    fn drop(&mut self) {
        drop(self.writer.take());
        let _ = fs::remove_file(&self.temporary);
    }
}

#[derive(Clone, Copy, Default)]
#[cfg_attr(target_os = "android", allow(dead_code))]
pub(crate) enum ProbeWindow {
    #[default]
    Bar,
    Beat,
    Pattern,
    Seconds(f64),
}

#[cfg(not(target_os = "android"))]
impl std::str::FromStr for ProbeWindow {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "bar" => Ok(Self::Bar),
            "beat" => Ok(Self::Beat),
            "pattern" => Ok(Self::Pattern),
            _ => value
                .strip_prefix("seconds:")
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|s| s.is_finite() && *s >= 0.01)
                .map(Self::Seconds)
                .ok_or("Expected bar, beat, pattern, or seconds:N (N >= 0.01)"),
        }
    }
}

impl ProbeWindow {
    fn label(self) -> String {
        match self {
            Self::Bar => "bar".into(),
            Self::Beat => "beat".into(),
            Self::Pattern => "pattern".into(),
            Self::Seconds(n) => format!("seconds:{n}"),
        }
    }
}

pub(crate) struct ProbeRequest {
    pub path: PathBuf,
    pub window: ProbeWindow,
}

#[derive(Clone, Copy, Serialize)]
struct WindowStart {
    chain_index: Option<usize>,
    chain_pass: u8,
    auto_fill: bool,
    pattern: usize,
    bar: u32,
    beat: u32,
    start_seconds: f64,
    tail: bool,
}

pub(crate) struct ProbePosition {
    pub song: SongStatus,
    pub local_beat: f64,
    pub pattern_started: bool,
    pub in_tail: bool,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct GainReduction {
    sum_db: f64,
    max_db: f32,
}

#[derive(Serialize)]
pub(crate) struct GainStats {
    mean_reduction_db: f32,
    max_reduction_db: f32,
}

impl GainReduction {
    pub fn record(&mut self, db: f32) {
        self.sum_db += f64::from(db);
        self.max_db = self.max_db.max(db);
    }

    pub fn stats(self, frames: u32) -> GainStats {
        GainStats {
            mean_reduction_db: (self.sum_db / f64::from(frames.max(1))) as f32,
            max_reduction_db: self.max_db,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct LaneCompressorStats {
    gain: GainReduction,
    detector_peak: f32,
    detector_sum_squares: f64,
}

impl LaneCompressorStats {
    fn record(&mut self, reduction_db: f32, detector: f32) {
        self.gain.record(reduction_db);
        self.detector_peak = self.detector_peak.max(detector);
        self.detector_sum_squares += f64::from(detector).powi(2);
    }

    fn add_to(self, reading: &mut Value, frames: u32) {
        let mean_power = self.detector_sum_squares / f64::from(frames.max(1));
        reading["compressor_input"] = json!({
            "peak_dbfs": 20.0 * f64::from(self.detector_peak).max(1e-9).log10(),
            "rms_dbfs": 10.0 * mean_power.max(1e-18).log10(),
        });
        reading["gain_reduction"] = json!(self.gain.stats(frames));
    }
}

fn offline_tap(
    index: usize,
    mut reading: Value,
    compressor: &[LaneCompressorStats; NUM_LANES],
    frames: u32,
) -> Value {
    if let Some(stats) = compressor.get(index) {
        stats.add_to(&mut reading, frames);
    }
    reading
}

pub(crate) struct OfflineProbes {
    json: AtomicJson,
    window: ProbeWindow,
    rate: u32,
    names: Vec<(u16, String)>,
    keys: Vec<String>,
    total: Vec<Box<StereoProbe>>,
    maxima: Vec<BallisticMaxima>,
    segment: Vec<Box<StereoProbe>>,
    total_compressor: [LaneCompressorStats; NUM_LANES],
    segment_compressor: [LaneCompressorStats; NUM_LANES],
    segment_start_sample: u32,
    start: Option<WindowStart>,
    samples: u32,
    window_index: u64,
    next_window_sample: u64,
    commas: bool,
}

impl OfflineProbes {
    pub(crate) fn new(request: ProbeRequest, graph: &PatchGraph, rate: u32) -> io::Result<Self> {
        let names = patch_names(graph);
        let keys = tap_keys(&names);
        let analyzers = || {
            keys.iter()
                .map(|_| crate::init_box(|slot| StereoProbe::init(slot, rate)))
                .collect()
        };
        let mut json = AtomicJson::new(&request.path)?;
        json.writer().write_all(b"{\"time_series\":[")?;
        Ok(Self {
            total: analyzers(),
            segment: analyzers(),
            total_compressor: Default::default(),
            segment_compressor: Default::default(),
            segment_start_sample: 0,
            maxima: vec![BallisticMaxima::default(); keys.len()],
            json,
            rate,
            window: request.window,
            names,
            keys,
            start: None,
            samples: 0,
            window_index: 0,
            next_window_sample: u64::MAX,
            commas: false,
        })
    }

    pub(crate) fn push(
        &mut self,
        pos: ProbePosition,
        mix: MixTaps,
        nodes: &[(u16, [f32; 2])],
    ) -> io::Result<()> {
        let beat = pos.local_beat.max(0.0) as u32;
        let index = match self.window {
            ProbeWindow::Pattern => 0,
            ProbeWindow::Bar => u64::from(beat / 4),
            ProbeWindow::Beat => u64::from(beat),
            ProbeWindow::Seconds(_) => {
                self.window_index + u64::from(u64::from(self.samples) >= self.next_window_sample)
            }
        };
        let boundary = self.start.is_none_or(|previous| {
            if previous.tail != pos.in_tail {
                return true;
            }
            if pos.in_tail {
                return false;
            }
            index != self.window_index
                || (pos.pattern_started && !matches!(self.window, ProbeWindow::Seconds(_)))
        });
        if boundary {
            let seconds = f64::from(self.samples) / f64::from(self.rate);
            self.end_window(seconds)?;
            self.start = Some(WindowStart {
                chain_index: pos.song.chain_entry,
                chain_pass: pos.song.chain_pass,
                auto_fill: pos.song.auto_fill,
                pattern: pos.song.pattern,
                bar: beat / 4 + 1,
                beat: beat % 4 + 1,
                start_seconds: seconds,
                tail: pos.in_tail,
            });
            self.window_index = index;
            if let ProbeWindow::Seconds(n) = self.window {
                // Round each absolute boundary to a sample. Division in
                // seconds can put exact grid points a sample late.
                self.next_window_sample =
                    ((index + 1) as f64 * (n * f64::from(self.rate))).round() as u64;
            }
        }
        for (lane, db) in mix.lane_gain_reduction_db.into_iter().enumerate() {
            let detector = mix.lane_compressor_input_peak[lane];
            self.total_compressor[lane].record(db, detector);
            self.segment_compressor[lane].record(db, detector);
        }
        let mix = mix_frames(mix);
        let node_frames = self.names.iter().map(|(id, _)| {
            nodes
                .iter()
                .find(|(node, _)| id == node)
                .map_or([0.0; 2], |(_, frame)| *frame)
        });
        for ((total, segment), frame) in self
            .total
            .iter_mut()
            .zip(&mut self.segment)
            .zip(mix.into_iter().chain(node_frames))
        {
            total.push(frame);
            segment.push(frame);
        }
        self.samples += 1;
        Ok(())
    }

    fn end_window(&mut self, seconds: f64) -> io::Result<()> {
        let Some(start) = self.start else {
            return Ok(());
        };
        let frames = self.samples - self.segment_start_sample;
        let readings: serde_json::Map<_, _> = self
            .keys
            .iter()
            .zip(&mut self.segment)
            .zip(self.total.iter_mut().zip(&mut self.maxima))
            .enumerate()
            .map(|(index, ((key, analyzer), (total, maxima)))| {
                let window_maxima = total.take_ballistic_maxima();
                maxima.merge(window_maxima);
                let reading = analyzer.finish();
                analyzer.reset();
                let reading = offline_tap(
                    index,
                    offline_reading_json(reading, window_maxima),
                    &self.segment_compressor,
                    frames,
                );
                (key.clone(), reading)
            })
            .collect();
        self.segment_compressor = Default::default();
        self.segment_start_sample = self.samples;
        let window = json!({
            "chain_index": start.chain_index, "chain_pass": start.chain_pass, "auto_fill": start.auto_fill, "pattern": start.pattern, "bar": start.bar, "beat": start.beat,
            "start_seconds": start.start_seconds, "duration_seconds": seconds - start.start_seconds,
            "tail": start.tail, "taps": readings,
        });
        let writer = self.json.writer();
        if self.commas {
            writer.write_all(b",")?;
        }
        self.commas = true;
        writer.write_all(b"\n")?;
        serde_json::to_writer(writer, &window)?;
        Ok(())
    }

    pub(crate) fn finish(mut self, eq: MixerEq) -> io::Result<()> {
        let seconds = f64::from(self.samples) / f64::from(self.rate);
        self.end_window(seconds)?;
        let taps: serde_json::Map<_, _> = self
            .keys
            .iter()
            .zip(self.total.iter_mut().zip(self.maxima))
            .enumerate()
            .map(|(index, (key, (analyzer, maxima)))| {
                let reading = offline_reading_json(analyzer.finish(), maxima);
                let overall = offline_tap(index, reading, &self.total_compressor, self.samples);
                (key.clone(), json!({"overall": overall}))
            })
            .collect();
        let nodes: serde_json::Map<_, _> = self.keys[MIX_TAPS..]
            .iter()
            .zip(&self.names)
            .map(|(key, (id, name))| (key.clone(), json!({"id": id, "name": name})))
            .collect();
        let metadata = json!({
            "schema_version": 2, "sample_rate": self.rate, "window": self.window.label(),
            "duration_seconds": seconds, "bands_hz": PROBE_BAND_HZ, "taps": taps,
            "probe_nodes": nodes, "eq_response_db": eq_curves(eq, self.rate),
        });
        let writer = self.json.writer();
        writer.write_all(b"\n],")?;
        let body = serde_json::to_vec(&metadata)?;
        writer.write_all(&body[1..])?;
        writer.write_all(b"\n")?;
        self.json.publish()
    }
}
