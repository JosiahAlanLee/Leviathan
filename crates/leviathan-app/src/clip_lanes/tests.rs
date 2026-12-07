use super::*;
use leviathan_core::{EngineConfig, NoteCell, PlaybackRate, SongPlayer};
use serde_json::{json, Value};
use std::f64::consts::TAU;
use std::fs::{self, OpenOptions};
use std::io::BufWriter;

use crate::export::{ExportJob, ExportRequest, ExportSettings};
use crate::project;
use crate::wav::{StereoWav, WavEncoding};

const RATE: u32 = 48_000;
const EXAMPLE: &str = include_str!("../../../../docs/clip-lanes-example.leviathan.json");

struct Fixture(PathBuf);

impl Fixture {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("leviathan-clips-{}-{name}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn project(&self, clip_lanes: Value) -> PathBuf {
        let mut patterns = Vec::new();
        project::push_blank_pattern(&mut patterns);
        let value = json!({
            "version": 5, "bpm": 120, "patterns": patterns, "chain": [],
            "selected_pattern": 0, "sample_banks": [null, null, null, null],
            "instruments": { "clip_lanes": clip_lanes }
        });
        let path = self.0.join("project.leviathan.json");
        fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        path
    }

    fn prepare(&self, clip_lanes: Value) -> Prepared {
        let project = project::load(&self.project(clip_lanes)).unwrap();
        Prepared::new(project.instruments.clip_lanes.as_ref().unwrap(), RATE)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn wav(
    path: &Path,
    rate: u32,
    frames: u32,
    encoding: WavEncoding,
    sample: impl Fn(u32) -> [f32; 2],
) {
    let file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)
        .unwrap();
    let mut writer = StereoWav::new(BufWriter::new(file), encoding, rate, frames).unwrap();
    for frame in 0..frames {
        writer.write_frame(sample(frame)).unwrap();
    }
    writer.finish().unwrap();
}

fn trigger(bpm: f64) -> CvFrame {
    CvFrame {
        bpm,
        run_v: 10.0,
        note_on_mask: 1,
        ..Default::default()
    }
}

#[test]
fn clip_loop_has_no_bar_drift_or_seam_click() {
    let fixture = Fixture::new("loop");
    let bpm = 147.0;
    let period = f64::from(RATE) * 240.0 / bpm;
    let slope = 0.4 / period;
    wav(
        &fixture.0.join("loop.wav"),
        RATE,
        period.round() as u32,
        WavEncoding::Float32,
        |frame| {
            let level = (0.1 + f64::from(frame) * slope) as f32;
            [level, -level * 0.5]
        },
    );
    let bank = fixture.prepare(json!({
        "lanes": [{ "lane": 0, "clips": [{ "path": "loop.wav", "loop_bars": 1 }] }]
    }));
    let mut cv = trigger(bpm);
    let mut player = Player::default();
    let mut previous = 0.0;
    let mut max_seam = 0.0_f32;
    let mut max_phase_error = 0.0_f64;
    let mut cycle = 1;
    let mut boundary = period.ceil() as usize;
    let cycles = 32;
    for frame in 0..=(period * f64::from(cycles)).ceil() as usize + 512 {
        let level = player.step(&bank, &cv, false).stereo[0][0];
        if frame == boundary {
            max_seam = max_seam.max((level - previous).abs());
        }
        if frame == boundary + 512 {
            let expected_position = frame as f64 - period * f64::from(cycle);
            let measured_position = (f64::from(level) - 0.1) / slope;
            max_phase_error = max_phase_error.max((measured_position - expected_position).abs());
            cycle += 1;
            boundary = (period * f64::from(cycle)).ceil() as usize;
        }
        cv.note_on_mask = 0;
        previous = level;
    }
    assert_eq!(cycle, cycles + 1);
    assert!(max_seam < 1e-6, "seam discontinuity {max_seam}");
    assert!(
        max_phase_error < 0.1,
        "loop phase error {max_phase_error} samples"
    );
    eprintln!("Clip loop: {cycles} wraps, {period:.9} frames/bar, max seam {max_seam:.9}, max phase error {max_phase_error:.6} frames");
}

fn long_segment(frame: u32) -> [f32; 2] {
    let time = f64::from(frame) / f64::from(RATE);
    [
        (0.35 * (TAU * 173.0 * time).sin() + 0.06 * (TAU * 0.19 * time).sin()) as f32,
        (0.25 * (TAU * 211.0 * time).cos() + 0.05 * (TAU * 0.11 * time).sin()) as f32,
    ]
}

fn generate_example_audio(parent: &Path) {
    let dir = parent.join("clip-lanes-audio");
    fs::create_dir(&dir).unwrap();
    let loop_frames = RATE * 32 / 5;
    for (name, cycles) in [("loop-a.wav", 385.0), ("loop-b.wav", 577.0)] {
        wav(
            &dir.join(name),
            RATE,
            loop_frames,
            WavEncoding::Pcm16,
            |frame| {
                let phase = TAU * f64::from(frame) / f64::from(loop_frames);
                let level = 0.14 * (cycles * phase).sin();
                [
                    (level + 0.07 * ((cycles + 28.0) * phase).sin()) as f32,
                    (level + 0.07 * ((cycles + 44.0) * phase).sin()) as f32,
                ]
            },
        );
    }
    wav(
        &dir.join("long-segment.wav"),
        RATE,
        RATE * 128,
        WavEncoding::Pcm16,
        long_segment,
    );
}

#[test]
fn clip_segment_enters_at_the_exact_bar_offset_in_stems() {
    let fixture = Fixture::new("segment");
    let path = fixture.0.join("example.leviathan.json");
    fs::write(&path, EXAMPLE).unwrap();
    generate_example_audio(&fixture.0);
    let mut project = project::load(&path).unwrap();
    // Export only through the segment's onset to measure the native lane stem.
    project.patterns[0].length = 17;
    let level = project.lane_mix.channels[1].0.level;
    let destination = fixture.0.join("stems");
    let job = ExportJob::start(
        project,
        false,
        ExportRequest {
            settings: ExportSettings {
                encoding: WavEncoding::Float32,
                stems: true,
                tail_seconds: 0.0,
                ..Default::default()
            },
            destination: destination.clone(),
        },
    )
    .unwrap();
    job.finish().unwrap();

    let stem = ClipWav::open(&destination.join("1-clip.wav"))
        .unwrap()
        .decode()
        .unwrap();
    let onset = stem.iter().position(|sample| *sample != [0.0; 2]).unwrap();
    let offset = RATE * 64 / 5;
    let scale = level * 0.45 * std::f32::consts::FRAC_1_SQRT_2;
    let expected = |frame| {
        long_segment(frame).map(|x| (x * 32_768.0).round() * (1.0 / 32_768.0) * 0.8 * scale)
    };
    assert_eq!(onset, (RATE * 32 / 5) as usize);
    for i in 0..4 {
        for (actual, expected) in stem[onset + i].into_iter().zip(expected(offset + i as u32)) {
            assert!(
                (actual - expected).abs() < 1e-6,
                "frame {i}: {actual} vs {expected}"
            );
        }
    }
    assert!(destination.join("0-clip.wav").is_file());
    eprintln!(
        "Clip segment: output onset {onset}, source offset {offset}, sample {:?}",
        stem[onset]
    );

    if let Some(path) = std::env::var_os("LEVIATHAN_CLIP_FIXTURE_DIR") {
        let path = PathBuf::from(path);
        let output = path.join("clip-lanes-audio");
        fs::create_dir(&output).unwrap();
        for name in ["loop-a.wav", "loop-b.wav", "long-segment.wav"] {
            fs::copy(
                fixture.0.join("clip-lanes-audio").join(name),
                output.join(name),
            )
            .unwrap();
        }
    }
}

#[test]
fn clip_overlap_and_choke_do_not_exceed_the_material_discontinuity() {
    let fixture = Fixture::new("choke");
    let wave = |frame: u32| (0.28 + 0.16 * (TAU * f64::from(frame) / 120.0).cos()) as f32;
    wav(
        &fixture.0.join("a.wav"),
        RATE,
        4_800,
        WavEncoding::Float32,
        |frame| [wave(frame); 2],
    );
    wav(
        &fixture.0.join("b.wav"),
        RATE,
        4_800,
        WavEncoding::Float32,
        |_| [0.13, -0.17],
    );
    let bank = fixture.prepare(json!({
        "lanes": [{ "lane": 0, "clips": [{ "path": "a.wav" }, { "path": "b.wav" }] }]
    }));
    let mut patterns = Vec::new();
    project::push_blank_pattern(&mut patterns);
    let pattern = &mut patterns[0];
    pattern.length = 4;
    pattern.rate = PlaybackRate::EightX;
    let mut fade = SoundLock {
        mask: 4,
        ..Default::default()
    };
    fade.values[2] = DECLICK_MS as f32;
    pattern.lanes[0][0] = NoteCell {
        active: true,
        midi: 0,
        gate_fraction: 1.0,
        ..Default::default()
    };
    pattern.lanes[0][1] = NoteCell {
        midi: 1,
        lock: fade,
        ..pattern.lanes[0][0]
    };
    pattern.lanes[0][2] = pattern.lanes[0][0];
    let mut song = SongPlayer::new(EngineConfig {
        bpm: 120.0,
        sample_rate: f64::from(RATE),
        ..Default::default()
    });
    song.evaluator.set_retrigger_held_notes(false);
    song.evaluator.set_note_event_lanes(1);
    song.evaluator.playing = true;
    let mut player = Player::default();
    let mut previous = [0.0_f32; 2];
    let mut max_step = 0.0_f32;
    let material_step = (1..4_800)
        .map(|frame| (wave(frame) - wave(frame - 1)).abs())
        .fold(0.0_f32, f32::max);
    let mut attacks = Vec::new();
    for frame in 0..1_900 {
        let (cv, _) = song.step_sample(&patterns);
        if cv.note_on_mask != 0 {
            attacks.push(frame);
        }
        let pair = player.step(&bank, &cv, false).stereo[0];
        if frame == 1_100 {
            assert!((pair[0] - wave(frame) - 0.13).abs() < 1e-6);
            assert!((pair[1] - wave(frame) + 0.17).abs() < 1e-6);
        }
        if frame == 750 || frame >= 1_500 {
            max_step = max_step.max(
                (pair[0] - previous[0])
                    .abs()
                    .max((pair[1] - previous[1]).abs()),
            );
        }
        previous = pair;
    }
    // Authored fade-in also runs when adding an unrelated overlapping clip.
    assert_eq!(attacks, [0, 750, 1_500]);
    assert_eq!(player.sounding()[0], [Some(0), Some(1), None, None]);
    assert!(
        max_step <= material_step + 1e-6,
        "{max_step} vs {material_step}"
    );
    eprintln!("Clip choke: trigger frames {attacks:?}, max step {max_step:.9}, material step {material_step:.9}");
}

#[test]
fn clip_resampling_preserves_length_and_pitch() {
    let fixture = Fixture::new("resample");
    wav(
        &fixture.0.join("tone.wav"),
        44_100,
        4_410,
        WavEncoding::Float32,
        |frame| {
            let phase = TAU * 1_000.0 * f64::from(frame) / 44_100.0;
            [0.4 * phase.sin() as f32, 0.3 * phase.cos() as f32]
        },
    );
    let bank = fixture.prepare(json!({
        "lanes": [{ "lane": 0, "clips": [{ "path": "tone.wav" }] }]
    }));
    let mut cv = trigger(120.0);
    cv.locks[0].mask = 8; // Disable the end fade to measure the last frame.
    let mut player = Player::default();
    let output: Vec<_> = (0..4_801)
        .map(|_| {
            let pair = player.step(&bank, &cv, false).stereo[0];
            cv.note_on_mask = 0;
            pair
        })
        .collect();
    assert_ne!(output[4_799], [0.0; 2]);
    assert_eq!(output[4_800], [0.0; 2]);
    let crossings: Vec<_> = (100..4_700)
        .filter_map(|frame| {
            let a = f64::from(output[frame - 1][0]);
            let b = f64::from(output[frame][0]);
            (a < 0.0 && b >= 0.0).then(|| (frame - 1) as f64 - a / (b - a))
        })
        .collect();
    let period = (crossings.last().unwrap() - crossings[0]) / (crossings.len() - 1) as f64;
    let pitch = f64::from(RATE) / period;
    assert!((pitch - 1_000.0).abs() < 0.01, "{pitch} Hz");
    eprintln!("Clip resampling: 4,410 input frames, 4,800 output frames, {pitch:.6} Hz");
}

#[test]
fn clip_memory_budget_fails_before_creating_a_render() {
    let fixture = Fixture::new("budget");
    for name in ["a.wav", "b.wav"] {
        wav(&fixture.0.join(name), RATE, 32, WavEncoding::Pcm16, |_| {
            [0.1, -0.1]
        });
    }
    let project = fixture.project(json!({
        "memory_budget_bytes": 511,
        "lanes": [{ "lane": 0, "clips": [{ "path": "a.wav" }, { "path": "b.wav" }] }]
    }));
    let out = fixture.0.join("out.wav");
    let error = crate::try_run_cli(vec![
        "--render-wav".into(),
        project.display().to_string(),
        out.display().to_string(),
    ])
    .unwrap_err();
    assert!(error.contains("Clip memory budget exceeded"), "{error}");
    assert!(
        error.contains("512 decoded bytes required (limit 511 bytes)"),
        "{error}"
    );
    assert!(!out.exists());
    eprintln!("Clip budget: {error}");
}

#[test]
fn heavy_rejects_clip_lanes_before_creating_a_bundle() {
    let fixture = Fixture::new("heavy");
    wav(
        &fixture.0.join("tone.wav"),
        RATE,
        32,
        WavEncoding::Pcm16,
        |_| [0.1, -0.1],
    );
    let path = fixture.project(json!({
        "lanes": [{ "lane": 0, "clips": [{ "path": "tone.wav" }] }]
    }));
    let project = project::load(&path).unwrap();
    let destination = fixture.0.join("heavy");
    let error = crate::heavy::export_heavy_bundle(
        &project,
        false,
        &crate::heavy::HeavyRequest {
            settings: Default::default(),
            destination: destination.clone(),
        },
    )
    .unwrap_err();
    assert!(error
        .to_string()
        .contains("Heavy export does not support clip lanes"));
    assert!(!destination.exists());
}
