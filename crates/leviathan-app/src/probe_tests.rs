// SPDX-License-Identifier: BSD-3-Clause
use crate::cli_parity::CliOutcome;
use crate::live_probes::{Snapshot, SnapshotFile};
use crate::probes::AtomicJson;
use serde_json::Value;
use std::fs;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};

struct OutputDir(PathBuf);

impl OutputDir {
    fn new(test: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("leviathan-probes-{test}-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for OutputDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn chain_project(dir: &OutputDir) -> PathBuf {
    // At 120 BPM the first entry plays five beats and the second plays two.
    // Chain positions deliberately differ from the pattern indices.
    let pattern = |length| {
        let mut pattern = leviathan_core::Pattern {
            length,
            ..Default::default()
        };
        pattern.lanes[0][0] = leviathan_core::NoteCell {
            active: true,
            midi: 52,
            velocity: 110,
            ..Default::default()
        };
        pattern
    };
    let mut chain = leviathan_core::PatternChain::default();
    assert!(chain.push(1));
    assert!(chain.push(0));
    let project = crate::project::Project {
        bpm: 120.0,
        master_send: 0.0,
        delay_mode: Default::default(),
        bender_params: Default::default(),
        lane_mix: Default::default(),
        lane_patches: leviathan_dsp::default_lane_patches(),
        patterns: vec![pattern(8), pattern(20)],
        selected_pattern: 0,
        chain,
        samples: Default::default(),
        sample_regions: Default::default(),
        custom_shader: None,
        voice_calibration: false,
        instruments: Default::default(),
    };
    let path = dir.0.join("score.leviathan.json");
    crate::project::save(&path, project).unwrap();
    path
}

fn cli(args: &[&str]) {
    assert_eq!(
        crate::run_cli_main(args.iter().map(|arg| (*arg).to_owned())),
        CliOutcome::Exit(0)
    );
}

#[test]
fn probe_only_matches_the_json_written_with_a_wav() {
    let dir = OutputDir::new("only");
    let project = chain_project(&dir);
    let only = dir.0.join("only.json");
    let companion = dir.0.join("companion.json");
    let wav = dir.0.join("mix.wav");
    cli(&[
        "--probe",
        only.to_str().unwrap(),
        project.to_str().unwrap(),
        "--chain",
        "--tail",
        "0.1",
    ]);
    assert_eq!(
        fs::read_dir(&dir.0).unwrap().count(),
        2,
        "only the project and probe JSON"
    );
    cli(&[
        "--render-wav",
        project.to_str().unwrap(),
        wav.to_str().unwrap(),
        "--chain",
        "--tail",
        "0.1",
        "--probe",
        companion.to_str().unwrap(),
    ]);
    assert!(wav.is_file());
    let only = fs::read(only).unwrap();
    assert_eq!(only, fs::read(companion).unwrap());
    let json: Value = serde_json::from_slice(&only).unwrap();
    assert_eq!(json["schema_version"], 2);
    let overall = &json["taps"]["master"]["overall"];
    assert!(overall["integrated_lufs"].is_number());
    for old in ["momentary_lufs", "short_term_lufs", "vu_dbfs", "fast_peak_dbfs", "hold_dbfs"] {
        assert!(overall.get(old).is_none(), "{old}");
    }
    let windows = json["time_series"].as_array().unwrap();
    for metric in ["max_momentary_lufs", "max_short_term_lufs", "max_vu_dbfs"] {
        let level = |reading: &Value| if metric == "max_vu_dbfs" {
            reading[metric][0].as_f64()
        } else {
            reading[metric].as_f64()
        };
        let highest = windows.iter().filter_map(|w| level(&w["taps"]["master"])).reduce(f64::max);
        assert!(highest.is_some(), "{metric}");
        assert_eq!(level(overall), highest, "{metric}");
    }
}

fn chain_windows(resolution: &str) -> Vec<Value> {
    let dir = OutputDir::new(resolution.replace(':', "-").as_str());
    let project = chain_project(&dir);
    let output = dir.0.join("probes.json");
    cli(&[
        "--probe",
        output.to_str().unwrap(),
        project.to_str().unwrap(),
        "--chain",
        "--tail",
        "0",
        "--probe-window",
        resolution,
    ]);
    let json: Value = serde_json::from_slice(&fs::read(output).unwrap()).unwrap();
    assert_eq!(json["window"], resolution);
    json["time_series"].as_array().unwrap().clone()
}

fn label(row: &Value, expected: (usize, usize, usize, usize, f64)) {
    let (chain, pattern, bar, beat, start) = expected;
    assert_eq!(row["chain_index"], chain);
    assert_eq!(row["pattern"], pattern);
    assert_eq!(row["bar"], bar);
    assert_eq!(row["beat"], beat);
    // At most half a sample separates the decoded time from the expected grid.
    assert!(
        (row["start_seconds"].as_f64().unwrap() - start).abs() < 0.5 / 48_000.0,
        "{expected:?} vs {row}"
    );
}

#[test]
fn beat_windows_follow_the_bar_and_restart_at_the_next_pattern() {
    let rows = chain_windows("beat");
    assert_eq!(rows.len(), 7);
    assert!(rows[0]["taps"]["master"]["max_short_term_lufs"].is_null());
    assert!(rows[6]["taps"]["master"]["max_short_term_lufs"].is_number());
    for (row, expected) in rows.iter().zip([
        (0, 1, 1, 1, 0.0),
        (0, 1, 1, 2, 0.5),
        (0, 1, 1, 3, 1.0),
        (0, 1, 1, 4, 1.5),
        (0, 1, 2, 1, 2.0),
        (1, 0, 1, 1, 2.5),
        (1, 0, 1, 2, 3.0),
    ]) {
        label(row, expected);
        assert_eq!(row["duration_seconds"], 0.5);
    }
}

#[test]
fn pattern_windows_start_at_the_chain_transition() {
    let rows = chain_windows("pattern");
    assert_eq!(rows.len(), 2);
    label(&rows[0], (0, 1, 1, 1, 0.0));
    label(&rows[1], (1, 0, 1, 1, 2.5));
    assert_eq!(rows[0]["duration_seconds"], 2.5);
    assert_eq!(rows[1]["duration_seconds"], 1.0);
}

#[test]
fn seconds_windows_stay_sample_aligned_at_the_chain_transition() {
    let rows = chain_windows("seconds:0.1");
    assert_eq!(rows.len(), 35);
    for (i, row) in rows.iter().enumerate() {
        let chain = usize::from(i >= 25);
        let local = if chain == 0 { i } else { i - 25 };
        label(
            row,
            (
                chain,
                1 - chain,
                local / 20 + 1,
                local / 5 % 4 + 1,
                i as f64 / 10.0,
            ),
        );
    }
}

#[test]
fn live_snapshot_publishes_a_complete_file_every_half_second() {
    let dir = OutputDir::new("live");
    let path = dir.0.join("live.json");
    let mut writer = SnapshotFile::new(path.clone());
    let graph = Default::default();
    let eq = Default::default();
    let started = Instant::now();
    let mut snapshot = Snapshot::default();
    writer.poll(started, &snapshot, &graph, eq).unwrap();
    assert!(!path.exists(), "waits for audio");
    let mut meter = leviathan_dsp::audio_analysis::StereoProbe::new(48_000);
    let read = || serde_json::from_slice::<Value>(&fs::read(&path).unwrap()).unwrap();
    for (millis, incoming, published) in [
        (0, 0.125, 0.125_f32),
        (499, 0.25, 0.125),
        (500, 0.25, 0.25),
        (999, 0.5, 0.25),
        (1_000, 0.5, 0.5),
    ] {
        meter.push([incoming; 2]);
        snapshot.rate = 48_000;
        snapshot.mix[crate::probes::MASTER] = Some(meter.live());
        writer
            .poll(
                started + Duration::from_millis(millis),
                &snapshot,
                &graph,
                eq,
            )
            .unwrap();
        let current = read();
        assert_eq!(current["schema_version"], 1);
        assert_eq!(current["sample_rate"], 48_000);
        let peak = current["taps"]["master"]["peak_dbfs"][0].as_f64().unwrap();
        assert!((peak - 20.0 * f64::from(published).log10()).abs() < 0.001);
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
    }
}

#[test]
fn atomic_snapshot_keeps_the_previous_file_visible_until_rename() {
    let dir = OutputDir::new("atomic");
    let path = dir.0.join("live.json");
    fs::write(&path, br#"{"old":true}"#).unwrap();
    let mut reader = fs::File::open(&path).unwrap();
    let mut snapshot = AtomicJson::new(&path).unwrap();
    snapshot.writer().write_all(br#"{"new":"#).unwrap();
    snapshot.writer().flush().unwrap();
    assert_eq!(fs::read(&path).unwrap(), br#"{"old":true}"#);
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2);
    snapshot.writer().write_all(b"true}").unwrap();
    snapshot.publish().unwrap();
    assert_eq!(fs::read(&path).unwrap(), br#"{"new":true}"#);
    let mut old_bytes = Vec::new();
    reader.read_to_end(&mut old_bytes).unwrap();
    assert_eq!(old_bytes, br#"{"old":true}"#);
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
}
