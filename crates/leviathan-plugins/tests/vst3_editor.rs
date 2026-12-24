// SPDX-License-Identifier: BSD-3-Clause
//! Needs an X display. CI provides a virtual one.
#![cfg(target_os = "linux")]
use leviathan_plugins::{describe, Plugin, Transport, BLOCK};
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[test]
#[ignore = "requires the leviathan-vst3-test-gain binary and an X display"]
fn an_editor_runs_on_the_host_loop_and_its_knob_reaches_the_audio() {
    let path = PathBuf::from(std::env::var_os("LEVIATHAN_VST3_TEST_PLUGIN").expect("path of the test effect"));
    let class = describe(&path).unwrap().remove(1);
    let (mut plugin, mut stage) = Plugin::load(&path, &class.id, None, 48_000, false).unwrap();
    assert!(plugin.has_editor());
    for opening in 0..2 {
        assert!(plugin.set(0, 0.75));
        plugin.open_editor("Test editor").expect("open the editor");
        assert!(plugin.editor_open());
        // The effect edits its own knob only after a timer and a resize worked.
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut dirty = false;
        while plugin.value(0) != Some(0.25) {
            assert!(Instant::now() < deadline, "the editor never moved its knob");
            std::thread::sleep(Duration::from_millis(2));
            dirty |= plugin.idle();
        }
        assert!(dirty, "opening {opening} reported the change");
        // One UI tick delivered a whole gesture from a drawing thread.
        // Process without any further UI ticks, including a final output block.
        for block in 0..4 {
            let beat = 2.25 + block as f64 / 128.;
            for _ in 0..BLOCK {
                stage.push([4.0, 4.0], Transport { beat, playing: true, bpm: 120. });
            }
        }
        let id = plugin.params()[0].id.get();
        for (i, value) in [0.625, 0.5, 0.25].into_iter().enumerate() {
            assert_eq!(plugin.editor_change(), Some((2.25 + i as f64 / 128., id, value)));
        }
        assert_eq!(plugin.editor_change(), None, "host writes must not echo");
        assert_eq!(stage.output(), [1.0, 0.5], "the audio follows the editor");
        assert!(plugin.snapshot().unwrap().1.is_empty());
        plugin.close_editor();
        assert!(!plugin.editor_open());
    }
    // Dropping the plugin with its window still open must be safe too.
    plugin.open_editor("Test editor").unwrap();
    Box::new(stage).retire();
    assert!(plugin.collect_retired());
}
