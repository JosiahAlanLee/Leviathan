use super::*;
use core::cell::RefCell;
use cz_env::{CzPreset, CzTonePatch};
use cz_lane::{Config, State};
use mn3209_chorus::ChorusPreset;

fn with_stack(f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(f)
        .unwrap()
        .join()
        .unwrap();
}
fn cz_rack(rate: f32, backend: usize) -> SynthRack {
    let mut rack = SynthRack::new(rate);
    rack.set_lane_patch(0, LanePatch::for_machine(MachineKind::CzPhaseDist));
    if backend > 0 {
        rack.set_cz_chip_lanes(1);
    }
    if backend > 1 {
        rack.set_cz_lane_tone(0, Some(CzTonePatch::preset(CzPreset::ElectricPiano8Stage)));
    }
    rack
}
fn cv_at(frame: usize) -> CvFrame {
    let mut cv = CvFrame::default();
    cv.gate_v[0] = if frame % 1024 < 768 { 10.0 } else { 0.0 };
    cv.velocity_v[0] = 7.5;
    cv.pitch_v[0] = if frame < 1024 { -1.0 } else { 0.5 };
    cv.retrigger_mask = u8::from(frame % 1024 == 384);
    cv
}
fn lane(rack: &mut SynthRack, cv: &CvFrame, inputs: &CaptureSamples<'_>) -> [f32; 2] {
    rack.render_session(cv, inputs, Some(CaptureTap::Lane(0))).1
}

#[test]
fn cz_extensions_disabled_keep_all_three_backends_bit_identical() {
    with_stack(|| {
        for rate in [44_100.0, 48_000.0, 96_000.0, 192_000.0] {
            for backend in 0..3 {
                let mut original = cz_rack(rate, backend);
                let mut hosted = cz_rack(rate, backend);
                let state = RefCell::new(State::new(rate));
                // Dormant authored settings must not change or advance sound.
                assert!(state.borrow_mut().set_config(
                    0,
                    Config {
                        tone_b: Some(CzTonePatch::preset(CzPreset::BrassEnsemble)),
                        chorus: ChorusPreset::NoisyVintageBbd.params(),
                        ..Default::default()
                    }
                ));
                let inputs = CaptureSamples {
                    cz5000: Some(&state),
                    ..Default::default()
                };
                for n in 0..2048 {
                    let cv = cv_at(n);
                    assert_eq!(
                        lane(&mut original, &cv, &CaptureSamples::default()).map(f32::to_bits),
                        lane(&mut hosted, &cv, &inputs).map(f32::to_bits),
                        "{rate} Hz backend {backend} sample {n}"
                    );
                }
            }
        }
        // Include the stereo return frame. Both routing masks fit existing padding.
        // Optional CZ state must remain outside the rack. The extended
        // sampler voice carries its lane-knob state (16 bytes per lane).
        #[cfg(target_pointer_width = "64")]
        assert_eq!(
            core::mem::size_of::<SynthRack>(),
            322_816
                + core::mem::size_of::<crate::muse::Rack>()
                + core::mem::size_of::<[[f32;8];NUM_LANES]>()
                // Inline 128-node scanned voice replaces the previous maximum PERC backend.
                + 1_704 * NUM_LANES
                // FOF exciter settings enlarge PercLaneMode by two words per lane.
                // The synthesis state still fits the existing PERC backend.
                + core::mem::size_of::<[[f32; 2]; NUM_LANES]>()
                + core::mem::size_of::<crate::buses::Mixer>()
                + core::mem::size_of::<[[f32; 2]; NUM_LANES]>()
                + core::mem::size_of::<[lane_dynamics::LaneDynamicsProcessor; NUM_LANES]>()
                + 2 * core::mem::size_of::<[f32; NUM_LANES]>(),
            "optional CZ state must add zero rack bytes"
        );
    });
}

#[test]
fn cz_extension_reset_and_topology_changes_rearm_authored_tone() {
    with_stack(|| {
        let rate = 48_000.0;
        let mut rack = cz_rack(rate, 2);
        let state = RefCell::new(State::new(rate));
        let config = Config {
            enabled: true,
            tone_mix: true,
            tone_b_mix: 0.0,
            chorus: ChorusPreset::CzSliderHalf.params(),
            ..Default::default()
        };
        state.borrow_mut().set_config(0, config);
        let inputs = CaptureSamples {
            cz5000: Some(&state),
            ..Default::default()
        };
        let mut cv = cv_at(0);
        cv.locks[0].mask = 1 << 2;
        cv.locks[0].values[2] = 0.98;
        for _ in 0..2048 {
            lane(&mut rack, &cv, &inputs);
        }
        // Disabling must restore sustained full-tone envelope targets now,
        // rather than waiting for an IRQ that a sustain may never generate.
        state.borrow_mut().set_config(
            0,
            Config {
                enabled: false,
                ..config
            },
        );
        let mut reference = cz_rack(rate, 2);
        for n in 0..2048 {
            assert_eq!(
                lane(&mut rack, &cv, &inputs),
                lane(&mut reference, &cv, &CaptureSamples::default()),
                "disable frame {n}"
            );
        }
        state.borrow_mut().set_config(0, config);
        for _ in 0..512 {
            lane(&mut rack, &cv, &inputs);
        }
        rack.reset_voices();
        let silence = CvFrame::default();
        for n in 0..512 {
            assert_eq!(
                lane(&mut rack, &silence, &inputs),
                [0.0; 2],
                "stale reset history {n}"
            );
        }
    });
}

#[test]
fn cz_layer_chorus_is_stereo_and_does_not_process_another_machine() {
    with_stack(|| {
        let mut rack = cz_rack(48_000.0, 1);
        let state = RefCell::new(State::new(48_000.0));
        state.borrow_mut().set_config(
            0,
            Config {
                enabled: true,
                tone_mix: true,
                tone_b_detune_cents: 13.0,
                chorus: ChorusPreset::WarmStringEnsemble.params(),
                ..Default::default()
            },
        );
        let inputs = CaptureSamples {
            cz5000: Some(&state),
            ..Default::default()
        };
        let mut stereo = 0.0;
        for n in 0..4096 {
            let pair = lane(&mut rack, &cv_at(n), &inputs);
            assert!(pair.iter().all(|v| v.is_finite()));
            stereo += (pair[0] - pair[1]).abs();
        }
        assert!(stereo > 0.01, "chorus must reach both lane tap channels");
        let patch = LanePatch::for_machine(MachineKind::AnalogDrum);
        rack.set_lane_patch(0, patch);
        let mut dry = SynthRack::new(48_000.0);
        dry.set_lane_patch(0, patch);
        dry.voices[0].rng = rack.voices[0].rng;
        for n in 0..1024 {
            assert_eq!(
                lane(&mut rack, &cv_at(n), &inputs),
                lane(&mut dry, &cv_at(n), &CaptureSamples::default())
            );
        }
    });
}

#[test]
fn cz_spill_policy_change_preserves_held_layer_and_chorus() {
    with_stack(|| {
        let mut reference = cz_rack(48_000.0, 2);
        let mut changed = cz_rack(48_000.0, 2);
        let a = RefCell::new(State::new(48_000.0));
        let b = RefCell::new(State::new(48_000.0));
        let tails = RefCell::new(ReleaseTails::default());
        let config = Config {
            enabled: true,
            tone_mix: true,
            tone_b_mix: 0.8,
            tone_b_detune_cents: 19.0,
            chorus: ChorusPreset::CzSliderHalf.params(),
            ..Default::default()
        };
        a.borrow_mut().set_config(0, config);
        b.borrow_mut().set_config(0, config);
        let ai = CaptureSamples {
            cz5000: Some(&a),
            ..Default::default()
        };
        let bi = CaptureSamples {
            cz5000: Some(&b),
            release_tails: Some(&tails),
            ..Default::default()
        };
        let cv = cv_at(0);
        for n in 0..4096 {
            if n == 1024 {
                changed.set_release_spillover(1);
            }
            if n == 2048 {
                changed.set_release_spillover(0);
            }
            assert_eq!(
                lane(&mut changed, &cv, &bi),
                lane(&mut reference, &cv, &ai),
                "policy frame {n}"
            );
        }
    });
}

#[test]
fn cz_editing_tone_b_restarts_the_held_layer_immediately() {
    with_stack(|| {
        let mut rack = cz_rack(48_000.0, 2);
        let state = RefCell::new(State::new(48_000.0));
        let mut config = Config {
            enabled: true,
            tone_mix: true,
            tone_b_mix: 1.0,
            tone_b: Some(CzTonePatch::preset(CzPreset::BrassEnsemble)),
            ..Default::default()
        };
        state.borrow_mut().set_config(0, config);
        let inputs = CaptureSamples {
            cz5000: Some(&state),
            ..Default::default()
        };
        let cv = cv_at(0);
        for _ in 0..1024 {
            lane(&mut rack, &cv, &inputs);
        }
        config.tone_b = Some(CzTonePatch::preset(CzPreset::ResoSweepBell));
        state.borrow_mut().set_config(0, config);
        let mut fresh = cz_rack(48_000.0, 2);
        let fresh_state = RefCell::new(State::new(48_000.0));
        fresh_state.borrow_mut().set_config(0, config);
        let fresh_inputs = CaptureSamples {
            cz5000: Some(&fresh_state),
            ..Default::default()
        };
        let mut energy = 0.0;
        for n in 0..1024 {
            let actual = lane(&mut rack, &cv, &inputs);
            assert_eq!(
                actual,
                lane(&mut fresh, &cv, &fresh_inputs),
                "B edit frame {n}"
            );
            energy += actual[0].abs();
        }
        assert!(energy > 0.1, "new B should not wait for another gate edge");
    });
}

fn node_graph(module: patchbay::PatchModule, audio: bool) -> patchbay::PatchGraph {
    use patchbay::*;
    let mut graph = PatchGraph {
        aux_gain: 1.0,
        node_count: 1,
        cable_count: if audio { 2 } else { 3 },
        ..Default::default()
    };
    graph.nodes[0].id = 77;
    graph.nodes[0].module = module;
    graph.cables[0] = PatchCable {
        source: if audio {
            PatchSource::LaneAudio(0)
        } else {
            PatchSource::LaneGate(0)
        },
        dest: PatchDest::NodeIn {
            node_id: 77,
            port: 0,
        },
    };
    graph.cables[1] = PatchCable {
        source: PatchSource::NodeOut {
            node_id: 77,
            port: 0,
        },
        dest: PatchDest::MasterAuxReturn,
    };
    if !audio {
        graph.cables[2] = PatchCable {
            source: PatchSource::LanePitch(0),
            dest: PatchDest::NodeIn {
                node_id: 77,
                port: 1,
            },
        };
    }
    assert!(graph.compile(), "{:?}", graph.compile_error);
    graph
}

#[test]
fn cz_patch_node_matches_direct_native_engine_and_tracker_retriggers() {
    with_stack(|| {
        use patchbay::*;
        let a = CzTonePatch::preset(CzPreset::BrassEnsemble);
        let b = CzTonePatch::preset(CzPreset::ResoSweepBell);
        let perf = cz5000::Cz5000PerfRegs {
            mode: cz5000::Cz5000PlayMode::ToneMix4Stack,
            chip_pan_spread: 0.8,
            ..Default::default()
        };
        let graph = node_graph(
            PatchModule::Cz5000 {
                tone_a: a,
                tone_b: b,
                perf,
            },
            false,
        );
        let mut state = PatchState::new(48_000.0);
        let mut direct = cz5000::Cz5000Synth::default();
        let mut rows: std::vec::Vec<_> = (0..MAX_SEANCE_SLOTS * 2)
            .map(|_| seance::SeanceRow::default())
            .collect();
        state.set_graph(graph, &mut rows).unwrap();
        let bank = SampleBank::new();
        let mut energy = 0.0;
        for n in 0..4096 {
            let cv = cv_at(n);
            let actual = state.step_frame(
                &cv,
                120.0,
                48_000.0,
                &mut [[0.0; 2]; NUM_LANES],
                [0.0; 2],
                &bank,
                None,
                &mut rows,
            );
            let expected = direct
                .step_patchbay_event(
                    &a,
                    &b,
                    &perf,
                    Some(cv.gate_v[0]),
                    Some(cv.pitch_v[0]),
                    None,
                    None,
                    None,
                    None,
                    48_000.0,
                    cv.retrigger_mask & 1 != 0,
                )
                .stereo;
            assert_eq!(actual, expected, "frame {n}");
            energy += actual[0].abs() + actual[1].abs();
        }
        assert!(energy > 1.0);
    });
}

#[test]
fn chorus_patch_node_keeps_stereo_and_resets_reused_owners() {
    with_stack(|| {
        use patchbay::*;
        let params = ChorusPreset::CzSliderHalf.params();
        let mut graph = node_graph(PatchModule::Mn3209Chorus { params }, true);
        let mut state = PatchState::new(48_000.0);
        let mut direct = mn3209_chorus::Mn3209Chorus::default();
        let mut rows: std::vec::Vec<_> = (0..MAX_SEANCE_SLOTS * 2)
            .map(|_| seance::SeanceRow::default())
            .collect();
        let bank = SampleBank::new();
        state.set_graph(graph, &mut rows).unwrap();
        for n in 0..1024 {
            let input = if n == 0 { [1.0, 0.0] } else { [0.0; 2] };
            let mut lanes = [[0.0; 2]; NUM_LANES];
            lanes[0] = input;
            let output = state.step_frame(
                &CvFrame::default(),
                120.0,
                48_000.0,
                &mut lanes,
                [0.0; 2],
                &bank,
                None,
                &mut rows,
            );
            assert_eq!(
                output,
                direct.step_pair(input, &params, 48_000.0).0,
                "frame {n}"
            );
            assert_eq!(
                output[1], 0.0,
                "width one must preserve independent channel sources"
            );
        }
        // Removed node IDs relinquish their pooled history; a new owner starts clean.
        graph.nodes[0].id = 78;
        graph.cables[0].dest = PatchDest::NodeIn {
            node_id: 78,
            port: 0,
        };
        graph.cables[1].source = PatchSource::NodeOut {
            node_id: 78,
            port: 0,
        };
        state.set_graph(graph, &mut rows).unwrap();
        for _ in 0..256 {
            assert_eq!(
                state.step_frame(
                    &CvFrame::default(),
                    120.0,
                    48_000.0,
                    &mut [[0.0; 2]; NUM_LANES],
                    [0.0; 2],
                    &bank,
                    None,
                    &mut rows
                ),
                [0.0; 2]
            );
        }
    });
}
