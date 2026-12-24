// SPDX-License-Identifier: BSD-3-Clause
use leviathan_plugins::{describe, Plugin, Stage, Transport, BLOCK, VST3};
use std::path::PathBuf;

fn fixture() -> PathBuf {
    std::env::var_os("LEVIATHAN_VST3_TEST_PLUGIN")
        .expect("LEVIATHAN_VST3_TEST_PLUGIN must name the test bundle")
        .into()
}

fn class() -> leviathan_plugins::Info {
    let classes = describe(&fixture()).expect("describe the VST3 test effect");
    assert_eq!(classes.len(), 2);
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
    assert!(!plugin.params()[0].modulatable);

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
