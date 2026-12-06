// SPDX-License-Identifier: BSD-3-Clause
//! Reproducible graph and native synthesis timing/allocation probe.
//! The native path includes SongPlayer, six active lanes, PatchHost, and the master
//! buses; it excludes CPAL/device I/O, UI commands, MIDI, and telemetry publication.
use leviathan_core::control::{ControlTarget, ControlValue, RunMode};
use leviathan_core::SongPlayer;
use leviathan_core::{CvFrame, EngineConfig, NoteCell, Pattern, NUM_LANES};
use leviathan_dsp::disorder_resonator::{DisorderParams, Topology as DisorderTopology};
use leviathan_dsp::patchbay::{
    PatchCable, PatchDest, PatchGraph, PatchHost, PatchModule, PatchNodeDef, PatchSource,
    PatchState, PreVoiceOverrides, SeanceSlotConfig, MAX_SEANCE_SLOTS,
};
use leviathan_dsp::sampler::{ExtendedMemory, SampleBank};
use leviathan_dsp::seance::{FftSize, SeanceRow};
use leviathan_dsp::{CaptureSamples, LaneChannel, LanePatch, MachineKind, SynthRack};
use stats_alloc::{Region, Stats, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::alloc::System;
use std::cell::RefCell;
use std::hint::black_box;
use std::mem::size_of;
use std::time::Instant;

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

struct PatchStorage {
    state: Box<PatchState>,
    rows: Vec<SeanceRow>,
    bank: Box<SampleBank>,
}
struct Host {
    storage: RefCell<PatchStorage>,
}
impl Host {
    fn new(rate: u32) -> Self {
        Self {
            storage: RefCell::new(PatchStorage {
                state: Box::new(PatchState::new(rate as f32)),
                rows: (0..MAX_SEANCE_SLOTS * 2)
                    .map(|_| SeanceRow::default())
                    .collect(),
                bank: Box::new(SampleBank::default()),
            }),
        }
    }
    fn install(&self, graph: PatchGraph) {
        let mut storage = self.storage.borrow_mut();
        let PatchStorage { state, rows, .. } = &mut *storage;
        state
            .set_graph(graph, rows)
            .expect("probe graph must be runnable");
    }
    fn reset(&self) {
        let mut storage = self.storage.borrow_mut();
        let PatchStorage { state, rows, .. } = &mut *storage;
        state.reset_transport(rows);
    }
    fn active(&self) -> bool {
        !self.storage.borrow().state.graph().is_empty()
    }
    fn graph_frame(
        &self,
        frame: usize,
        rate: u32,
        disorder: bool,
        modulated: bool,
        controlled: bool,
    ) -> [f32; 2] {
        let mut cv = CvFrame::default();
        cv.run_v = 10.0;
        cv.beat = frame as f64 * 2.0 / rate as f64;
        cv.clock_v = if frame % (rate as usize / 8) < rate as usize / 400 {
            10.0
        } else {
            0.0
        };
        if disorder {
            let step = frame / (rate as usize / 8);
            cv.sample_position = frame as u64;
            cv.bpm = 120.0;
            for lane in 0..NUM_LANES {
                cv.pitch_v[lane] = [0.0, 3.0, 7.0, 5.0][step % 4] / 12.0;
                cv.gate_v[lane] = cv.clock_v;
                cv.velocity_v[lane] = 7.0 + lane as f32 * 0.25;
            }
        }
        if modulated {
            modulate_disorder(&mut cv, frame, rate);
        }
        if controlled {
            control_disorder(&mut cv, frame, rate);
        }
        let input = ((frame % 1009) as f32 / 1009.0 - 0.5) * 0.2;
        let mut lanes = [[input, -0.37 * input]; NUM_LANES];
        let mut storage = self.storage.borrow_mut();
        let PatchStorage { state, rows, bank } = &mut *storage;
        let out = state.step_frame(
            black_box(&cv),
            120.0,
            rate as f32,
            &mut lanes,
            [0.0; 2],
            bank,
            None,
            rows,
        );
        if disorder {
            // Disorder fixtures route only their wet output to master AUX. Do not
            // let untouched dry input conceal a silent or disconnected resonator.
            out
        } else {
            // Consume every output, including the two heavy nodes' lane 2/3 returns.
            lanes
                .iter()
                .fold(out, |sum, lane| [sum[0] + lane[0], sum[1] + lane[1]])
        }
    }
}
impl PatchHost for Host {
    fn pre_voice(&self) -> PreVoiceOverrides {
        self.storage.borrow().state.pre_voice()
    }
    fn process_frame(
        &self,
        cv: &CvFrame,
        bpm: f64,
        rate: f32,
        lanes: &mut [[f32; 2]; NUM_LANES],
        kit: [f32; 2],
        bank: &SampleBank,
        extended: Option<&dyn ExtendedMemory>,
    ) -> [f32; 2] {
        let mut storage = self.storage.borrow_mut();
        let PatchStorage { state, rows, .. } = &mut *storage;
        state.step_frame(cv, bpm, rate, lanes, kit, bank, extended, rows)
    }
}

struct Native {
    rack: Box<SynthRack>,
    song: SongPlayer,
    patterns: Box<[Pattern; 1]>,
    echo: Vec<[f32; 2]>,
}
impl Native {
    fn new(rate: u32) -> Self {
        let mut rack = Box::new(SynthRack::new(rate as f32));
        rack.set_lane_patches(
            [
                MachineKind::OtisTranswave,
                MachineKind::FourOpFm,
                MachineKind::WestCoastLpg,
                MachineKind::ElectroPerc,
                MachineKind::Fs77FormantFm,
                MachineKind::VastTriple,
                MachineKind::SubBass,
                MachineKind::AcidLead,
            ]
            .map(LanePatch::for_machine),
        );
        rack.set_lane_channels(
            [LaneChannel {
                level: 0.65,
                pan: 0.0,
                delay_send: 0.15,
                fx_send: 0.2,
            }; NUM_LANES],
        );
        rack.set_tempo(120.0);
        rack.set_master_send(0.12);
        rack.set_echo_params(leviathan_dsp::echo::Params {
            echo_mix: 0.15,
            space_mix: 0.3,
            time: 0.4,
            ..leviathan_dsp::echo::Params::default()
        });
        let mut patterns = Box::new([Pattern {
            length: 16,
            ..Pattern::default()
        }]);
        for lane in 0..NUM_LANES {
            for row in 0..16 {
                patterns[0].lanes[lane][row] = NoteCell {
                    active: true,
                    midi: [48, 60, 55, 42, 67, 60, 45, 72][lane] + [0, 3, 7, 5][row % 4],
                    velocity: 90 + (lane * 4) as u8,
                    gate_fraction: 0.85,
                    ..NoteCell::default()
                };
            }
        }
        let mut song = SongPlayer::new(EngineConfig {
            bpm: 120.0,
            sample_rate: rate as f64,
            ..EngineConfig::default()
        });
        song.evaluator.playing = true;
        Self {
            rack,
            song,
            patterns,
            echo: vec![[0.0; 2]; leviathan_dsp::echo::capacity(rate as f32)],
        }
    }
    fn frame(
        &mut self,
        host: &Host,
        frame: usize,
        rate: u32,
        modulated: bool,
        controlled: bool,
    ) -> [f32; 2] {
        let (mut cv, retrigger) = self.song.step_sample(self.patterns.as_slice());
        if modulated {
            modulate_disorder(&mut cv, frame, rate);
        }
        if controlled {
            control_disorder(&mut cv, frame, rate);
        }
        if retrigger {
            self.rack.retrigger_gates();
        }
        let mut samples = CaptureSamples::default();
        // Match the live host's activation check and RefCell/trait access pattern.
        if host.active() {
            samples.patch_host = Some(host);
        }
        let ((left, right), _) = self.rack.render_session_with_lan_word(
            black_box(&cv),
            &samples,
            None,
            &mut self.echo,
            None,
        );
        [left, right]
    }
}

struct Context {
    host: Host,
    native: Native,
}
impl Context {
    fn new(rate: u32) -> Self {
        Self {
            host: Host::new(rate),
            native: Native::new(rate),
        }
    }
}

fn direct() -> PatchGraph {
    let mut graph = PatchGraph::default();
    graph.cable_count = 1;
    graph.cables[0] = PatchCable {
        source: PatchSource::LaneAudio(0),
        dest: PatchDest::LaneAudioReturn(1),
    };
    assert!(graph.compile());
    graph
}
fn seance_graph(count: usize, slots: [SeanceSlotConfig; 4]) -> PatchGraph {
    let mut graph = PatchGraph::default();
    for i in 0..count {
        let id = (i + 1) as u16;
        graph.nodes[i] = PatchNodeDef {
            id,
            pos: [0.0; 2],
            bypassed: false,
            run_mode: RunMode::Free,
            module: PatchModule::Seance {
                size: FftSize::S4096,
                seed: 42 + i as u16,
                mix: 1.0,
                release_ms: leviathan_dsp::patchbay::SEANCE_RELEASE_MS,
                slots,
            },
        };
        graph.cables[3 * i] = PatchCable {
            source: PatchSource::LaneAudio(i as u8),
            dest: PatchDest::NodeIn {
                node_id: id,
                port: 0,
            },
        };
        graph.cables[3 * i + 1] = PatchCable {
            source: PatchSource::LaneAudio((i + 2) as u8),
            dest: PatchDest::NodeIn {
                node_id: id,
                port: 1,
            },
        };
        graph.cables[3 * i + 2] = PatchCable {
            source: PatchSource::NodeOut {
                node_id: id,
                port: 0,
            },
            dest: PatchDest::LaneAudioReturn((i + 2) as u8),
        };
    }
    graph.node_count = count as u8;
    graph.cable_count = (3 * count) as u8;
    assert!(graph.compile());
    graph
}
/// Continuous CV exercises changing coefficients independently of the fixed
/// fixtures. Avoid altering inputs in the pre-existing baseline comparisons.
fn modulate_disorder(cv: &mut CvFrame, frame: usize, rate: u32) {
    let phase = (frame % rate as usize) as f32 / rate as f32;
    let triangle = 1.0 - 4.0 * (phase - 0.5).abs();
    cv.z_v = triangle * 1.5;
    cv.roll_v = triangle * -2.0;
    cv.feedback_v = triangle * 0.75;
}

/// Fill all eight control slots with sample-varying named parameter overlays.
/// This measures application of the controls, not the score event compiler.
fn control_disorder(cv: &mut CvFrame, frame: usize, rate: u32) {
    let phase = (frame % rate as usize) as f32 / rate as f32;
    let triangle = 1.0 - 4.0 * (phase - 0.5).abs();
    for node in 0..2 {
        for (offset, (parameter, value)) in [
            (0xE01, 0.25 + triangle * 0.15),
            (0xE02, 0.35 - triangle * 0.2),
            (0xE04, 0.2 + triangle * 0.075),
            (0xE06, 0.65 + triangle * 0.15),
        ]
        .into_iter()
        .enumerate()
        {
            cv.controls.values[node * 4 + offset] = ControlValue {
                target: ControlTarget::Patch {
                    node: (node + 1) as u16,
                    parameter,
                },
                base_mix: 0.0,
                offset: value,
                ..ControlValue::default()
            };
        }
    }
}

fn disorder_graph(count: usize, modulated: bool) -> PatchGraph {
    let mut graph = PatchGraph::default();
    let mut cable_count = 0;
    for i in 0..count {
        let id = (i + 1) as u16;
        graph.nodes[i] = PatchNodeDef {
            id,
            pos: [0.0; 2],
            bypassed: false,
            run_mode: RunMode::Composition,
            module: PatchModule::DisorderResonator {
                base_hz: 110.0 + 55.0 * i as f32,
                params: DisorderParams {
                    topology: if count == 1 {
                        DisorderTopology::Chain
                    } else if i == 0 {
                        DisorderTopology::Ring
                    } else {
                        DisorderTopology::Grid
                    },
                    seed: 42 + i as u32,
                    coupling: 0.25,
                    disorder: 0.35,
                    decay_s: 1.4,
                    excite_position: 0.2,
                    excite_width: 0.12,
                    pickup_position: 0.65,
                    pickup_spread: 0.3,
                    input_gain: 0.5,
                    strike_level: 0.5,
                    ..DisorderParams::default()
                },
            },
        };
        for (source, port) in [
            (PatchSource::LanePitch(i as u8), 0),
            (PatchSource::LaneGate(i as u8), 1),
            (PatchSource::LaneAudio(i as u8), 2),
            (PatchSource::LaneVel(i as u8), 3),
            (PatchSource::TransportReset, 8),
        ] {
            graph.cables[cable_count] = PatchCable {
                source,
                dest: PatchDest::NodeIn { node_id: id, port },
            };
            cable_count += 1;
        }
        if modulated {
            for (source, port) in [
                (PatchSource::AutomationZ, 4),
                (PatchSource::AutomationRoll, 5),
                (PatchSource::AutomationFeedback, 6),
                (PatchSource::AutomationZ, 7),
            ] {
                graph.cables[cable_count] = PatchCable {
                    source,
                    dest: PatchDest::NodeIn { node_id: id, port },
                };
                cable_count += 1;
            }
        }
        graph.cables[cable_count] = PatchCable {
            source: PatchSource::NodeOut {
                node_id: id,
                port: 0,
            },
            dest: PatchDest::MasterAuxReturn,
        };
        cable_count += 1;
    }
    graph.node_count = count as u8;
    graph.cable_count = cable_count as u8;
    assert!(graph.compile());
    graph
}

fn fixtures() -> [(&'static str, PatchGraph); 13] {
    use SeanceSlotConfig::{Bridge, Freeze, Off, Scramble};
    let freeze = Freeze {
        active: true,
        drift: 0.5,
    };
    let scramble = Scramble {
        range_semitones: 12.0,
        hold_frames: 1,
        phase_diffuse: 0.7,
    };
    let bridge = Bridge {
        thresh_dbfs: -38.0,
        hyst_db: 6.0,
        slew_ms: 20.0,
    };
    let mut disabled = PatchGraph::default();
    disabled.enabled = false;
    [
        ("disabled", disabled),
        ("direct_stereo_return", direct()),
        ("genesis_preset", PatchGraph::preset_genesis_1996_crt()),
        (
            "seance_feedback_2048",
            PatchGraph::preset_seance_spectral_feedback(),
        ),
        ("seance4096_core", seance_graph(1, [Off; 4])),
        (
            "seance4096_freeze2",
            seance_graph(1, [freeze, freeze, Off, Off]),
        ),
        (
            "seance4096_scramble",
            seance_graph(1, [scramble, Off, Off, Off]),
        ),
        (
            "seance4096_bridge",
            seance_graph(1, [bridge, Off, Off, Off]),
        ),
        (
            "two_seance_4096_2freeze_scramble_bridge",
            seance_graph(2, [freeze, freeze, scramble, bridge]),
        ),
        ("disorder_one", disorder_graph(1, false)),
        ("disorder_two", disorder_graph(2, false)),
        ("disorder_two_modulated", disorder_graph(2, true)),
        ("disorder_two_controlled", disorder_graph(2, false)),
    ]
}

#[derive(Clone)]
struct Config {
    mode: String,
    label: String,
    rate: u32,
    frames: usize,
    warmup: usize,
    blocks: Vec<usize>,
    scope: String,
    graphs: Vec<String>,
    runs: usize,
}
impl Config {
    fn parse() -> Self {
        let mut cfg = Self {
            mode: String::new(),
            label: "unlabelled".into(),
            rate: 48_000,
            frames: 96_000,
            warmup: 8192,
            blocks: vec![64, 128, 256],
            scope: "all".into(),
            graphs: Vec::new(),
            runs: 1,
        };
        let mut args = std::env::args().skip(1);
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "sizes" | "setup-2m" => cfg.mode = arg,
                "--label" => cfg.label = args.next().expect("--label VALUE"),
                "--rate" => {
                    cfg.rate = args
                        .next()
                        .expect("--rate HZ")
                        .parse()
                        .expect("numeric rate")
                }
                "--frames" => {
                    cfg.frames = args
                        .next()
                        .expect("--frames COUNT")
                        .parse()
                        .expect("numeric frame count")
                }
                "--warmup" => {
                    cfg.warmup = args
                        .next()
                        .expect("--warmup FRAMES")
                        .parse()
                        .expect("numeric warmup")
                }
                "--blocks" => {
                    cfg.blocks = args
                        .next()
                        .expect("--blocks 64,128,256")
                        .split(',')
                        .map(|v| v.parse().expect("numeric block size"))
                        .collect()
                }
                "--scope" => cfg.scope = args.next().expect("--scope all|graph|native"),
                "--graphs" => {
                    cfg.graphs = args
                        .next()
                        .expect("--graphs comma-separated-names")
                        .split(',')
                        .map(str::to_owned)
                        .collect()
                }
                "--runs" => {
                    cfg.runs = args
                        .next()
                        .expect("--runs COUNT")
                        .parse()
                        .expect("numeric run count")
                }
                "--help" => {
                    println!("modular-runtime-probe [sizes|setup-2m] [--label NAME] [--rate 48000] [--frames 96000] [--warmup 8192] [--blocks 64,128,256] [--scope all|graph|native] [--graphs NAME,...] [--runs 1]\nGraph fixture names:");
                    for (name, _) in fixtures() {
                        println!("  {name}");
                    }
                    std::process::exit(0);
                }
                _ => panic!("unknown argument {arg}"),
            }
        }
        assert!((8_000..=384_000).contains(&cfg.rate));
        assert!(cfg.runs > 0 && !cfg.blocks.is_empty());
        assert!(cfg.blocks.iter().all(|&b| b > 0 && b <= cfg.frames));
        assert!(["all", "graph", "native"].contains(&cfg.scope.as_str()));
        assert!(cfg
            .graphs
            .iter()
            .all(|name| fixtures().iter().any(|(known, _)| name == known)));
        cfg
    }
}

fn heap_unchanged(stats: &Stats) {
    assert_eq!(
        (stats.allocations, stats.deallocations, stats.reallocations),
        (0, 0, 0),
        "measured operation touched the heap"
    );
}
fn operation_checks(host: &Host, graph: PatchGraph, name: &str, label: &str) {
    let region = Region::new(GLOBAL);
    let start = Instant::now();
    host.install(graph);
    let elapsed = start.elapsed();
    let stats = region.change();
    heap_unchanged(&stats);
    println!("operation label={label} graph={name} kind=install elapsed_us={:.3} allocs={} deallocs={} reallocs={}",elapsed.as_secs_f64()*1e6,stats.allocations,stats.deallocations,stats.reallocations);
    let region = Region::new(GLOBAL);
    let start = Instant::now();
    for _ in 0..20 {
        host.install(black_box(graph));
    }
    let elapsed = start.elapsed();
    let stats = region.change();
    heap_unchanged(&stats);
    println!("operation label={label} graph={name} kind=reinstall_same avg_us={:.3} allocs={} deallocs={} reallocs={}",elapsed.as_secs_f64()*1e6/20.0,stats.allocations,stats.deallocations,stats.reallocations);
    if name.starts_with("disorder_") {
        let mut edited = graph;
        let region = Region::new(GLOBAL);
        let start = Instant::now();
        for step in 0..20 {
            for node in &mut edited.nodes[..edited.node_count as usize] {
                if let PatchModule::DisorderResonator { base_hz, params } = &mut node.module {
                    *base_hz = 110.0 + 5.0 * step as f32;
                    params.seed = 42 + step;
                    params.topology = match step % 3 {
                        0 => DisorderTopology::Chain,
                        1 => DisorderTopology::Ring,
                        _ => DisorderTopology::Grid,
                    };
                    params.coupling = 0.2 + step as f32 * 0.01;
                    params.disorder = 0.3 + step as f32 * 0.01;
                    params.pickup_position = 0.4 + step as f32 * 0.01;
                }
            }
            host.install(black_box(edited));
        }
        let elapsed = start.elapsed();
        let stats = region.change();
        heap_unchanged(&stats);
        println!("operation label={label} graph={name} kind=edit_params avg_us={:.3} allocs={} deallocs={} reallocs={}",elapsed.as_secs_f64()*1e6/20.0,stats.allocations,stats.deallocations,stats.reallocations);
        host.install(graph);
    }
    let region = Region::new(GLOBAL);
    let start = Instant::now();
    for _ in 0..20 {
        host.reset();
    }
    let elapsed = start.elapsed();
    let stats = region.change();
    heap_unchanged(&stats);
    println!("operation label={label} graph={name} kind=reset avg_us={:.3} allocs={} deallocs={} reallocs={}",elapsed.as_secs_f64()*1e6/20.0,stats.allocations,stats.deallocations,stats.reallocations);
}
fn quantile_ns(sorted: &[u64], per_mille: usize) -> u64 {
    let rank = (per_mille * sorted.len())
        .div_ceil(1000)
        .clamp(1, sorted.len());
    sorted[rank - 1]
}
fn measure(
    cfg: &Config,
    run: usize,
    scope: &str,
    name: &str,
    block: usize,
    mut render: impl FnMut(usize) -> [f32; 2],
) {
    let count = cfg.frames / block;
    let frames = count * block;
    let warmup = cfg.warmup.div_ceil(block) * block;
    let mut durations = vec![0_u64; count]; // Allocate the timing log before counters/timing.
    let mut checksum = 0.0_f64;
    let mut energy = 0.0_f64;
    let mut finite = true;
    let region = Region::new(GLOBAL);
    let startup = Instant::now();
    for frame in 0..block {
        let sample = render(frame);
        black_box(sample);
    }
    let startup_us = startup.elapsed().as_secs_f64() * 1e6;
    for frame in block..warmup.max(block) {
        black_box(render(frame));
    }
    let start = Instant::now();
    for (index, duration) in durations.iter_mut().enumerate() {
        let block_start = Instant::now();
        for offset in 0..block {
            let pair = black_box(render(warmup.max(block) + index * block + offset));
            finite &= pair[0].is_finite() && pair[1].is_finite();
            checksum += f64::from(pair[0]) + f64::from(pair[1]);
            energy +=
                f64::from(pair[0]) * f64::from(pair[0]) + f64::from(pair[1]) * f64::from(pair[1]);
        }
        *duration = block_start.elapsed().as_nanos() as u64;
    }
    let elapsed = start.elapsed();
    let stats = region.change();
    heap_unchanged(&stats);
    assert!(finite, "non-finite rendered output");
    assert!(energy > 0.0, "probe must render non-silent audio");
    let over_budget = durations
        .iter()
        .filter(|&&ns| u128::from(ns) * u128::from(cfg.rate) > block as u128 * 1_000_000_000)
        .count();
    durations.sort_unstable(); // Reporting work is outside the measured allocation window.
    println!("measurement label={} scope={scope} graph={name} run={run} rate={} block={block} frames={frames} warmup={} blocks={count} budget_us={:.3} ns_per_frame={:.2} mean_us={:.3} p50_us={:.3} p90_us={:.3} p95_us={:.3} p99_us={:.3} p999_us={:.3} max_us={:.3} startup_us={startup_us:.3} over_budget={over_budget} allocs={} deallocs={} reallocs={} checksum={checksum:.9} rms={:.9}",
        cfg.label,cfg.rate,warmup.max(block),block as f64*1e6/cfg.rate as f64,
        elapsed.as_secs_f64()*1e9/frames as f64,elapsed.as_secs_f64()*1e6/count as f64,
        quantile_ns(&durations,500) as f64/1000.0,quantile_ns(&durations,900) as f64/1000.0,
        quantile_ns(&durations,950) as f64/1000.0,quantile_ns(&durations,990) as f64/1000.0,
        quantile_ns(&durations,999) as f64/1000.0,durations[count-1] as f64/1000.0,
        stats.allocations,stats.deallocations,stats.reallocations,(energy/(frames*2) as f64).sqrt());
}
fn main() {
    let cfg = Config::parse();
    println!("sizes_bytes PatchGraph={} PatchState={} SeanceRow={} SynthRack={} SampleBank={} total_patch_storage={}",size_of::<PatchGraph>(),size_of::<PatchState>(),size_of::<SeanceRow>(),size_of::<SynthRack>(),size_of::<SampleBank>(),size_of::<PatchState>()+MAX_SEANCE_SLOTS*2*size_of::<SeanceRow>());
    if cfg.mode == "sizes" {
        return;
    }
    println!("configuration label={} rate={} requested_frames={} warmup_frames={} scope={} runs={} native_lanes=OTIS,FM4,WEST,PERC,FS77,K26 native_includes=SongPlayer,lane_mix,delay,BEND,master,PatchHost native_excludes=CPAL,MIDI,command_ring,telemetry",cfg.label,cfg.rate,cfg.frames,cfg.warmup,cfg.scope,cfg.runs);
    if cfg.mode == "setup-2m" {
        let rate = cfg.rate;
        let context = std::thread::Builder::new()
            .name("setup-probe".into())
            .stack_size(2 * 1024 * 1024)
            .spawn(move || Context::new(rate))
            .unwrap()
            .join()
            .unwrap();
        black_box(context);
        println!("setup_stack_bytes=2097152 result=passed");
        return;
    }
    for run in 1..=cfg.runs {
        for (name, graph) in fixtures() {
            if !cfg.graphs.is_empty() && !cfg.graphs.iter().any(|n| n == name) {
                continue;
            }
            for scope in ["graph", "native"] {
                if cfg.scope != "all" && cfg.scope != scope {
                    continue;
                }
                for &block in &cfg.blocks {
                    let rate = cfg.rate;
                    let mut context = std::thread::Builder::new()
                        .name("setup-probe".into())
                        .stack_size(16 * 1024 * 1024)
                        .spawn(move || Context::new(rate))
                        .unwrap()
                        .join()
                        .unwrap();
                    let cfg = cfg.clone();
                    std::thread::Builder::new()
                        .name("render-probe".into())
                        .stack_size(2 * 1024 * 1024)
                        .spawn(move || {
                            let disorder = name.starts_with("disorder_");
                            let modulated = name.ends_with("_modulated");
                            let controlled = name.ends_with("_controlled");
                            if scope == "graph" && block == cfg.blocks[0] {
                                operation_checks(&context.host, graph, name, &cfg.label);
                            } else {
                                context.host.install(graph);
                            }
                            if scope == "graph" {
                                measure(&cfg, run, scope, name, block, |frame| {
                                    context
                                        .host
                                        .graph_frame(frame, rate, disorder, modulated, controlled)
                                });
                            } else {
                                measure(&cfg, run, scope, name, block, |frame| {
                                    context.native.frame(
                                        &context.host,
                                        frame,
                                        rate,
                                        modulated,
                                        controlled,
                                    )
                                });
                            }
                        })
                        .unwrap()
                        .join()
                        .unwrap();
                }
            }
        }
    }
}
