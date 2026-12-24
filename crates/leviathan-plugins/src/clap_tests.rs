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
fn editor_curve_follows_playback_and_rewinds() {
    let (plugin, mut stage) = load(None);
    stage.add_curve(plugin.params()[0].id, vec![(0., 0.5), (1., 1.5)]).unwrap();
    for (beat, expected) in [(0., 0.5), (0.99, 0.5), (1., 1.5), (0., 0.5)] {
        for _ in 0..BLOCK * 4 {
            stage.push([1.; 2], Transport { beat, bpm: 120., playing: true });
        }
        assert_eq!(stage.output()[0], expected);
    }
    drop(stage);
}

#[test]
fn audio_arrives_after_bridge_and_reported_delay() {
    let (plugin, mut stage) = load(None);
    let out = run(&mut stage, BLOCK * 3);
    assert!(out[..BLOCK + 7].iter().all(|f| *f == [0.0; 2]));
    for (i, frame) in out[BLOCK + 7..].iter().enumerate() {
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
    assert_eq!(run(&mut stage, BLOCK * 2)[BLOCK + 7 + 10], [5.0, -5.0]);
    assert_eq!(plugin.value(0), Some(0.5));
    let state = plugin.save().unwrap().unwrap();
    assert!(plugin.stage_alive());
    drop(stage);
    assert!(!plugin.stage_alive());

    let (mut plugin, mut stage) = load(Some(&state));
    assert_eq!(plugin.value(0), Some(0.5));
    assert_eq!(run(&mut stage, BLOCK * 2)[BLOCK + 7 + 10], [5.0, -5.0]);
    drop(stage);
}

#[test]
fn save_before_next_block_preserves_last_value() {
    let (mut p, mut stage) = load(None);
    assert!(p.set(0, 0.75) && p.set(0, 0.5));
    let (state, edits) = p.snapshot().unwrap();
    let (mut restored, second) = crate::test_gain::with_edits(state.as_deref(), &edits);
    assert_eq!(restored.value(0), Some(0.5));
    drop(second);
    run(&mut stage, BLOCK);
    assert!(p.snapshot().unwrap().1.is_empty());
    drop(stage);
}

#[test]
fn seek_discards_partial_input_and_queued_output() {
    let (_plugin, mut stage) = load(None);
    run(&mut stage, BLOCK + 13);
    stage.reset();
    assert_eq!(run(&mut stage, BLOCK + 2)[..BLOCK], [[0.; 2]; BLOCK]);
    drop(stage);
}

#[test]
fn retire_burst_without_polling() {
    let mut owners = Vec::new();
    for _ in 0..100 {
        let (plugin, stage) = load(None);
        Box::new(stage).retire();
        assert!(plugin.stage_alive());
        owners.push(plugin);
    }
    assert!(owners.iter_mut().all(crate::Plugin::collect_retired));
}

#[test]
fn recorded_offsets_start_on_their_beat_then_restore_patch_cv() {
    let (mut plugin, mut stage) = load(None);
    assert!(plugin.modulate(Some((3, -0.25))));
    stage.set_motion(vec![(1., Some((3, 0.5, 0.))), (2., None)]).unwrap();
    for beat in [0., 1., 2.] {
        for _ in 0..BLOCK*32 {
            stage.push_with_cv([1.;2], Transport { beat, bpm:120., playing:true }, 10.);
        }
        if beat == 1. { assert!(stage.output()[0] > 1.4); }
        else { assert_eq!(stage.output()[0], 0.5); }
    }
    assert_eq!(plugin.value(0), Some(1.));
    drop(stage);
}

#[test]
fn signed_cv_preserves_base_value_and_sample_offsets() {
    let (mut plugin, mut stage) = load(None);
    assert!(plugin.modulate(Some((3, -0.25))));
    let mut frames = Vec::new();
    for i in 0..BLOCK * 3 {
        if i == BLOCK { assert!(plugin.modulate(None)); }
        frames.push(stage.output()[0]);
        stage.push_with_cv([1.; 2], Transport::default(), if i < 13 { 0. } else { 10. });
    }
    let at = plugin.latency() as usize;
    assert_eq!(frames[at + 12], 1.);
    assert_eq!(frames[at + 13], 0.5);
    assert_eq!(frames[at + BLOCK], 1.);
    assert_eq!(plugin.value(0), Some(1.));
    drop(stage);
}
