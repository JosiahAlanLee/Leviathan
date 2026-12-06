// SPDX-License-Identifier: BSD-3-Clause
use super::*;
use std::f64::consts::TAU;

const RATE: u32 = 48_000;

fn prepare(spec: &Spec, input: &[Frame]) -> Vec<Frame> {
    let mut frames = input.iter().copied();
    let mut result = Vec::with_capacity(input.len());
    prepare_frames(
        spec,
        RATE,
        input.len() as u32,
        &mut || Ok(frames.next().unwrap()),
        &mut |f| {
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
    for encoding in [WavEncoding::Float32, WavEncoding::Pcm16] {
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
                        centre[i - 2_000] = encoded_frame(encoding, frame)[0];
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
    let period: [Frame; 16] =
        std::array::from_fn(|i| [0.95 * (TAU * 3.0 * i as f64 / 16.0).sin() as f32; 2]);
    let input: Vec<_> = (0..24_576).map(|i| period[i % 16]).collect();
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
        let steady = &output[16_384..24_576 - 256];
        let energy = |bin: usize| {
            let mut sum = [0.0; 2];
            for (i, frame) in steady.iter().enumerate() {
                let angle = TAU * ((i * bin) % 16) as f64 / 16.0;
                let (s, c) = angle.sin_cos();
                sum[0] += f64::from(frame[0]) * c;
                sum[1] += f64::from(frame[0]) * s;
            }
            sum[0].hypot(sum[1])
        };
        let fundamental = energy(3);
        assert!(fundamental > 0.01 * steady.len() as f64);
        // DC and the in-band 18 kHz second harmonic are intentional.
        let aliases: Vec<_> = [1, 2, 4, 5, 7, 8]
            .map(|bin| (bin * 3_000, 20.0 * (energy(bin) / fundamental).log10()))
            .into();
        println!("mastering {stage} 9 kHz aliases (Hz, dBc): {aliases:?}");
        assert!(
            aliases.iter().all(|(_, dbc)| *dbc <= -60.0),
            "{stage}: {aliases:?}"
        );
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
    let gain = target_gain(target, measure).unwrap();
    let reading = measure(gain).unwrap();
    let achieved = reading.integrated_lufs.unwrap();
    println!("mastering loudness target {target:.2} LUFS, achieved {achieved:.3} LUFS, true peak {:.3} dBTP", reading.true_peak_dbtp);
    assert!((achieved - target).abs() <= 0.5);
}
