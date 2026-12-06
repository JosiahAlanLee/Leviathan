// SPDX-License-Identifier: BSD-3-Clause
//! Opt-in wall-clock probe of the actual native callback body, without a device.
//!
//! This calls `RtAudioWorker::render_output`, including the command ring, transport,
//! six active synth lanes, PatchHost, master effects, scopes, and telemetry. MIDI
//! input, capture, optional shader CV channels, and CPAL/device scheduling are not
//! exercised. Allocation checks remain in tools/modular-runtime-probe; this app
//! test deliberately does not install a process-wide instrumented allocator.

use super::*;
use crate::lane_mix::LaneMix;
use crate::patch_studio_ui::{PatchLayoutMode, PatchSettings};
use leviathan_dsp::patchbay::{
    PatchCable, PatchDest, PatchGraph, PatchModule, PatchNodeDef, PatchSource, SeanceSlotConfig,
};
use leviathan_dsp::seance::FftSize;
use leviathan_dsp::MachineKind;
use std::hint::black_box;

#[derive(Clone)]
struct Config {
    label: String,
    rate: u32,
    frames: usize,
    warmup: usize,
    runs: usize,
    blocks: Vec<usize>,
}

impl Config {
    fn read() -> Self {
        fn count(name: &str, default: usize) -> usize {
            std::env::var(name)
                .map(|value| value.parse().expect("probe environment must be numeric"))
                .unwrap_or(default)
        }
        let cfg = Self {
            label: std::env::var("LEVIATHAN_SEANCE_PROBE_LABEL")
                .unwrap_or_else(|_| "unlabelled".into()),
            rate: count("LEVIATHAN_SEANCE_PROBE_RATE", 48_000)
                .try_into()
                .expect("sample rate fits u32"),
            frames: count("LEVIATHAN_SEANCE_PROBE_FRAMES", 96_000),
            warmup: count("LEVIATHAN_SEANCE_PROBE_WARMUP", 8192),
            runs: count("LEVIATHAN_SEANCE_PROBE_RUNS", 3),
            blocks: std::env::var("LEVIATHAN_SEANCE_PROBE_BLOCKS")
                .unwrap_or_else(|_| "64,128,256".into())
                .split(',')
                .map(|value| value.parse().expect("numeric comma-separated block sizes"))
                .collect(),
        };
        assert!((8_000..=384_000).contains(&cfg.rate));
        assert!(cfg.runs > 0 && !cfg.blocks.is_empty());
        assert!(cfg
            .blocks
            .iter()
            .all(|&block| block > 0 && block <= cfg.frames));
        assert!(!cfg.label.chars().any(char::is_whitespace));
        cfg
    }
}

fn graph(enabled: bool) -> PatchGraph {
    let mut graph = PatchGraph::default();
    graph.enabled = enabled;
    if !enabled {
        return graph;
    }
    let freeze = SeanceSlotConfig::Freeze {
        active: true,
        drift: 0.5,
    };
    let slots = [
        freeze,
        freeze,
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
    ];
    for i in 0..2 {
        let id = (i + 1) as u16;
        graph.nodes[i] = PatchNodeDef {
            id,
            pos: [0.0; 2],
            bypassed: false,
            run_mode: Default::default(),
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
    graph.node_count = 2;
    graph.cable_count = 6;
    assert!(graph.compile());
    graph
}

fn project(enabled: bool) -> Project {
    let mut pattern = Pattern {
        length: 16,
        ..Pattern::default()
    };
    for lane in 0..NUM_LANES {
        for row in 0..16 {
            pattern.lanes[lane][row] = NoteCell {
                active: true,
                midi: [48, 60, 55, 42, 67, 60, 45, 72][lane] + [0, 3, 7, 5][row % 4],
                velocity: 90 + (lane * 4) as u8,
                gate_fraction: 0.85,
                ..NoteCell::default()
            };
        }
    }
    let mut project = Project {
        bpm: 120.0,
        master_send: 0.12,
        delay_mode: Default::default(),
        bender_params: Default::default(),
        lane_mix: LaneMix::default(),
        lane_patches: [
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
        patterns: vec![pattern],
        selected_pattern: 0,
        chain: PatternChain::default(),
        samples: Default::default(),
        sample_regions: Default::default(),
        custom_shader: None,
        voice_calibration: false,
        instruments: Default::default(),
    };
    for lane in 0..NUM_LANES {
        project.lane_mix.channels[lane].0 = LaneChannel {
            level: 0.65,
            pan: 0.0,
            delay_send: 0.15,
            fx_send: 0.2,
        };
    }
    project.instruments.echo = echo::Params {
        echo_mix: 0.15,
        space_mix: 0.3,
        time: 0.4,
        ..echo::Params::default()
    };
    project.instruments.patch_studio =
        PatchSettings::from_graph(&graph(enabled), PatchLayoutMode::Off);
    project
}

struct Context {
    worker: RtAudioWorker,
    control: AudioControl,
    telemetry: rtrb::Consumer<AudioTelemetry>,
}

impl Context {
    fn new(rate: u32, enabled: bool) -> Self {
        let (tx, rx) = rtrb::RingBuffer::new(32);
        let (tel_tx, tel_rx) = rtrb::RingBuffer::new(64);
        let mut control = AudioControl::new(tx);
        let worker = RtAudioWorker::new(&Pattern::default(), f64::from(rate), rx, tel_tx, None);
        control.send(AudioCommand::ReplaceProject(Arc::new(
            AudioProject::prepare(&project(enabled), 1),
        )));
        control.send(AudioCommand::SetPlaying {
            playing: true,
            request: 1,
        });
        Self {
            worker,
            control,
            telemetry: tel_rx,
        }
    }

    fn drain_telemetry(&mut self) -> usize {
        let mut count = 0;
        while let Ok(snapshot) = self.telemetry.pop() {
            black_box(snapshot);
            count += 1;
        }
        count
    }
}

fn quantile_ns(sorted: &[u64], per_mille: usize) -> u64 {
    let rank = (per_mille * sorted.len())
        .div_ceil(1000)
        .clamp(1, sorted.len());
    sorted[rank - 1]
}

fn measure(cfg: &Config, run: usize, enabled: bool, block: usize, context: &mut Context) {
    let name = if enabled {
        "two_seance_4096_2freeze_scramble_bridge"
    } else {
        "disabled"
    };
    let count = cfg.frames / block;
    let frames = count * block;
    let warmup = cfg.warmup.div_ceil(block).max(1) * block;
    let mut durations = vec![0_u64; count];
    let mut buffer = vec![0.0_f32; block * 2];
    let mut received = 0;
    let mut commands = 0;
    let mut checksum = 0.0_f64;
    let mut energy = 0.0_f64;
    let mut finite = true;
    let startup = Instant::now();
    context
        .worker
        .render_output(&mut buffer, 2, false, |v| v, 0.0);
    let startup_us = startup.elapsed().as_secs_f64() * 1e6;
    assert_eq!(context.worker.patch_host.is_active(), enabled);
    assert_eq!(context.worker.patch_host.telemetry().runtime_error, None);
    received += context.drain_telemetry();
    for _ in 1..warmup / block {
        context
            .worker
            .render_output(&mut buffer, 2, false, |v| v, 0.0);
        received += context.drain_telemetry();
    }
    for (index, duration) in durations.iter_mut().enumerate() {
        // The UI-side enqueue is outside the timer. Applying the queued command
        // at begin_block is inside it. Keeping the value fixed isolates DSP work.
        if index % 32 == 0 {
            context.control.send(AudioCommand::SetMasterSend(0.12));
            commands += 1;
        }
        let start = Instant::now();
        context
            .worker
            .render_output(black_box(&mut buffer), 2, false, |v| v, 0.0);
        *duration = start.elapsed().as_nanos() as u64;
        // A consuming UI and output validation are outside the callback timer.
        received += context.drain_telemetry();
        for &sample in &buffer {
            finite &= sample.is_finite();
            checksum += f64::from(sample);
            energy += f64::from(sample) * f64::from(sample);
        }
    }
    assert!(
        finite && energy > 0.0,
        "callback must produce finite audible output"
    );
    assert!(
        received > 0 && commands > 0,
        "callback rings must be exercised"
    );
    let total_ns: u64 = durations.iter().sum();
    let over_budget = durations
        .iter()
        .filter(|&&ns| u128::from(ns) * u128::from(cfg.rate) > block as u128 * 1_000_000_000)
        .count();
    durations.sort_unstable();
    println!("measurement label={} scope=callback graph={name} run={run} rate={} block={block} frames={frames} warmup={warmup} blocks={count} budget_us={:.3} ns_per_frame={:.2} mean_us={:.3} p50_us={:.3} p90_us={:.3} p95_us={:.3} p99_us={:.3} p999_us={:.3} max_us={:.3} startup_us={startup_us:.3} over_budget={over_budget} allocs=unmeasured deallocs=unmeasured reallocs=unmeasured commands={commands} telemetry={received} checksum={checksum:.9} rms={:.9}",
        cfg.label,cfg.rate,block as f64*1e6/f64::from(cfg.rate),
        total_ns as f64/frames as f64,total_ns as f64/(1000*count) as f64,
        quantile_ns(&durations,500) as f64/1000.0,quantile_ns(&durations,900) as f64/1000.0,
        quantile_ns(&durations,950) as f64/1000.0,quantile_ns(&durations,990) as f64/1000.0,
        quantile_ns(&durations,999) as f64/1000.0,durations[count-1] as f64/1000.0,
        (energy/(frames*2) as f64).sqrt());
}

#[test]
#[ignore = "wall-clock callback probe; run explicitly in release mode without concurrent builds"]
fn callback_block_timings() {
    assert!(
        !cfg!(debug_assertions),
        "this timing probe requires --release"
    );
    let cfg = Config::read();
    println!("configuration label={} rate={} requested_frames={} warmup_frames={} runs={} scope=callback includes=render_output,command_ring,SongPlayer,six_active_lanes,PatchHost,master,scopes,telemetry excludes=CPAL,device_scheduling,MIDI_input,capture,shader_CV_channels allocations=unmeasured",cfg.label,cfg.rate,cfg.frames,cfg.warmup,cfg.runs);
    for run in 1..=cfg.runs {
        for enabled in [false, true] {
            for &block in &cfg.blocks {
                let rate = cfg.rate;
                let mut context = std::thread::Builder::new()
                    .name("callback-setup".into())
                    .stack_size(16 * 1024 * 1024)
                    .spawn(move || Box::new(Context::new(rate, enabled)))
                    .unwrap()
                    .join()
                    .unwrap();
                let cfg = cfg.clone();
                std::thread::Builder::new()
                    .name("callback-probe".into())
                    .stack_size(2 * 1024 * 1024)
                    .spawn(move || measure(&cfg, run, enabled, block, &mut context))
                    .unwrap()
                    .join()
                    .unwrap();
            }
        }
    }
}
