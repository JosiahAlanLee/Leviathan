// SPDX-License-Identifier: BSD-3-Clause
//! Isolated graph allocation, stack and timing probe; not a full callback benchmark.
use leviathan_core::{CvFrame, NUM_LANES};
use leviathan_dsp::patchbay::{
    PatchCable, PatchDest, PatchGraph, PatchModule, PatchNodeDef, PatchSource, PatchState,
    SeanceSlotConfig, MAX_SEANCE_SLOTS,
};
use leviathan_dsp::sampler::SampleBank;
use leviathan_dsp::seance::{FftSize, SeanceRow};
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::alloc::System;
use std::hint::black_box;
use std::mem::size_of;
use std::time::{Duration, Instant};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

type Storage = (Box<PatchState>, Vec<SeanceRow>, Box<SampleBank>);

fn new_storage() -> Storage {
    (
        Box::new(PatchState::new(48_000.0)),
        (0..MAX_SEANCE_SLOTS * 2)
            .map(|_| SeanceRow::default())
            .collect(),
        Box::new(SampleBank::default()),
    )
}

fn direct() -> PatchGraph {
    let mut g = PatchGraph::default();
    g.cable_count = 1;
    g.cables[0] = PatchCable {
        source: PatchSource::LaneAudio(0),
        dest: PatchDest::LaneAudioReturn(1),
    };
    assert!(g.compile());
    g
}

fn large_seance() -> PatchGraph {
    let mut g = PatchGraph::default();
    for i in 0..2 {
        let id = (i + 1) as u16;
        g.nodes[i] = PatchNodeDef {
            id,
            pos: [0.0; 2],
            bypassed: false,
            module: PatchModule::Seance {
                size: FftSize::S4096,
                seed: 42 + i as u16,
                mix: 1.0,
                slots: [
                    SeanceSlotConfig::Freeze {
                        active: true,
                        drift: 0.5,
                    },
                    SeanceSlotConfig::Freeze {
                        active: true,
                        drift: 0.5,
                    },
                    SeanceSlotConfig::Scramble {
                        range_semitones: 12.0,
                        hold_frames: 1,
                        phase_diffuse: 0.7,
                    },
                    SeanceSlotConfig::Bridge {
                        thresh_dbfs: -38.0,
                        hyst_db: 6.0,
                        slew_ms: 20.0,
                    },
                ],
            },
        };
        g.cables[3 * i] = PatchCable {
            source: PatchSource::LaneAudio(i as u8),
            dest: PatchDest::NodeIn {
                node_id: id,
                port: 0,
            },
        };
        g.cables[3 * i + 1] = PatchCable {
            source: PatchSource::LaneAudio((i + 2) as u8),
            dest: PatchDest::NodeIn {
                node_id: id,
                port: 1,
            },
        };
        g.cables[3 * i + 2] = PatchCable {
            source: PatchSource::NodeOut {
                node_id: id,
                port: 0,
            },
            dest: PatchDest::LaneAudioReturn((i + 2) as u8),
        };
    }
    g.node_count = 2;
    g.cable_count = 6;
    assert!(g.compile());
    g
}

fn main() {
    let mode = std::env::args().nth(1).unwrap_or_default();
    println!("sizes_bytes PatchGraph={} PatchState={} SeanceRow={} SynthRack={} SampleBank={} total_patch_storage={}", size_of::<PatchGraph>(), size_of::<PatchState>(), size_of::<SeanceRow>(), size_of::<leviathan_dsp::SynthRack>(), size_of::<SampleBank>(), size_of::<PatchState>() + MAX_SEANCE_SLOTS*2*size_of::<SeanceRow>());
    if mode == "sizes" {
        return;
    }
    let setup_stack = if mode == "setup-2m" { 2 } else { 16 } * 1024 * 1024;
    let started = Instant::now();
    let storage = std::thread::Builder::new()
        .name("setup-probe".into())
        .stack_size(setup_stack)
        .spawn(new_storage)
        .unwrap()
        .join()
        .unwrap();
    println!(
        "setup_stack_bytes={} setup_elapsed_us={}",
        setup_stack,
        started.elapsed().as_micros()
    );
    if mode == "setup-2m" {
        black_box(storage);
        return;
    }
    std::thread::Builder::new()
        .name("callback-probe".into())
        .stack_size(2 * 1024 * 1024)
        .spawn(move || run(storage))
        .unwrap()
        .join()
        .unwrap();
}

fn run((mut state, mut rows, bank): Storage) {
    let graphs = [
        ("direct_stereo_return", direct()),
        ("genesis_preset", PatchGraph::preset_genesis_1996_crt()),
        (
            "seance_feedback_2048",
            PatchGraph::preset_seance_spectral_feedback(),
        ),
        ("two_seance_4096_2freeze_scramble_bridge", large_seance()),
    ];
    for (name, graph) in graphs {
        let region = Region::new(GLOBAL);
        let start = Instant::now();
        let result = state.set_graph(graph, &mut rows);
        let elapsed = start.elapsed();
        let stats = region.change();
        assert_eq!(
            (stats.allocations, stats.deallocations, stats.reallocations),
            (0, 0, 0),
            "graph operation touched the heap"
        );
        println!(
            "install {name} result={result:?} elapsed_us={} allocs={} deallocs={} reallocs={}",
            elapsed.as_micros(),
            stats.allocations,
            stats.deallocations,
            stats.reallocations
        );
        result.expect("probe graph must be runnable");
        let region = Region::new(GLOBAL);
        let start = Instant::now();
        for _ in 0..20 {
            state.set_graph(black_box(graph), &mut rows).unwrap();
        }
        let elapsed = start.elapsed();
        let stats = region.change();
        assert_eq!(
            (stats.allocations, stats.deallocations, stats.reallocations),
            (0, 0, 0),
            "graph operation touched the heap"
        );
        println!(
            "reinstall_same {name} avg_us={:.3} allocs={} deallocs={} reallocs={}",
            elapsed.as_secs_f64() * 1e6 / 20.0,
            stats.allocations,
            stats.deallocations,
            stats.reallocations
        );
        let region = Region::new(GLOBAL);
        let start = Instant::now();
        for _ in 0..20 {
            state.reset_transport(&mut rows);
        }
        let elapsed = start.elapsed();
        let stats = region.change();
        assert_eq!(
            (stats.allocations, stats.deallocations, stats.reallocations),
            (0, 0, 0),
            "graph operation touched the heap"
        );
        println!(
            "reset {name} avg_us={:.3} allocs={} deallocs={} reallocs={}",
            elapsed.as_secs_f64() * 1e6 / 20.0,
            stats.allocations,
            stats.deallocations,
            stats.reallocations
        );
        let mut cv = CvFrame::default();
        cv.run_v = 10.0;
        let region = Region::new(GLOBAL);
        let start = Instant::now();
        let mut max_block = Duration::ZERO;
        let mut min_block = Duration::MAX;
        let mut checksum = 0.0_f64;
        const BLOCK: usize = 128;
        const FRAMES: usize = 48_000 * 2;
        for block in 0..FRAMES / BLOCK {
            let block_start = Instant::now();
            for i in 0..BLOCK {
                let f = block * BLOCK + i;
                cv.beat = f as f64 / 24_000.0;
                cv.clock_v = if f % 6000 < 120 { 10.0 } else { 0.0 };
                let input = ((f % 1009) as f32 / 1009.0 - 0.5) * 0.2;
                let mut lanes = [[input, -0.37 * input]; NUM_LANES];
                let out = state.step_frame(
                    black_box(&cv),
                    120.0,
                    48_000.0,
                    &mut lanes,
                    [0.0; 2],
                    &bank,
                    None,
                    &mut rows,
                );
                checksum += black_box((out[0] + out[1] + lanes[1][0] + lanes[4][1]) as f64);
            }
            let duration = block_start.elapsed();
            max_block = max_block.max(duration);
            min_block = min_block.min(duration);
        }
        let elapsed = start.elapsed();
        let stats = region.change();
        assert_eq!(
            (stats.allocations, stats.deallocations, stats.reallocations),
            (0, 0, 0),
            "graph operation touched the heap"
        );
        println!("step {name} frames={FRAMES} elapsed_ms={:.3} ns_per_frame={:.2} avg_128_us={:.2} min_128_us={:.2} max_128_us={:.2} allocs={} deallocs={} reallocs={} checksum={checksum}", elapsed.as_secs_f64()*1e3, elapsed.as_secs_f64()*1e9/FRAMES as f64,elapsed.as_secs_f64()*1e6/(FRAMES/BLOCK) as f64,min_block.as_secs_f64()*1e6,max_block.as_secs_f64()*1e6,stats.allocations,stats.deallocations,stats.reallocations);
    }
}
