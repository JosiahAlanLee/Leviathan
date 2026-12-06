// SPDX-License-Identifier: BSD-3-Clause
//! Standalone release probe. No production source changes; no audio device needed.
use leviathan_core::{CvFrame, NUM_LANES};
use leviathan_dsp::beater_impulse::{BeaterPreset, BeaterVoice};
use leviathan_dsp::bessel_membrane::{CompactMembraneVoice, MembranePreset, MembraneVoice};
use leviathan_dsp::patchbay::{PatchCable, PatchDest, PatchGraph, PatchModule, PatchNodeDef,
    PatchSource, PatchState, MAX_SEANCE_SLOTS};
use leviathan_dsp::sampler::SampleBank;
use leviathan_dsp::seance::SeanceRow;
use leviathan_dsp::{LaneChannel, LanePatch, MachineKind, PercLaneMode, ReleaseTails, SynthRack};
use std::alloc::{GlobalAlloc, Layout, System};
use std::hint::black_box;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

struct GuardedAllocator;
static WATCH: AtomicBool = AtomicBool::new(false);
static ALLOCS: AtomicU64 = AtomicU64::new(0);
static REALLOCS: AtomicU64 = AtomicU64::new(0);
static DEALLOCS: AtomicU64 = AtomicU64::new(0);
static ALLOC_BYTES: AtomicU64 = AtomicU64::new(0);

unsafe impl GlobalAlloc for GuardedAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if WATCH.load(Ordering::Relaxed) {
            ALLOCS.fetch_add(1, Ordering::Relaxed);
            ALLOC_BYTES.fetch_add(layout.size() as u64, Ordering::Relaxed);
        }
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if WATCH.load(Ordering::Relaxed) {
            ALLOCS.fetch_add(1, Ordering::Relaxed);
            ALLOC_BYTES.fetch_add(layout.size() as u64, Ordering::Relaxed);
        }
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        if WATCH.load(Ordering::Relaxed) {
            REALLOCS.fetch_add(1, Ordering::Relaxed);
            ALLOC_BYTES.fetch_add(size as u64, Ordering::Relaxed);
        }
        unsafe { System.realloc(ptr, layout, size) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if WATCH.load(Ordering::Relaxed) { DEALLOCS.fetch_add(1, Ordering::Relaxed); }
        unsafe { System.dealloc(ptr, layout) }
    }
}
#[global_allocator]
static ALLOCATOR: GuardedAllocator = GuardedAllocator;

#[derive(Clone, Copy)]
enum Triggers { Silent, Musical, Dense }

fn fill_cv(cv: &mut CvFrame, frame: u64, rate: u64, trigger: Triggers) {
    cv.run_v = 10.0;
    cv.retrigger_mask = 0;
    let period = rate / 4;
    for lane in 0..NUM_LANES {
        let (gate, attack) = match trigger {
            Triggers::Silent => (false, false),
            Triggers::Dense => (frame % 2 == 0, frame % 2 == 0),
            Triggers::Musical => {
                let age = (frame + period * lane as u64 / NUM_LANES as u64) % period;
                (age < rate / 100, age == 0)
            }
        };
        cv.gate_v[lane] = if gate { 10.0 } else { 0.0 };
        if attack { cv.retrigger_mask |= 1 << lane; }
    }
    cv.bytebus_v[8] = if frame % 2 == 0 { 10.0 } else { 0.0 };
}

fn initial_cv() -> CvFrame {
    let mut cv = CvFrame::default();
    for lane in 0..NUM_LANES {
        cv.velocity_v[lane] = 6.5 + lane as f32 * 0.6;
        cv.pitch_v[lane] = -1.5 + lane as f32 * 0.15;
    }
    for bit in 0..8 { cv.bytebus_v[bit] = if 0xa5 & (1 << bit) != 0 { 10.0 } else { 0.0 }; }
    cv
}

#[derive(Clone, Copy)]
struct Config { device_rate: u32, factor: usize, blocks: usize, warmup: usize, round: usize }

fn measure<F>(name: &str, cfg: Config, triggers: Triggers, settled: bool, mut render: F)
where F: FnMut(&CvFrame) -> [f32; 2] {
    let rate = cfg.device_rate as u64 * cfg.factor as u64;
    let block_frames = 256 * cfg.factor;
    let mut cv = initial_cv();
    let mut frame = 0u64;
    let mut samples_ns = Vec::with_capacity(cfg.blocks);
    ALLOCS.store(0, Ordering::Relaxed);
    REALLOCS.store(0, Ordering::Relaxed);
    DEALLOCS.store(0, Ordering::Relaxed);
    ALLOC_BYTES.store(0, Ordering::Relaxed);
    // Include the first render/attack and warmup, but exclude host construction.
    WATCH.store(true, Ordering::SeqCst);
    if settled {
        // Exercise the idle path after a real strike, not merely an unused lane.
        cv.gate_v = [10.0; NUM_LANES];
        cv.retrigger_mask = leviathan_core::LANE_MASK;
        black_box(render(black_box(&cv)));
        for _ in 0..rate * 20 {
            fill_cv(&mut cv, frame, rate, Triggers::Silent);
            black_box(render(black_box(&cv)));
            frame += 1;
        }
    }
    for _ in 0..cfg.warmup * block_frames {
        fill_cv(&mut cv, frame, rate, triggers);
        black_box(render(black_box(&cv)));
        frame += 1;
    }
    let mut checksum = 0.0_f64;
    let mut peak = 0.0_f32;
    let mut nonfinite = 0_u64;
    let overall = Instant::now();
    for _ in 0..cfg.blocks {
        let start = Instant::now();
        for _ in 0..block_frames {
            fill_cv(&mut cv, frame, rate, triggers);
            let pair = black_box(render(black_box(&cv)));
            for value in pair {
                if !value.is_finite() { nonfinite += 1; }
                peak = peak.max(value.abs());
                checksum += value as f64;
            }
            frame += 1;
        }
        samples_ns.push(start.elapsed().as_nanos() as u64);
    }
    WATCH.store(false, Ordering::SeqCst);
    let wall_s = overall.elapsed().as_secs_f64();
    let allocs = ALLOCS.load(Ordering::Relaxed);
    let reallocs = REALLOCS.load(Ordering::Relaxed);
    let deallocs = DEALLOCS.load(Ordering::Relaxed);
    let bytes = ALLOC_BYTES.load(Ordering::Relaxed);
    samples_ns.sort_unstable();
    let percentile = |p: usize| samples_ns[((samples_ns.len() - 1) * p + 99) / 100] as f64 / 1000.0;
    let deadline_us = 256.0 / cfg.device_rate as f64 * 1e6;
    let over = samples_ns.iter().filter(|&&ns| ns as f64 / 1000.0 > deadline_us).count();
    let audio_s = cfg.blocks as f64 * 256.0 / cfg.device_rate as f64;
    let frames = cfg.blocks * block_frames;
    println!("{name},{},{},{},{},{},{},{:.6},{:.6},{:.3},{:.3},{:.3},{:.3},{:.3},{:.6},{:.3},{},{},{},{},{},{},{:.9},{:.6}",
        cfg.round, cfg.device_rate, cfg.factor, rate, block_frames, cfg.blocks,
        audio_s, wall_s, percentile(50), percentile(95), percentile(100), deadline_us,
        percentile(95) / deadline_us * 100.0, wall_s / audio_s * 100.0,
        frames as f64 / wall_s, over, allocs, reallocs, deallocs, bytes, nonfinite, checksum, peak);
    assert_eq!((allocs, reallocs, deallocs, nonfinite), (0, 0, 0, 0), "render guard failed for {name}");
}

fn rack_case(name: &str, cfg: Config, backend: u8, triggers: Triggers, settled: bool) {
    let rate = cfg.device_rate as f32 * cfg.factor as f32;
    let mut rack = Box::new(SynthRack::new(rate));
    rack.set_lane_channels([LaneChannel { level: 0.25, pan: 0.0, delay_send: 0.0, fx_send: 0.0 }; NUM_LANES]);
    rack.set_master_send(0.0);
    for lane in 0..NUM_LANES {
        rack.set_lane_patch(lane, LanePatch::for_machine(MachineKind::ElectroPerc));
        let mode = match backend {
            1 => PercLaneMode::BesselMembrane { params: MembranePreset::ALL[lane].params(), macro_depth: 0.75 },
            2 => PercLaneMode::BeaterImpulse { params: BeaterPreset::ALL[lane].params(), macro_depth: 0.75 },
            _ => PercLaneMode::Classic,
        };
        assert!(rack.set_perc_lane_mode(lane, mode));
    }
    let mut stems = [[0.0; 2]; NUM_LANES];
    measure(name, cfg, triggers, settled, |cv| {
        let (left, right) = rack.render_stereo_with_stems(cv, black_box(&mut stems));
        [left, right]
    });
}

fn graph_case(name: &str, cfg: Config, with_beater: bool, triggers: Triggers, settled: bool) {
    let rate = cfg.device_rate as f32 * cfg.factor as f32;
    let mut state = Box::new(PatchState::new(rate));
    let mut rows: Vec<_> = (0..MAX_SEANCE_SLOTS * 2).map(|_| SeanceRow::default()).collect();
    let bank = SampleBank::new();
    let mut lanes = [[0.0; 2]; NUM_LANES];
    let mut graph = PatchGraph::default();
    graph.aux_gain = 0.125;
    for index in 0..4 {
        graph.nodes[index] = PatchNodeDef { id: index as u16 + 1, pos: [index as f32 * 200.0, 0.0],
            bypassed: false, module: PatchModule::BesselMembrane {
                base_hz: 65.0 + index as f32 * 32.0, params: MembranePreset::ALL[index].params()
            } };
    }
    graph.node_count = 4;
    if with_beater {
        for index in 0..4 {
            graph.nodes[index + 4] = PatchNodeDef { id: index as u16 + 5, pos: [index as f32 * 200.0, 220.0],
                bypassed: false, module: PatchModule::BeaterImpulse {
                    base_hz: 72.0 + index as f32 * 27.0,
                    params: [BeaterPreset::SubPunchClick, BeaterPreset::XorGlitchTick,
                        BeaterPreset::GlassMallet, BeaterPreset::FractureRimClap][index].params()
                } };
        }
        graph.node_count = 8;
    }
    let mut add = |source, dest| {
        graph.cables[graph.cable_count as usize] = PatchCable { source, dest };
        graph.cable_count += 1;
    };
    for index in 0..4 {
        let membrane_id = index as u16 + 1;
        add(PatchSource::LaneGate(index as u8), PatchDest::NodeIn { node_id: membrane_id, port: 1 });
        add(PatchSource::NodeOut { node_id: membrane_id, port: 0 }, PatchDest::MasterAuxReturn);
        if with_beater {
            let beater_id = index as u16 + 5;
            add(PatchSource::LaneGate(index as u8), PatchDest::NodeIn { node_id: beater_id, port: 0 });
            add(PatchSource::TrackerByteBus, PatchDest::NodeIn { node_id: beater_id, port: 4 });
            add(PatchSource::NodeOut { node_id: beater_id, port: 1 }, PatchDest::NodeIn { node_id: membrane_id, port: 0 });
            add(PatchSource::NodeOut { node_id: beater_id, port: 0 }, PatchDest::MasterAuxReturn);
        }
    }
    assert!(graph.compile());
    state.set_graph(graph, &mut rows).unwrap();
    measure(name, cfg, triggers, settled, |cv| state.step_frame(cv, 120.0, rate,
        black_box(&mut lanes), [0.0; 2], &bank, None, &mut rows));
}

fn main() {
    let args: Vec<_> = std::env::args().collect();
    let blocks: usize = args.get(1).map(|s| s.parse().unwrap()).unwrap_or(2048);
    let rounds: usize = args.get(2).map(|s| s.parse().unwrap()).unwrap_or(3);
    let warmup: usize = args.get(3).map(|s| s.parse().unwrap()).unwrap_or(128);
    assert!(blocks > 0 && rounds > 0);
    for (name, bytes) in [
        ("SynthRack", std::mem::size_of::<SynthRack>()),
        ("ReleaseTails", std::mem::size_of::<ReleaseTails>()),
        ("PatchState", std::mem::size_of::<PatchState>()),
        ("PatchGraph", std::mem::size_of::<PatchGraph>()),
        ("CompactMembraneVoice", std::mem::size_of::<CompactMembraneVoice>()),
        ("MembraneVoice", std::mem::size_of::<MembraneVoice>()),
        ("BeaterVoice", std::mem::size_of::<BeaterVoice>()),
        ("PercLaneMode", std::mem::size_of::<PercLaneMode>()),
        ("SampleBank", std::mem::size_of::<SampleBank>()),
        ("SeanceRow", std::mem::size_of::<SeanceRow>()),
        ("PatchHostRequiredSeanceRows", std::mem::size_of::<SeanceRow>() * MAX_SEANCE_SLOTS * 2),
    ] { eprintln!("MEMORY,{name},{bytes}"); }
    println!("case,round,device_rate,factor,dsp_rate,dsp_frames_per_block,blocks,audio_seconds,wall_seconds,p50_us,p95_us,max_us,deadline_us,p95_budget_percent,mean_budget_percent,dsp_frames_per_second,over_deadline_blocks,allocs,reallocs,deallocs,allocated_bytes,nonfinite,checksum,peak");
    // Setup mirrors the production host's explicit large setup stack. No state serialization.
    std::thread::Builder::new().name("percussion-release-probe".into())
        .stack_size(16 * 1024 * 1024).spawn(move || {
            for round in 1..=rounds {
                for (device_rate, factor) in [(48000, 1), (96000, 1), (48000, 2), (96000, 2)] {
                    let cfg = Config { device_rate, factor, blocks, warmup, round };
                    measure("harness_only", cfg, Triggers::Musical, false, |cv| [black_box(cv.gate_v[0]) * 0.0; 2]);
                    rack_case("rack_classic8_idle", cfg, 0, Triggers::Silent, false);
                    rack_case("rack_bessel8_dormant", cfg, 1, Triggers::Silent, false);
                    rack_case("rack_bessel8_settled", cfg, 1, Triggers::Silent, true);
                    rack_case("rack_beater8_settled", cfg, 2, Triggers::Silent, true);
                    rack_case("rack_bessel8_musical", cfg, 1, Triggers::Musical, false);
                    rack_case("rack_beater8_musical", cfg, 2, Triggers::Musical, false);
                    rack_case("rack_bessel8_dense", cfg, 1, Triggers::Dense, false);
                    rack_case("rack_beater8_dense", cfg, 2, Triggers::Dense, false);
                    graph_case("patch_membrane4_idle", cfg, false, Triggers::Silent, false);
                    graph_case("patch_membrane4_settled", cfg, false, Triggers::Silent, true);
                    graph_case("patch_membrane4_musical", cfg, false, Triggers::Musical, false);
                    graph_case("patch_membrane4_dense", cfg, false, Triggers::Dense, false);
                    graph_case("patch_membrane4_beater4_musical", cfg, true, Triggers::Musical, false);
                    graph_case("patch_membrane4_beater4_dense", cfg, true, Triggers::Dense, false);
                }
            }
        }).unwrap().join().unwrap();
}
