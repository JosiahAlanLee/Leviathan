// SPDX-License-Identifier: BSD-3-Clause
use leviathan_plugins::{describe, Plugin, Transport, BLOCK, VST3};
use std::path::PathBuf;

fn fixture() -> PathBuf {
    std::env::var_os("LEVIATHAN_VST3_TEST_PLUGIN")
        .expect("LEVIATHAN_VST3_TEST_PLUGIN must name the test bundle")
        .into()
}

#[test]
#[ignore = "requires the leviathan-vst3-test-gain binary"]
fn stereo_effect_has_one_block_delay_and_independent_channels() {
    let path = fixture();
    let classes = describe(&path).expect("describe the VST3 test effect");
    assert_eq!(classes.len(), 1);
    let class = &classes[0];
    assert_eq!(class.format, VST3);
    assert!(class.effect);
    assert_eq!(class.name, "Leviathan Stereo Test Gain");

    let (mut plugin, mut stage) = Plugin::load(&path, &class.id, None, 48_000, false)
        .expect("load the stereo VST3 effect");
    assert_eq!(plugin.latency(), BLOCK as u32);
    assert_eq!(stage.latency(), BLOCK as u32);
    assert_eq!(plugin.output_count(), 1);
    assert!(plugin.params().is_empty());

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

    Box::new(stage).retire();
    assert!(plugin.collect_retired(), "owner reclaims the retired stage");
    assert!(!plugin.stage_alive());
}

#[test]
#[ignore = "requires the leviathan-vst3-test-gain binary"]
fn unsupported_saved_state_is_an_error() {
    let path = fixture();
    let classes = describe(&path).expect("describe the VST3 test effect");
    let result = Plugin::load(&path, &classes[0].id, Some(&[1, 2, 3]), 48_000, false);
    assert!(result.is_err());
}
