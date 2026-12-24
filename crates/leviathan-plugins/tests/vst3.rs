// SPDX-License-Identifier: BSD-3-Clause
use leviathan_plugins::{describe, Plugin, Stage, Transport, Voice, BLOCK, VST3};
use std::path::PathBuf;

fn fixture() -> PathBuf {
    std::env::var_os("LEVIATHAN_VST3_TEST_PLUGIN")
        .expect("LEVIATHAN_VST3_TEST_PLUGIN must name the test bundle")
        .into()
}

fn class() -> leviathan_plugins::Info {
    let classes = describe(&fixture()).expect("describe the VST3 test effect");
    assert_eq!(classes.len(), 4);
    classes.into_iter().next().unwrap()
}

/// The same gain, behaving like shipping plug-ins that bend the rules.
fn awkward_class() -> leviathan_plugins::Info {
    let class = describe(&fixture()).expect("describe the VST3 test effects").remove(1);
    assert_eq!(class.name, "Leviathan Awkward Test Gain");
    class
}

/// Three blocks, so noise the effect leaves in an unused bus would be noticed.
fn settle(stage: &mut Stage) -> [f32; 2] {
    for _ in 0..BLOCK * 3 {
        stage.push([4.0, 4.0], Transport::default());
    }
    assert!(!stage.failed(), "the effect accepted every block");
    stage.output()
}

fn transport(beat: f64) -> Transport {
    Transport { bpm: 120.0, beat, playing: true }
}

fn retire(plugin: &mut Plugin, stage: Stage) {
    Box::new(stage).retire();
    assert!(plugin.collect_retired(), "owner reclaims the retired stage");
    assert!(!plugin.stage_alive());
}

#[test]
#[ignore = "requires the leviathan-vst3-test-gain binary"]
fn stereo_effect_has_one_block_delay_and_independent_channels() {
    let path = fixture();
    let class = class();
    assert_eq!(class.format, VST3);
    assert!(class.effect);
    assert_eq!(class.name, "Leviathan Stereo Test Gain");

    let (mut plugin, mut stage) = Plugin::load(&path, &class.id, None, 48_000, false)
        .expect("load the stereo VST3 effect");
    assert_eq!(plugin.latency(), BLOCK as u32);
    assert_eq!(stage.latency(), BLOCK as u32);
    assert_eq!(plugin.output_count(), 1);
    assert_eq!(plugin.params().len(), 1);
    assert_eq!(plugin.params()[0].name, "Gain");
    assert_eq!(plugin.params()[0].min, 0.0);
    assert_eq!(plugin.params()[0].max, 1.0);
    assert_eq!(plugin.params()[0].default, 0.5);
    assert!(plugin.params()[0].modulatable);

    // Read before writing each input frame, as Patch Studio does. The impulse
    // comes back exactly one host block later, with independent channel gains.
    for frame in 0..BLOCK {
        assert_eq!(stage.output(), [0.0; 2], "early output at frame {frame}");
        let input = if frame == 0 { [4.0, 4.0] } else { [0.0; 2] };
        stage.push(input, Transport::default());
    }
    assert_eq!(stage.output(), [2.0, 1.0]);
    stage.push([0.0; 2], Transport::default());
    assert_eq!(stage.output(), [0.0; 2]);
    assert!(!stage.failed());
    assert!(!plugin.failed());
    retire(&mut plugin, stage);
}

#[test]
#[ignore = "requires the leviathan-vst3-test-gain binary"]
fn parameter_edit_and_state_round_trip() {
    let path = fixture();
    let class = class();
    let (mut plugin, mut stage) = Plugin::load(&path, &class.id, None, 48_000, false).unwrap();
    let id = plugin.params()[0].id.get();
    assert_eq!(plugin.value(0), Some(0.5));
    assert_eq!(plugin.value_text(0, 0.5).as_deref(), Some("0.500"));
    assert!(plugin.set(0, 0.75));
    assert_eq!(plugin.value(0), Some(0.75));
    for _ in 0..BLOCK {
        stage.push([4.0, 4.0], Transport::default());
    }
    assert_eq!(stage.output(), [3.0, 1.5]);
    let (state, edits) = plugin.snapshot().expect("save VST3 state");
    assert!(state.is_some());
    assert!(edits.is_empty(), "applied edits are represented by state");
    retire(&mut plugin, stage);
    drop(plugin);

    let (mut restored, mut stage) = Plugin::load_with_edits(
        &path, &class.id, state.as_deref(), &edits, 48_000, false,
    ).expect("restore VST3 state");
    assert_eq!(restored.value(0), Some(0.75));
    for _ in 0..BLOCK {
        stage.push([4.0, 4.0], Transport::default());
    }
    assert_eq!(stage.output(), [3.0, 1.5]);
    retire(&mut restored, stage);

    let (mut edited, mut stage) = Plugin::load_with_edits(
        &path, &class.id, None, &[(id, 0.25)], 48_000, false,
    ).expect("restore a VST3 edit without state");
    assert_eq!(edited.value(0), Some(0.25));
    for _ in 0..BLOCK {
        stage.push([4.0, 4.0], Transport::default());
    }
    assert_eq!(stage.output(), [1.0, 0.5]);
    retire(&mut edited, stage);
}

#[test]
#[ignore = "requires the leviathan-vst3-test-gain binary"]
fn automation_uses_sample_offsets_within_a_block() {
    let path = fixture();
    let class = class();
    let (mut plugin, mut stage) = Plugin::load(&path, &class.id, None, 48_000, false).unwrap();
    let id = plugin.params()[0].id;
    // At 120 BPM and 48 kHz, one beat is 24,000 frames. Prime the bridge
    // before the automated block so its output can be read directly afterward.
    for _ in 0..BLOCK {
        stage.push([0.0; 2], transport(0.0));
    }
    stage.add_curve(id, vec![
        (1.0, 0.5),
        (1.0 + 8.0 / 24_000.0, 1.0),
        (1.0 + 16.0 / 24_000.0, 0.0),
    ]).unwrap();
    for frame in 0..BLOCK {
        stage.push([4.0, 4.0], transport(1.0 + frame as f64 / 24_000.0));
    }
    for frame in 0..BLOCK {
        let expected = match frame {
            0..=7 => [2.0, 1.0],
            8..=15 => [4.0, 2.0],
            _ => [0.0, 0.0],
        };
        assert_eq!(stage.output(), expected, "automated frame {frame}");
        stage.push([0.0; 2], transport(2.0 + frame as f64 / 24_000.0));
    }
    assert!(!stage.failed());
    retire(&mut plugin, stage);
}

#[test]
#[ignore = "requires the leviathan-vst3-test-gain binary"]
fn modulation_is_sample_accurate_and_restores_base() {
    let path = fixture();
    let class = class();
    let (mut plugin, mut stage) = Plugin::load(&path, &class.id, None, 48_000, false).unwrap();
    let id = plugin.params()[0].id.get();
    assert!(!plugin.modulate(Some((u32::MAX, 0.5))));
    assert!(plugin.modulate(Some((id, 0.5))));
    for frame in 0..BLOCK {
        let volts = match frame {
            8..=15 => 10.0,
            16..=23 => -10.0,
            _ => 0.0,
        };
        stage.push_with_cv([4.0, 4.0], transport(frame as f64 / 24_000.0), volts);
    }
    for frame in 0..BLOCK {
        let expected = match frame {
            8..=15 => [4.0, 2.0],
            16..=23 => [0.0, 0.0],
            _ => [2.0, 1.0],
        };
        assert_eq!(stage.output(), expected, "modulated frame {frame}");
        stage.push_with_cv([0.0; 2], transport(1.0 + frame as f64 / 24_000.0), 0.0);
    }
    assert_eq!(plugin.value(0), Some(0.5), "processing must not rewrite base state");

    assert!(plugin.modulate(None));
    for frame in 0..BLOCK {
        stage.push_with_cv([4.0, 4.0], transport(2.0 + frame as f64 / 24_000.0), 10.0);
    }
    for frame in 0..BLOCK {
        assert_eq!(stage.output(), [2.0, 1.0], "restored frame {frame}");
        stage.push([0.0; 2], transport(3.0 + frame as f64 / 24_000.0));
    }
    assert!(!stage.failed());
    retire(&mut plugin, stage);
}

#[test]
#[ignore = "requires the leviathan-vst3-test-gain binary"]
fn modulation_combines_with_automation_at_the_same_offsets() {
    let path = fixture();
    let class = class();
    let (mut plugin, mut stage) = Plugin::load(&path, &class.id, None, 48_000, false).unwrap();
    let id = plugin.params()[0].id;
    for _ in 0..BLOCK {
        stage.push([0.0; 2], transport(0.0));
    }
    stage.add_curve(id, vec![
        (1.0, 0.5),
        (1.0 + 8.0 / 24_000.0, 1.0),
        (1.0 + 16.0 / 24_000.0, 0.25),
    ]).unwrap();
    assert!(plugin.modulate(Some((id.get(), 0.25))));
    for frame in 0..BLOCK {
        stage.push_with_cv(
            [4.0, 4.0], transport(1.0 + frame as f64 / 24_000.0), 10.0,
        );
    }
    for frame in 0..BLOCK {
        let expected = match frame {
            0..=7 => [3.0, 1.5],
            8..=15 => [4.0, 2.0],
            _ => [2.0, 1.0],
        };
        assert_eq!(stage.output(), expected, "combined frame {frame}");
        stage.push_with_cv([0.0; 2], transport(2.0 + frame as f64 / 24_000.0), 10.0);
    }

    assert!(plugin.modulate(None));
    for frame in 0..BLOCK {
        stage.push_with_cv([4.0, 4.0], transport(3.0 + frame as f64 / 24_000.0), 10.0);
    }
    for frame in 0..BLOCK {
        assert_eq!(stage.output(), [1.0, 0.5], "automation base frame {frame}");
        stage.push([0.0; 2], transport(4.0 + frame as f64 / 24_000.0));
    }
    assert!(!stage.failed());
    retire(&mut plugin, stage);
}

#[test]
#[ignore = "requires the leviathan-vst3-test-gain binary"]
fn audition_and_motion_use_normalized_routes() {
    let path = fixture();
    let class = class();
    let (mut plugin, mut stage) = Plugin::load(&path, &class.id, None, 48_000, false).unwrap();
    let id = plugin.params()[0].id.get();
    assert!(!plugin.audition(Some((id, 0.25, f32::NAN))));
    assert!(plugin.audition(Some((id, 0.25, 0.0))));
    for frame in 0..BLOCK * 40 {
        stage.push([4.0, 4.0], transport(frame as f64 / 24_000.0));
    }
    let output = stage.output();
    assert!((output[0] - 3.0).abs() < 0.02, "audition output {output:?}");
    assert!((output[1] - output[0] * 0.5).abs() < 1e-6);

    assert!(plugin.audition(None));
    for _ in 0..BLOCK {
        stage.push([4.0, 4.0], Transport::default());
    }
    assert_eq!(stage.output(), [2.0, 1.0]);

    assert!(stage.set_motion(vec![(1.0, None), (0.0, None)]).is_err());
    stage.set_motion(vec![(0.0, Some((id, 0.25, 0.0)))]).unwrap();
    for frame in 0..BLOCK * 40 {
        stage.push([4.0, 4.0], transport(frame as f64 / 24_000.0));
    }
    let output = stage.output();
    assert!((output[0] - 3.0).abs() < 0.02, "motion output {output:?}");
    stage.set_motion(vec![(0.0, None)]).unwrap();
    for _ in 0..BLOCK {
        stage.push([4.0, 4.0], Transport::default());
    }
    assert_eq!(stage.output(), [2.0, 1.0]);
    assert!(!stage.failed());
    retire(&mut plugin, stage);
}

#[test]
#[ignore = "requires the leviathan-vst3-test-gain binary"]
fn malformed_saved_state_is_an_error() {
    let path = fixture();
    let class = class();
    let result = Plugin::load(&path, &class.id, Some(&[1, 2, 3]), 48_000, false);
    assert!(result.is_err());
}

#[test]
#[ignore = "requires the leviathan-vst3-test-gain binary"]
fn extra_buses_and_refused_optional_calls_still_play() {
    let path = fixture();
    let class = awkward_class();
    let (mut plugin, mut stage) = Plugin::load(&path, &class.id, None, 48_000, false)
        .expect("load an effect with a sidechain and an extra output");
    assert_eq!(plugin.output_count(), 1, "extra outputs are not routed");
    assert_eq!(plugin.params()[0].default, 1.0, "an out-of-range default is clamped");
    assert!(!plugin.wants_restart(), "requests made while loading are already satisfied");
    assert_eq!(settle(&mut stage), [2.0, 1.0]);
    retire(&mut plugin, stage);
}

#[test]
#[ignore = "requires the leviathan-vst3-test-gain binary"]
fn controller_without_its_own_state_shows_the_restored_value() {
    let path = fixture();
    let class = awkward_class();
    let (mut plugin, mut stage) = Plugin::load(&path, &class.id, None, 48_000, false).unwrap();
    assert!(plugin.set(0, 0.75));
    assert_eq!(settle(&mut stage), [3.0, 1.5]);
    let (state, edits) = plugin.snapshot().unwrap();
    assert!(edits.is_empty());
    retire(&mut plugin, stage);
    drop(plugin);

    let (mut restored, mut stage) = Plugin::load_with_edits(
        &path, &class.id, state.as_deref(), &edits, 48_000, false,
    ).unwrap();
    assert_eq!(restored.value(0), Some(0.75), "the knob matches the sound");
    assert_eq!(settle(&mut stage), [3.0, 1.5]);
    retire(&mut restored, stage);
}

#[test]
#[ignore = "requires the leviathan-vst3-test-gain binary"]
fn saved_edits_reach_the_processor_and_survive_a_second_save() {
    let path = fixture();
    let class = awkward_class();
    let id = Plugin::load(&path, &class.id, None, 48_000, false).unwrap().0.params()[0].id.get();
    let load = |edits: &[(u32, f64)]| {
        Plugin::load_with_edits(&path, &class.id, None, edits, 48_000, false).unwrap()
    };
    // Saved again before any audio runs, the edit must still be listed.
    let (mut plugin, stage) = load(&[(id, 0.25)]);
    let (_, edits) = plugin.snapshot().unwrap();
    assert_eq!(edits, [(id, 0.25)]);
    retire(&mut plugin, stage);
    drop(plugin);

    let (mut plugin, mut stage) = load(&edits);
    assert_eq!(plugin.value(0), Some(0.25));
    assert_eq!(settle(&mut stage), [1.0, 0.5]);
    let (_, edits) = plugin.snapshot().unwrap();
    assert!(edits.is_empty(), "played edits are part of the state");
    retire(&mut plugin, stage);
}

#[test]
#[ignore = "requires the leviathan-vst3-test-gain binary"]
fn an_instrument_without_audio_input_plays_notes_at_their_frame() {
    let path = fixture();
    let class = describe(&path).unwrap().remove(2);
    assert_eq!((class.name.as_str(), class.effect, class.instrument), ("Leviathan Test Synth", false, true));
    let (mut plugin, mut stage) = Plugin::load(&path, &class.id, None, 48_000, false).unwrap();
    assert!(plugin.takes_notes() && stage.takes_notes());
    let on = |pitch_v| Voice { pitch_v, gate: true, velocity_v: 5.0, retrigger: false };
    let mut out = Vec::new();
    for i in 0..BLOCK * 4 {
        out.push(stage.output());
        // Two voices share middle C; the first lets go sooner, then moves on.
        stage.play(1, match i { 10..50 => on(0.0), 100..130 => on(1.0), _ => Voice::default() });
        stage.play(3, if (20..90).contains(&i) { on(0.0) } else { Voice::default() });
        stage.push([4.0; 2], Transport::default());
    }
    for (i, frame) in out[BLOCK..].iter().enumerate() {
        let (voices, key) = match i { 20..50 => (2.0, 60.0), 10..90 => (1.0, 60.0), 100..130 => (1.0, 72.0), _ => (0.0, 0.0) };
        assert_eq!(*frame, [voices * key / 128.0, voices * 0.5], "frame {i}");
    }
    // A seek in the middle of a block still lets go of the held key.
    for _ in 0..BLOCK + 7 {
        stage.play(0, on(0.0));
        stage.push([0.0; 2], Transport::default());
    }
    assert!(stage.output()[0] > 0.0);
    stage.reset();
    assert_eq!(settle(&mut stage), [0.0; 2]);
    retire(&mut plugin, stage);

    let (plugin, stage) = Plugin::load(&path, &describe(&path).unwrap()[0].id, None, 48_000, false).unwrap();
    assert!(!plugin.takes_notes(), "a plain effect has no note input");
    drop(stage);
}

#[test]
#[ignore = "requires the leviathan-vst3-test-gain binary"]
fn a_mono_effect_hears_both_channels_and_plays_on_both() {
    let path = fixture();
    let class = describe(&path).unwrap().remove(3);
    assert_eq!(class.name, "Leviathan Mono Test Gain");
    let (mut plugin, mut stage) = Plugin::load(&path, &class.id, None, 48_000, false).unwrap();
    for _ in 0..BLOCK * 2 { stage.push([4.0, 2.0], Transport::default()); }
    assert_eq!(stage.output(), [1.5, 1.5]);
    assert!(!stage.failed());
    retire(&mut plugin, stage);
}
