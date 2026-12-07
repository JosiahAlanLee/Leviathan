use super::*;
use leviathan_core::{
    ChainOverrides, EngineConfig, LaunchTarget, NoteCell, PatternChain, PlaybackRate, SongPlayer,
};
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
fn clip_loop_passes_match_the_first_and_wrap_on_the_song_clock() {
    let bpm = 147.0;
    let period = f64::from(RATE) * 240.0 / bpm;
    let full_frames = period.floor() as usize;
    for (source_rate, wraps) in [(RATE, 32), (96_000, 2)] {
        let fixture = Fixture::new(&format!("loop-{source_rate}"));
        let source_period = f64::from(source_rate) * 240.0 / bpm;
        wav(
            &fixture.0.join("loop.wav"),
            source_rate,
            source_period.round() as u32,
            WavEncoding::Float32,
            |frame| {
                let level = (0.1 + f64::from(frame) * 0.4 / source_period) as f32;
                [level, -level * 0.5]
            },
        );
        let bank = fixture.prepare(json!({
            "lanes": [{ "lane": 0, "clips": [{ "path": "loop.wav", "loop_bars": 1 }] }]
        }));
        let mut cv = trigger(bpm);
        cv.locks[0].mask = 4; // Measure loop playback without the one-time attack fade.
        let mut player = Player::default();
        let mut reference = Vec::with_capacity(full_frames);
        let mut previous = [0.0; 2];
        let mut wrap_step = 0.0_f32;
        for cycle in 0..=wraps {
            let start = (period * f64::from(cycle)).ceil() as usize;
            let end = (period * f64::from(cycle + 1)).ceil() as usize;
            // Include the last wrap, but only render a couple of its frames.
            let end = if cycle == wraps { start + 2 } else { end };
            for frame in start..end {
                cv.beat = frame as f64 * bpm / (60.0 * f64::from(RATE));
                let pair = player.step(&bank, &cv, false).stereo[0];
                let index = (frame - start).min(full_frames - 1);
                if cycle == 0 && frame - start < full_frames {
                    reference.push(pair);
                } else {
                    assert_eq!(
                        pair.map(f32::to_bits),
                        reference[index].map(f32::to_bits),
                        "{source_rate} Hz, pass {cycle}, frame {index}"
                    );
                }
                if cycle > 0 && frame == start {
                    wrap_step = wrap_step
                        .max((pair[0] - previous[0]).abs())
                        .max((pair[1] - previous[1]).abs());
                }
                previous = pair;
                cv.note_on_mask = 0;
            }
        }
        assert_eq!(wrap_step, 0.0);
        eprintln!("Clip loop: {source_rate} Hz source, {wraps} wraps, {period:.9} frames/bar, bit-identical passes, max seam {wrap_step:.9}");
    }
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
    let onset = (RATE * 32 / 5) as usize;
    let offset = RATE * 64 / 5;
    let scale = level * 0.45 * std::f32::consts::FRAC_1_SQRT_2;
    let fade_frames = ms_frames(DECLICK_MS, f64::from(RATE));
    let expected = |elapsed: usize| {
        let gain = fade_gain(elapsed as u64, fade_frames) * 0.8;
        long_segment(offset + elapsed as u32)
            .map(|x| (x * 32_768.0).round() * (1.0 / 32_768.0) * gain * scale)
    };
    let first_audible = stem.iter().position(|sample| *sample != [0.0; 2]).unwrap();
    assert_eq!(stem[onset], [0.0; 2]);
    assert_eq!(first_audible, onset + 1);
    for i in 0..fade_frames as usize + 4 {
        for (actual, expected) in stem[onset + i].into_iter().zip(expected(i)) {
            assert!(
                (actual - expected).abs() < 1e-6,
                "frame {i}: {actual} vs {expected}"
            );
        }
    }
    assert!(destination.join("0-clip.wav").is_file());
    eprintln!("Clip segment: output onset {onset}, source offset {offset}, default fade {fade_frames} frames, first audible frame {first_audible}");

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

fn active_clip_note() -> NoteCell {
    NoteCell {
        active: true,
        midi: 0,
        ..Default::default()
    }
}

fn quarter_patterns(count: usize, length: usize) -> Vec<Pattern> {
    let mut patterns = Vec::new();
    for _ in 0..count {
        project::push_blank_pattern(&mut patterns);
        let pattern = patterns.last_mut().unwrap();
        pattern.rate = PlaybackRate::Quarter;
        pattern.length = length;
    }
    patterns
}

fn chain_player(chain: PatternChain, patterns: &[Pattern], bank: &Prepared) -> SongPlayer {
    let mut song = SongPlayer::new(EngineConfig {
        bpm: 240.0,
        sample_rate: f64::from(RATE),
        ..Default::default()
    });
    song.evaluator.set_note_event_lanes(bank.mask());
    song.set_chain(chain);
    song.launch(LaunchTarget::Chain, patterns.len());
    song.evaluator.playing = true;
    song
}

#[test]
fn clip_loop_and_one_shot_continue_across_repeats_and_chain_steps() {
    let fixture = Fixture::new("continues");
    let ramp = |frame| [0.1 + frame as f32 / 1_000_000.0, -0.2];
    wav(
        &fixture.0.join("take.wav"),
        RATE,
        RATE * 6,
        WavEncoding::Float32,
        ramp,
    );
    let bank = fixture.prepare(json!({
        "lanes": [
            { "lane": 0, "clips": [{ "path": "take.wav", "loop_bars": 2 }] },
            { "lane": 1, "clips": [{ "path": "take.wav" }] }
        ]
    }));
    let mut patterns = quarter_patterns(2, 4);
    for lane in 0..2 {
        patterns[0].lanes[lane][0] = active_clip_note();
    }
    let mut chain = PatternChain::default();
    for pattern in [0, 0, 1, 0] {
        assert!(chain.push(pattern));
    }
    let mut song = chain_player(chain, &patterns, &bank);
    let mut player = Player::default();
    let mut starts = Vec::new();
    let mut seen = Vec::new();
    for frame in 0..=5 * RATE + 512 {
        let (cv, new_step) = song.step_sample(&patterns);
        let clips = player.step(&bank, &cv, false);
        if clips.attacks != 0 {
            starts.push((frame, clips.attacks));
        }
        if new_step {
            seen.push(song.status().chain_entry.unwrap());
        }
        if frame >= 512 && frame % RATE == 512 {
            assert_eq!(clips.stereo[0], ramp(frame % (2 * RATE)));
            assert_eq!(clips.stereo[1], ramp(frame));
        }
    }
    assert_eq!(seen, [0, 1, 2, 3, 0, 1]);
    assert_eq!(starts, [(0, 0b11)]);
    eprintln!("Clip continuation: one attack over chain entries {seen:?}, two-bar loop and six-bar source kept their positions");
}

#[test]
fn chain_mute_and_air_note_off_release_sounding_clips() {
    let fixture = Fixture::new("chain-mute");
    let signal = [0.3, -0.2];
    wav(
        &fixture.0.join("take.wav"),
        RATE,
        RATE * 2,
        WavEncoding::Float32,
        |_| signal,
    );
    let bank = fixture.prepare(json!({
        "lanes": [{ "lane": 0, "clips": [{ "path": "take.wav" }] }]
    }));
    let mut patterns = quarter_patterns(3, 1);
    patterns[0].lanes[0][0] = active_clip_note();
    patterns[2].lanes[0][0] = NoteCell {
        active: true,
        air: true,
        ..Default::default()
    };
    let mut chain = PatternChain::default();
    assert!(chain.push(0));
    assert!(chain.push_with_overrides(
        0,
        ChainOverrides {
            mute_mask: 1,
            ..Default::default()
        }
    ));
    for pattern in [1, 0, 2] {
        assert!(chain.push(pattern));
    }
    let mut song = chain_player(chain, &patterns, &bank);
    let mut player = Player::default();
    let beat = RATE / 4;
    let fade = ms_frames(DECLICK_MS, f64::from(RATE));
    for frame in 0..5 * beat {
        let (cv, _) = song.step_sample(&patterns);
        let clip = player.step(&bank, &cv, false);
        let sample = clip.stereo[0];
        if frame == beat || frame == 4 * beat {
            assert_eq!(sample, signal);
        }
        if frame == beat + fade / 2 || frame == 4 * beat + fade / 2 {
            assert!(sample[0] > 0.0 && sample[0] < signal[0]);
        }
        if (beat + fade - 1..3 * beat).contains(&frame) || frame >= 4 * beat + fade - 1 {
            assert_eq!(sample, [0.0; 2]);
        }
        if frame == 3 * beat + fade {
            assert_eq!(sample, signal);
        }
    }
    eprintln!(
        "Clip stop: chain mute at frame {beat}, AIR note-off at {}, {fade}-frame releases",
        4 * beat
    );
}

#[test]
fn clip_export_fades_the_last_frames_without_extending_the_file() {
    let fixture = Fixture::new("export-end");
    let signal = [0.25, -0.3];
    wav(
        &fixture.0.join("take.wav"),
        RATE,
        RATE,
        WavEncoding::Float32,
        |_| signal,
    );
    let path = fixture.project(json!({
        "lanes": [{ "lane": 0, "clips": [{ "path": "take.wav" }] }]
    }));
    let mut project = project::load(&path).unwrap();
    project.patterns[0].length = 1;
    project.patterns[0].rate = PlaybackRate::Quarter;
    project.patterns[0].lanes[0][0] = active_clip_note();
    let destination = fixture.0.join("stems");
    ExportJob::start(
        project,
        false,
        ExportRequest {
            settings: ExportSettings {
                encoding: WavEncoding::Float32,
                stems: true,
                tail_seconds: 0.01,
                ..Default::default()
            },
            destination: destination.clone(),
        },
    )
    .unwrap()
    .finish()
    .unwrap();

    let stem = ClipWav::open(&destination.join("0-clip.wav"))
        .unwrap()
        .decode()
        .unwrap();
    let master = ClipWav::open(&destination.join("master.wav"))
        .unwrap()
        .decode()
        .unwrap();
    let frames = (RATE / 2 + RATE / 100) as usize;
    let fade = ms_frames(DECLICK_MS, f64::from(RATE)) as usize;
    assert_eq!(stem.len(), frames);
    assert_eq!(master.len(), frames);
    let full = stem[frames - fade - 1][0];
    assert!(full > 0.0);
    for (i, pair) in stem[frames - fade..].iter().enumerate() {
        let expected = full * (fade - 1 - i) as f32 / (fade - 1) as f32;
        assert!((pair[0] - expected).abs() < 1e-7);
    }
    assert_eq!(stem[frames - 1], [0.0; 2]);
    assert_eq!(master[frames - 1], [0.0; 2]);
    eprintln!(
        "Clip export: {frames} frames including tail, last {fade} frames fade to exact silence"
    );
}

#[test]
fn clip_float_wav_preserves_peaks_above_full_scale() {
    let fixture = Fixture::new("float-peaks");
    let peak = [1.5, -2.0];
    wav(
        &fixture.0.join("take.wav"),
        RATE,
        1_024,
        WavEncoding::Float32,
        |_| peak,
    );
    let bank = fixture.prepare(json!({
        "lanes": [{ "lane": 0, "clips": [{ "path": "take.wav" }] }]
    }));
    let mut player = Player::default();
    let mut cv = trigger(120.0);
    cv.locks[0].mask = 2 | 4;
    cv.locks[0].values[1] = 0.5;
    assert_eq!(player.step(&bank, &cv, false).stereo[0], [0.75, -1.0]);
}

#[test]
fn clip_resampler_preserves_high_frequencies_and_rejects_aliases() {
    for source_rate in [96_000, 192_000, 384_000, 768_000] {
        let kernel = Kernel::new(source_rate, RATE);
        let source: Vec<_> = (0..source_rate / 50)
            .map(|frame| {
                let seconds = f64::from(frame) / f64::from(source_rate);
                [20_000.0, 28_000.0].map(|hz| (TAU * hz * seconds).sin() as f32)
            })
            .collect();
        let mut power = [0.0; 2];
        for frame in 240..720 {
            for (sum, sample) in power.iter_mut().zip(kernel.sample(&source, frame, false)) {
                *sum += f64::from(sample).powi(2);
            }
        }
        let [pass_db, stop_db] = power.map(|sum| 10.0 * (2.0 * sum / 480.0).log10());
        assert!(
            pass_db.abs() < 0.1,
            "{source_rate} Hz source: {pass_db} dB at 20 kHz"
        );
        assert!(
            stop_db < -80.0,
            "{source_rate} Hz source: {stop_db} dB at 28 kHz"
        );
        eprintln!("Clip resampler {source_rate} → {RATE} Hz: 20 kHz {pass_db:.4} dB, 28 kHz alias {stop_db:.2} dB");
    }
}
