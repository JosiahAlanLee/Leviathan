// SPDX-License-Identifier: BSD-3-Clause
use crate::test_gain::load_test_gain as load;
use crate::{Stage, Transport, BLOCK};

/// Feed a ramp; return what came out.
fn run(stage: &mut Stage, frames: usize) -> Vec<[f32; 2]> {
    (0..frames).map(|i| {
        let out = stage.output();
        stage.push([i as f32, -(i as f32)], Transport { bpm: 120.0, beat: 0.0, playing: true });
        out
    }).collect()
}

#[test]
fn audio_arrives_exactly_one_block_late_and_in_order() {
    let (plugin, mut stage) = load(None);
    let out = run(&mut stage, BLOCK * 3);
    assert!(out[..BLOCK].iter().all(|f| *f == [0.0; 2]));
    for (i, frame) in out[BLOCK..].iter().enumerate() {
        assert_eq!(*frame, [i as f32, -(i as f32)]);
    }
    assert_eq!(plugin.latency(), BLOCK as u32 + 7);
    assert!(!plugin.failed());
    drop(stage);
}

#[test]
fn parameters_reach_the_audio_and_state_restores_them() {
    let (mut plugin, mut stage) = load(None);
    assert_eq!((plugin.params().len(), plugin.params()[0].name.as_str()), (1, "Gain"));
    assert_eq!(plugin.value_text(0, 0.5).as_deref(), Some("0.5x"));
    assert!(plugin.set(0, 0.5));
    assert_eq!(run(&mut stage, BLOCK * 2)[BLOCK + 10], [5.0, -5.0]);
    assert_eq!(plugin.value(0), Some(0.5));
    let state = plugin.save().unwrap().unwrap();
    assert!(plugin.stage_alive());
    drop(stage);
    assert!(!plugin.stage_alive());

    let (mut plugin, mut stage) = load(Some(&state));
    assert_eq!(plugin.value(0), Some(0.5));
    assert_eq!(run(&mut stage, BLOCK * 2)[BLOCK + 10], [5.0, -5.0]);
    drop(stage);
}
