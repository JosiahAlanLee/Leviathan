// SPDX-License-Identifier: BSD-3-Clause
use super::*;
use crate::wav::StereoWavReader;
use std::f64::consts::TAU;
use std::fs::{self, File};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

const RATE: u32 = 48_000;

fn prepare(spec: &Spec, input: &[Frame]) -> Vec<Frame> {
    let mut frames = input.iter().copied();
    let mut result = Vec::with_capacity(input.len());
    prepare_frames(
        spec,
        RATE,
        input.len() as u32,
        &std::env::temp_dir().join("leviathan-test.wav"),
        || Ok(frames.next().unwrap()),
        |f| {
            result.push(f);
            Ok(())
        },
    )
    .unwrap();
    result
}

fn settings_for(spec: &Spec, frames: usize, encoding: WavEncoding) -> RenderSettings {
    RenderSettings {
        rate: RATE,
        frames: frames as u32,
        limiter: spec.limiter,
        encoding,
    }
}

#[test]
fn every_stage_disabled_is_bit_exact() {
    let spec = serde_json::from_str::<Spec>(include_str!("../../../../docs/mastering/bypass.json"))
        .unwrap();
    spec.validate().unwrap();
    let input = [
        [0.0, -0.0],
        [f32::from_bits(1), f32::from_bits(0x8000_0001)],
        [-1.5, 1.25],
        [0.6875, -0.03125],
    ];
    let prepared = prepare(&spec, &input);
    let mut source = prepared.into_iter();
    let mut result = Vec::new();
    settings_for(&spec, input.len(), WavEncoding::Float32)
        .render_frames(
            0.0,
            1.0,
            || Ok(source.next().unwrap()),
            |f| {
                result.push(f);
                Ok(())
            },
        )
        .unwrap();
    for (actual, expected) in result.iter().zip(input) {
        assert_eq!(actual.map(f32::to_bits), expected.map(f32::to_bits));
    }
    assert_eq!(result.len(), input.len());
}

#[test]
fn limiter_holds_true_peak_with_intersample_overs() {
    let spec = Spec {
        limiter: spec::Limiter {
            enabled: true,
            ceiling_dbtp: -1.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // A 12 kHz sine offset by 45 degrees peaks between the samples.
    let phase = [0.707_106_77, 0.707_106_77, -0.707_106_77, -0.707_106_77];
    let input: Vec<Frame> = (0..4_800)
        .map(|i| {
            let gain = if i < 600 { 0.2 } else { 1.15 };
            [gain * phase[i % 4], gain * phase[(i + 1) % 4] * 0.85]
        })
        .collect();
    let mut probe = meter(RATE);
    for frame in input.iter().copied() {
        probe.push(frame);
    }
    let before = levels(&mut probe);
    assert!(before.true_peak_dbtp > before.sample_peak_dbfs + 2.0);
    assert!(before.sample_peak_dbfs < spec.limiter.ceiling_dbtp);
    for encoding in [WavEncoding::Float32, WavEncoding::Pcm16, WavEncoding::Pcm24] {
        let mut source = input.iter().copied();
        let mut i = 0;
        let mut centre = [0.0; 4];
        let (after, _) = settings_for(&spec, input.len(), encoding)
            .render_frames(
                0.0,
                1.0,
                || Ok(source.next().unwrap()),
                |frame| {
                    if (2_000..2_004).contains(&i) {
                        centre[i - 2_000] = frame[0];
                    }
                    i += 1;
                    Ok(())
                },
            )
            .unwrap();
        let sine_crest = (centre[0] - centre[2]).hypot(centre[1] - centre[3]) / 2.0;
        println!("mastering limiter {encoding:?}: input {:.3} dBTP (sample {:.3} dBFS), output {:.3} dBTP, steady 12 kHz crest {:.3} dBFS",
            before.true_peak_dbtp, before.sample_peak_dbfs, after.true_peak_dbtp, amplitude_db(sine_crest));
        assert!(after.true_peak_dbtp <= spec.limiter.ceiling_dbtp);
        assert!(amplitude_db(sine_crest) <= spec.limiter.ceiling_dbtp);
    }
}

#[test]
fn heavy_nonlinearities_keep_9_khz_aliases_below_minus_60_dbc() {
    const FFT: usize = 16_384;
    const TONE: usize = 3_077;
    const WARMUP: usize = 2 * FFT;
    let input: Vec<_> = (0..WARMUP + FFT + 256)
        .map(|i| [0.95 * (TAU * ((TONE * i) % FFT) as f64 / FFT as f64).sin() as f32; 2])
        .collect();
    let configs = [
        (
            "saturator",
            Spec {
                saturation: spec::Saturation {
                    enabled: true,
                    drive_db: 24.0,
                    bias: 0.5,
                    mix: 1.0,
                },
                ..Default::default()
            },
        ),
        (
            "clipper",
            Spec {
                clipper: spec::Clipper {
                    enabled: true,
                    threshold_dbfs: -24.0,
                    softness: 0.0,
                },
                ..Default::default()
            },
        ),
    ];
    for (stage, spec) in configs {
        let output = prepare(&spec, &input);
        let mut re: Vec<_> = output[WARMUP..WARMUP + FFT].iter().map(|x| x[0]).collect();
        let mut im = vec![0.0; FFT];
        leviathan_dsp::seance::fft_radix2_in_place(&mut re, &mut im, FFT, false);
        let magnitude = |bin| {
            let magnitude = f32::hypot(re[bin], im[bin]);
            if bin == 0 || bin == FFT / 2 {
                magnitude * 0.5
            } else {
                magnitude
            }
        };
        let fundamental = magnitude(TONE);
        assert!(fundamental > 0.01 * FFT as f32);
        // The tone closes over the FFT window and its bin is coprime to the
        // window length. Its harmonics do not fold on top of each other at
        // the low orders that survive the shaper.
        let (bin, alias) = (0..=FFT / 2)
            .filter(|&bin| bin != TONE && bin != 2 * TONE)
            .map(|bin| (bin, magnitude(bin)))
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap();
        let dbc = 20.0 * (alias / fundamental).log10();
        println!(
            "mastering {stage} {:.2} Hz tone, worst alias {dbc:.2} dBc at {:.2} Hz",
            TONE as f64 * f64::from(RATE) / FFT as f64,
            bin as f64 * f64::from(RATE) / FFT as f64
        );
        assert!(dbc <= -60.0, "{stage}: {dbc:.2} dBc");
    }
}

#[test]
fn stereo_is_transparent_at_unity_and_reduces_bass_side_energy() {
    let spec = Spec {
        stereo: spec::Stereo {
            enabled: true,
            ..Default::default()
        },
        ..Default::default()
    };
    let input: Vec<_> = (0..24_000)
        .map(|i| {
            let sample = (TAU * 60.0 * i as f64 / f64::from(RATE)).sin() as f32;
            [sample * 0.8, -sample * 0.4]
        })
        .collect();
    assert_eq!(prepare(&spec, &input), input);
    let spec = Spec {
        stereo: spec::Stereo {
            bass_mono: true,
            ..spec.stereo
        },
        ..spec
    };
    let mono: Vec<_> = [30.0, 50.0, 120.0].into_iter()
        .flat_map(|hz| (0..4_800).map(move |i| {
            let sample = (TAU * hz * i as f64 / f64::from(RATE)).sin() as f32;
            [sample; 2]
        }))
        .collect();
    assert_eq!(prepare(&spec, &mono), mono);
    println!("mastering bass mono: 0 samples of mid delay at 30, 50 and 120 Hz");

    let output = prepare(&spec, &input);
    let side_energy = |frames: &[Frame]| {
        frames[4_800..]
            .iter()
            .map(|[l, r]| f64::from((l - r) * 0.5).powi(2))
            .sum::<f64>()
    };
    let change = 10.0 * (side_energy(&output) / side_energy(&input)).log10();
    println!("mastering bass mono: 60 Hz side energy {change:.2} dB at a 120 Hz crossover");
    assert!(change <= -30.0);
}

#[test]
fn target_lufs_hits_music_like_signal() {
    let spec: Spec = serde_json::from_str(
        r#"{
        "limiter": { "enabled": true, "ceiling_dbtp": -1 },
        "output": { "enabled": true, "target_lufs": -14 }
    }"#,
    )
    .unwrap();
    let target = spec.target_lufs().unwrap();
    let input: Vec<_> = (0..4 * RATE)
        .map(|i| {
            let t = f64::from(i) / f64::from(RATE);
            let decay = (-12.0 * (t * 2.1).fract()).exp();
            let low = (TAU * 63.0 * t).sin() * 0.23 * decay;
            let motion = 0.65 + 0.35 * (TAU * 0.9 * t).sin();
            let l =
                low + motion * (0.07 * (TAU * 198.0 * t).sin() + 0.055 * (TAU * 682.0 * t).sin());
            let r =
                low + motion * (0.07 * (TAU * 201.0 * t).sin() + 0.049 * (TAU * 719.0 * t).sin());
            [l as f32, r as f32]
        })
        .collect();
    let prepared = prepare(&spec, &input);
    let measure = |gain| {
        let mut iter = prepared.iter().copied();
        let settings = settings_for(&spec, input.len(), WavEncoding::Pcm16);
        settings
            .render_frames(gain, 1.0, || Ok(iter.next().unwrap()), |_| Ok(()))
            .map(|(levels, _)| levels)
    };
    let gain = target_gain(target, spec.limiter.ceiling_dbtp, measure).unwrap();
    let reading = measure(gain).unwrap();
    let achieved = reading.integrated_lufs.unwrap();
    println!("mastering loudness target {target:.2} LUFS, achieved {achieved:.3} LUFS, true peak {:.3} dBTP", reading.true_peak_dbtp);
    assert!((achieved - target).abs() <= 0.5);
}

pub(super) struct TestDir(PathBuf);

impl TestDir {
    pub(super) fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "leviathan-master-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    pub(super) fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn read_wav(path: &Path) -> (u32, Vec<Frame>, Levels) {
    let mut reader = StereoWavReader::open(path).unwrap();
    let mut probe = meter(reader.rate);
    let audio: Vec<_> = (0..reader.frames)
        .map(|_| {
            let frame = reader.read_frame().unwrap();
            probe.push(frame);
            frame
        })
        .collect();
    (reader.rate, audio, levels(&mut probe))
}

pub(super) fn write_input(path: &Path, rate: u32, stereo: impl Fn(f64) -> Frame) {
    let mut writer = StereoWav::new(
        std::io::BufWriter::new(File::create(path).unwrap()),
        WavEncoding::Float32,
        rate,
        rate,
    )
    .unwrap();
    for i in 0..rate {
        writer
            .write_frame(stereo(f64::from(i) / f64::from(rate)))
            .unwrap();
    }
    writer.finish().unwrap();
}

fn path_arg(path: &Path) -> String {
    path.to_str().unwrap().to_owned()
}

#[test]
fn validate_enables_present_stages_and_requires_a_limiter_for_targets() {
    let parse = |json| serde_json::from_str::<Spec>(json).unwrap();
    let spec = parse(
        r#"{
        "trim": {"gain_db": 3},
        "eq": {"low_shelf": {"hz": 90, "gain_db": 3}},
        "compressor": {}, "saturation": {}, "clipper": {}, "stereo": {},
        "limiter": {"ceiling_dbtp": -1}, "output": {"target_lufs": -14}
    }"#,
    );
    spec.validate().unwrap();
    assert!(spec.trim.enabled);
    assert!(spec.eq.settings()[0].bands[1].enabled);
    assert!(
        spec.compressor.enabled
            && spec.saturation.enabled
            && spec.clipper.enabled
            && spec.stereo.enabled
    );
    assert!(spec.limiter.enabled);
    assert_eq!(spec.target_lufs(), Some(-14.0));
    assert!(!parse("{}").limiter.enabled);
    let explicit =
        parse(r#"{"limiter": {"enabled": false}, "trim": {"enabled": false, "gain_db": 3}}"#);
    assert!(!explicit.limiter.enabled && !explicit.trim.enabled);
    for json in [
        r#"{"output": {"target_lufs": -14}}"#,
        r#"{"limiter": {"enabled": false}, "output": {"target_lufs": -14}}"#,
    ] {
        assert!(parse(json)
            .validate()
            .unwrap_err()
            .contains("requires an enabled limiter"));
    }
    assert!(parse(r#"{"saturation": {"drive_db": 25}}"#)
        .validate()
        .unwrap_err()
        .contains("drive_db"));
    assert!(parse(r#"{"eq": {"peak_4": {"q": 20}}}"#)
        .validate()
        .unwrap_err()
        .contains("EQ bands"));
    assert!(serde_json::from_str::<Spec>(r#"{"trim": {"gain": 3}}"#).is_err());
}

#[test]
fn target_search_retries_then_rejects_unreachable_or_unsafe_results() {
    let reading = |lufs, true_peak_dbtp, clipped| Levels {
        integrated_lufs: Some(lufs),
        true_peak_dbtp,
        clipped,
        sample_peak_dbfs: true_peak_dbtp,
        lra_lu: None,
        plr_db: Some(true_peak_dbtp - lufs),
    };
    let mut attempts = Vec::new();
    let hit = target_gain(-14.0, -1.0, |gain| {
        attempts.push(gain);
        Ok(reading(-20.0 + 0.8 * gain, -1.2, false))
    })
    .unwrap();
    assert!(attempts.len() > 2);
    assert!((hit - 7.5).abs() < 0.15);
    attempts.clear();
    let error = target_gain(-8.0, -1.0, |gain| {
        attempts.push(gain);
        Ok(reading(-30.0 + gain, -1.2, false))
    })
    .unwrap_err()
    .to_string();
    assert_eq!(attempts, [0.0, TARGET_GAIN_MAX_DB]);
    assert!(error.contains("-18.00 LUFS") && error.contains("+12 dB"));
    assert!(!target_hit(reading(-14.0, -1.2, true), -14.0, -1.0));
    assert!(!target_hit(reading(-14.0, -0.8, false), -14.0, -1.0));

    let mut gains = Vec::new();
    let verified = verified_limiter(-1.0, |gain| {
        gains.push(gain);
        Ok(Render {
            levels: reading(-14.0, -0.8 + amplitude_db(gain), gain == 1.0),
            limiter: None,
            file: None,
            safety_trim_db: 0.0,
        })
    })
    .unwrap();
    assert_eq!(gains, [1.0, db_gain(-0.5)]);
    assert_eq!(verified.safety_trim_db, -0.5);

    let dir = TestDir::new();
    let input = dir.path("quiet.wav");
    let spec = dir.path("target.json");
    let output = dir.path("unreachable.wav");
    write_input(&input, RATE, |t| {
        [(0.002 * (TAU * 520.0 * t).sin()) as f32; 2]
    });
    fs::write(&spec, r#"{"limiter": {}, "output": {"target_lufs": -8}}"#).unwrap();
    let err = run_cli(&[
        "--master".into(),
        path_arg(&input),
        "--master-spec".into(),
        path_arg(&spec),
        "--render-wav".into(),
        path_arg(&output),
    ])
    .unwrap_err();
    assert!(err.contains("Best achievable loudness") && !output.exists());
}

#[test]
fn matched_copy_uses_encoded_audio_and_checks_written_peaks_and_loudness_at_44100() {
    let dir = TestDir::new();
    let input = dir.path("input.wav");
    let output = dir.path("master.wav");
    let matched = dir.path("master.matched.wav");
    let spec = dir.path("master.json");
    let stats = dir.path("stats.json");
    write_input(&input, 44_100, |t| {
        let sample = (0.84 * (TAU * 815.0 * t).sin()) as f32;
        [sample, -sample]
    });
    fs::write(&spec, r#"{"trim": {"gain_db": 6}}"#).unwrap();
    let args = [
        "--master".into(),
        path_arg(&input),
        "--master-spec".into(),
        path_arg(&spec),
        "--render-wav".into(),
        path_arg(&output),
        "--match-loudness".into(),
        "--rate".into(),
        "44100".into(),
        "--stats-json".into(),
        path_arg(&stats),
    ];
    run_cli(&args).unwrap();
    let (rate, _, before) = read_wav(&input);
    let (master_rate, master, _) = read_wav(&output);
    let (matched_rate, comparison, after) = read_wav(&matched);
    assert_eq!((rate, master_rate, matched_rate), (44_100, 44_100, 44_100));
    assert_eq!(master.len(), 44_100);
    assert_eq!(comparison.len(), master.len());
    assert!(master.iter().any(|f| f[0] == -1.0));
    assert!(after.integrated_lufs.unwrap() <= before.integrated_lufs.unwrap());
    assert!(after.true_peak_dbtp <= before.true_peak_dbtp);
    println!("mastering matched 44.1 kHz: input {:.3} LUFS / {:.3} dBTP, matched {:.3} LUFS / {:.3} dBTP",
        before.integrated_lufs.unwrap(), before.true_peak_dbtp,
        after.integrated_lufs.unwrap(), after.true_peak_dbtp);
    let stats: serde_json::Value = serde_json::from_slice(&fs::read(stats).unwrap()).unwrap();
    assert_eq!(stats["output"]["clipped"], true);
    assert_eq!(stats["matched"]["clipped"], false);
    assert_eq!(
        stats["matched"]["true_peak_dbtp"].as_f64().unwrap() as f32,
        after.true_peak_dbtp
    );
    let gain = db_gain(stats["matched"]["gain_db"].as_f64().unwrap() as f32);
    let mut quantized_changes = 0;
    for (master_frame, matched_frame) in master.into_iter().zip(comparison) {
        for (master_sample, matched_sample) in master_frame.into_iter().zip(matched_frame) {
            let expected = master_sample * gain;
            assert!((matched_sample - expected).abs() <= 1.5 / 32_768.0);
            if matched_sample != encoded_frame(WavEncoding::Pcm16, [expected; 2])[0] {
                quantized_changes += 1;
            }
        }
    }
    assert!(quantized_changes > 0);

    let mut args = args;
    args[5] = path_arg(&dir.path("silent.wav"));
    fs::write(&spec, r#"{"stereo": {"width_pct": 0}}"#).unwrap();
    assert!(run_cli(&args)
        .unwrap_err()
        .contains("encoded master has no measurable integrated LUFS"));
    assert!(!dir.path("silent.wav").exists() && !dir.path("silent.matched.wav").exists());
}

#[test]
fn stereo_wav_reader_keeps_pcm_left_right_and_rejects_bad_inputs() {
    let dir = TestDir::new();
    let path = dir.path("pcm24.wav");
    // Two frames with different signs and magnitudes on each channel.
    let mut wave = Vec::new();
    wave.extend(b"RIFF");
    wave.extend(48_u32.to_le_bytes());
    wave.extend(b"WAVEfmt ");
    wave.extend(16_u32.to_le_bytes());
    wave.extend(1_u16.to_le_bytes());
    wave.extend(2_u16.to_le_bytes());
    wave.extend(44_100_u32.to_le_bytes());
    wave.extend((44_100_u32 * 6).to_le_bytes());
    wave.extend(6_u16.to_le_bytes());
    wave.extend(24_u16.to_le_bytes());
    wave.extend(b"data");
    wave.extend(12_u32.to_le_bytes());
    wave.extend([0, 0, 0x80, 0, 0, 0x40, 0, 0, 0x20, 0, 0, 0xC0]);
    fs::write(&path, &wave).unwrap();
    let mut reader = StereoWavReader::open(&path).unwrap();
    assert_eq!((reader.rate, reader.frames), (44_100, 2));
    assert_eq!(reader.read_frame().unwrap(), [-1.0, 0.5]);
    assert_eq!(reader.read_frame().unwrap(), [0.25, -0.5]);
    assert!(reader.read_frame().is_err());
    drop(reader);

    wave[22..24].copy_from_slice(&1_u16.to_le_bytes());
    fs::write(&path, &wave).unwrap();
    assert!(StereoWavReader::open(&path)
        .err()
        .unwrap()
        .contains("stereo"));
    wave[22..24].copy_from_slice(&2_u16.to_le_bytes());
    wave.pop();
    fs::write(&path, &wave).unwrap();
    assert!(StereoWavReader::open(&path)
        .err()
        .unwrap()
        .contains("truncated"));
}

#[test]
fn saturation_holds_small_signal_and_programme_loudness_across_drive() {
    let signal: Vec<_> = (0..RATE)
        .map(|i| {
            let t = f64::from(i) / f64::from(RATE);
            let pulse = 0.4 + 0.6 * (-8.0 * (t * 4.0).fract()).exp();
            let l = 0.62 * (TAU * 298.0 * t).sin() + 0.32 * (TAU * 1259.0 * t).sin();
            let r = 0.54 * (TAU * 439.0 * t).sin() + 0.21 * (TAU * 1861.0 * t).sin();
            [(l * pulse) as f32, (r * pulse) as f32]
        })
        .collect();
    let loudness = |frames: &[Frame]| {
        let mut probe = meter(RATE);
        for frame in frames {
            probe.push(*frame);
        }
        levels(&mut probe).integrated_lufs.unwrap()
    };
    for (label, signal) in [
        (
            "small signal",
            signal.iter().map(|f| f.map(|s| s * 0.01)).collect(),
        ),
        ("programme", signal),
    ] {
        let before = loudness(&signal);
        for drive_db in [0.0, 4.0, 12.0, 24.0] {
            let spec = Spec {
                saturation: spec::Saturation {
                    enabled: true,
                    drive_db,
                    bias: 0.65,
                    mix: 1.0,
                },
                ..Default::default()
            };
            let change = loudness(&prepare(&spec, &signal)) - before;
            println!("mastering saturation {label} at {drive_db:.0} dB drive: {change:+.3} LU");
            assert!(change.abs() <= 1.0);
        }
    }
}

#[test]
fn project_mastering_round_trips_and_stems_remain_pre_mastering() {
    let dir = TestDir::new();
    let json = include_str!("../../../../examples/first-session.leviathan.json");
    let mut fixture: serde_json::Value = serde_json::from_str(json).unwrap();
    fixture["patterns"][0]["length"] = 4.into();
    let plain = dir.path("plain.json");
    fs::write(&plain, serde_json::to_vec(&fixture).unwrap()).unwrap();
    let plain_project = crate::project::load(&plain).unwrap();
    let plain_saved: serde_json::Value =
        serde_json::from_slice(&crate::project::encode(plain_project).unwrap()).unwrap();
    assert!(plain_saved.get("mastering").is_none());

    fixture["mastering"] = serde_json::json!({ "trim": { "gain_db": -6 } });
    let project = crate::project::decode(&serde_json::to_vec(&fixture).unwrap()).unwrap();
    let mastered = dir.path("mastered.json");
    fs::write(&mastered, crate::project::encode(project).unwrap()).unwrap();
    let render = |project: &Path, output: &Path, stems| {
        let mut args = vec![
            "--render-wav".to_owned(),
            path_arg(project),
            path_arg(output),
            "--float32".to_owned(),
            "--tail".to_owned(),
            "0".to_owned(),
        ];
        if stems {
            args.push("--stems".to_owned());
        }
        assert!(crate::try_run_cli(args).unwrap());
    };
    let dry = dir.path("plain.wav");
    let wet = dir.path("mastered.wav");
    render(&plain, &dry, false);
    render(&mastered, &wet, false);
    let (_, dry_audio, _) = read_wav(&dry);
    let (_, wet_audio, _) = read_wav(&wet);
    assert!(dry_audio.iter().flatten().any(|s| s.abs() > 0.001));
    assert_eq!(dry_audio.len(), wet_audio.len());
    for (before, after) in dry_audio.into_iter().zip(wet_audio) {
        assert_eq!(after, before.map(|s| s * db_gain(-6.0)));
    }
    let stems_dry = dir.path("stems-plain");
    let stems_wet = dir.path("stems-mastering");
    render(&plain, &stems_dry, true);
    render(&mastered, &stems_wet, true);
    for item in fs::read_dir(&stems_dry).unwrap() {
        let item = item.unwrap();
        assert_eq!(
            fs::read(item.path()).unwrap(),
            fs::read(stems_wet.join(item.file_name())).unwrap()
        );
    }
}

#[test]
fn desktop_and_cli_mastering_are_byte_identical_with_the_same_spec() {
    check_master_parity("--float32", WavEncoding::Float32);
    check_master_parity("--pcm24", WavEncoding::Pcm24);
}

fn check_master_parity(flag: &str, encoding: WavEncoding) {
    let dir = TestDir::new();
    let input = dir.path("original.wav");
    write_input(&input, RATE, |t| {
        let l = 0.32 * (TAU * 151.0 * t).sin() + 0.11 * (TAU * 1409.0 * t).sin();
        let r = 0.24 * (TAU * 203.0 * t).sin() - 0.08 * (TAU * 1201.0 * t).sin();
        [l as f32, r as f32]
    });
    let spec_text = r#"{
        "trim": {"gain_db": -3},
        "eq": {"low_shelf": {"hz": 100, "gain_db": 1.5}},
        "compressor": {"threshold_dbfs": -20, "ratio": 2.5, "mix": 0.6},
        "stereo": {"width_pct": 110},
        "limiter": {"ceiling_dbtp": -1}
    }"#;
    let spec_path = dir.path("spec.json");
    fs::write(&spec_path, spec_text).unwrap();
    let spec: Spec = serde_json::from_str(spec_text).unwrap();

    let cli = dir.path("cli.wav");
    let gui = dir.path("gui.wav");
    let cli_stats = dir.path("cli-stats.json");
    let gui_stats = dir.path("gui-stats.json");
    run_cli(&[
        "--master".into(), path_arg(&input),
        "--master-spec".into(), path_arg(&spec_path),
        "--render-wav".into(), path_arg(&cli),
        flag.into(),
        "--match-loudness".into(),
        "--stats-json".into(), path_arg(&cli_stats),
    ]).unwrap();
    super::cli::render_gui(
        &input, &spec, Some(&spec_path), None, &gui, Some(&gui_stats), true, encoding,
    ).unwrap();
    assert_eq!(fs::read(&cli).unwrap(), fs::read(&gui).unwrap());
    assert_eq!(
        fs::read(cli.with_extension("matched.wav")).unwrap(),
        fs::read(gui.with_extension("matched.wav")).unwrap(),
    );
    let cli_report: serde_json::Value =
        serde_json::from_slice(&fs::read(cli_stats).unwrap()).unwrap();
    let gui_report: serde_json::Value =
        serde_json::from_slice(&fs::read(gui_stats).unwrap()).unwrap();
    assert_eq!(cli_report["encoding"], &flag[2..]);
    assert_eq!(cli_report, gui_report);
}

#[test]
fn stereo_mastering_preview_seeks_to_same_offset_for_both_channels() {
    let dir = TestDir::new();
    let path = dir.path("original.wav");
    write_input(&path, RATE, |t| {
        [(t * 0.4) as f32, -(t * 0.2) as f32]
    });
    let request = super::gui::preview(&path, 0.5).unwrap();
    assert_eq!(request.range.end, (RATE / 2) as usize);
    match &request.sample {
        crate::audition::Sample::Stereo(sample) => {
            assert_eq!(sample.rate, RATE);
            assert!((sample.frames[0][0] - 0.2).abs() < 1e-6);
            assert!((sample.frames[0][1] + 0.1).abs() < 1e-6);
        }
        _ => panic!("mastering preview must preserve decoded stereo"),
    }
}

#[test]
fn pcm24_delivery_round_trips_signed_samples_and_reports_rails() {
    let dir = TestDir::new();
    let path = dir.path("delivery.wav");
    let encoding = crate::cli_parity::parse_render_wav_encoding("--pcm24").unwrap();
    assert_eq!(encoding, WavEncoding::Pcm24);
    let mut writer = StereoWav::new(Vec::new(), encoding, RATE, 3).unwrap();
    let lsb = 1.0 / 8_388_608.0;
    let frames = [[-1.2, 1.2], [-lsb, lsb], [-0.5, 0.25]];
    for frame in frames {
        writer.write_frame(frame).unwrap();
    }
    let bytes = writer.finish().unwrap();
    assert_eq!(bytes.len(), 44 + 18);
    assert_eq!(&bytes[32..36], &[6, 0, 24, 0]);
    assert_eq!(&bytes[44..56], &[0, 0, 128, 255, 255, 127, 255, 255, 255, 1, 0, 0]);
    fs::write(&path, bytes).unwrap();
    let mut reader = StereoWavReader::open(&path).unwrap();
    for frame in frames {
        assert_eq!(reader.read_frame().unwrap(), encoded_frame(encoding, frame));
    }
    let stats = crate::cli_parity::compute_wav_stats(&path).unwrap();
    assert_eq!((stats.frames, stats.clipped_samples), (3, 2));
    assert_eq!(stats.dc_offset, (-0.25 - f64::from(lsb)) / 6.0);
}

#[test]
fn pcm24_master_dither_is_repeatable_and_bounded() {
    let mut first = Encoder::new(WavEncoding::Pcm24);
    let mut second = Encoder::new(WavEncoding::Pcm24);
    let mut changed = 0;
    for _ in 0..4096 {
        let frame = first.encode([0.0; 2]).unwrap();
        assert_eq!(frame, second.encode([0.0; 2]).unwrap());
        assert_eq!(frame, encoded_frame(WavEncoding::Pcm24, frame));
        for s in frame {
            assert!(s.abs() <= 1.0 / 8_388_608.0);
            changed += usize::from(s != 0.0);
        }
    }
    assert!((1700..2400).contains(&changed));
    assert!(!first.clipped);
    first.encode([1.1, -1.1]).unwrap();
    assert!(first.clipped);
}
