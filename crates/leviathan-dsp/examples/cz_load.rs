// SPDX-License-Identifier: BSD-3-Clause
//! Repeatable average-load probe for the optional CZ additions.
//! Run: cargo run --release -p leviathan-dsp --example cz_load
//! Every tracker scenario enables the rack's one-tail-per-lane spillover.
//! Initialization is excluded. This measures elapsed render throughput, not
//! callback deadlines, device latency or a hardware-independent performance gate.
use leviathan_core::{CvFrame, NUM_LANES};
use leviathan_dsp::{
    cz5000::{Cz5000PerfRegs, Cz5000PlayMode, Cz5000Synth},
    cz_env::{CzPreset, CzTonePatch},
    cz_lane::{Config, State},
    mn3209_chorus::{ChorusPreset, Mn3209Chorus},
    CaptureSamples, LanePatch, MachineKind, SynthRack,
};
use std::{cell::RefCell, hint::black_box, time::Instant};

fn run(name: &str, tracker: bool, layers: bool, nodes_on: bool, standalone: bool) {
    let rate = 48_000.0;
    let count = 240_000;
    let tone = CzTonePatch::preset(CzPreset::BrassEnsemble);
    let mut storage = Box::<SynthRack>::new_uninit();
    SynthRack::init(&mut storage, rate);
    let mut rack = unsafe { storage.assume_init() };
    rack.set_cz_chip_lanes(0xff);
    for lane in 0..NUM_LANES {
        rack.set_lane_patch(lane, LanePatch::for_machine(MachineKind::CzPhaseDist));
        rack.set_cz_lane_tone(lane, Some(tone));
    }
    let state = RefCell::new(State::new(rate));
    for lane in 0..NUM_LANES {
        state.borrow_mut().set_config(
            lane,
            Config {
                enabled: layers,
                tone_mix: layers,
                tone_b: Some(tone),
                chorus: ChorusPreset::WarmStringEnsemble.params(),
                ..Default::default()
            },
        );
    }
    rack.set_release_spillover(0xff);
    let tails = RefCell::new(leviathan_dsp::ReleaseTails::default());
    let inputs = CaptureSamples {
        cz5000: Some(&state),
        release_tails: Some(&tails),
        ..Default::default()
    };
    let mut nodes = [Cz5000Synth::default(); 2];
    let mut chorus = [Mn3209Chorus::default(); 4];
    let perf = Cz5000PerfRegs {
        mode: Cz5000PlayMode::ToneMix4Stack,
        chorus: ChorusPreset::WarmStringEnsemble.params(),
        ..Default::default()
    };
    let mut cv = CvFrame::default();
    let mut sum = 0.0;
    let started = Instant::now();
    for n in 0..count {
        let gate = if n % 12_000 < 9_600 { 10.0 } else { 0.0 };
        cv.gate_v = [gate; NUM_LANES];
        cv.velocity_v = [9.0; NUM_LANES];
        cv.retrigger_mask = if n % 12_000 == 0 { 0xff } else { 0 };
        for lane in 0..NUM_LANES {
            cv.pitch_v[lane] = lane as f32 / 12.0 - 1.0;
        }
        let mut out = if tracker {
            let pair = rack.render_session(&cv, &inputs, None).0;
            [pair.0, pair.1]
        } else {
            [0.0; 2]
        };
        if nodes_on {
            for (i, node) in nodes.iter_mut().enumerate() {
                let p = node
                    .step_patchbay_event(
                        &tone,
                        &tone,
                        &perf,
                        Some(gate),
                        Some(i as f32 * 0.5),
                        Some((n % 48_000) as f32 / 48_000.0),
                        None,
                        None,
                        None,
                        rate,
                        n % 6_000 == 0,
                    )
                    .stereo;
                out[0] += p[0];
                out[1] += p[1];
            }
        }
        if standalone {
            for effect in &mut chorus {
                out = effect.step_pair(out, &perf.chorus, rate).0;
            }
        }
        sum += black_box(out[0] + out[1]);
    }
    let elapsed = started.elapsed().as_secs_f64();
    println!(
        "{name}: audio_seconds=5 wall_seconds={elapsed:.6} real_time_percent={:.2} checksum={sum}",
        elapsed * 20.0
    );
}

fn main() {
    std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(|| {
            run("8 existing explicit CZ lanes", true, false, false, false);
            run("8 layered CZ lanes with chorus", true, true, false, false);
            run(
                "2 CZ nodes plus 4 standalone choruses",
                false,
                false,
                true,
                true,
            );
            run(
                "8 layered lanes plus 2 nodes and 4 choruses",
                true,
                true,
                true,
                true,
            );
        })
        .unwrap()
        .join()
        .unwrap();
}
