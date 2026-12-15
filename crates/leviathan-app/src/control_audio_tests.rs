//! Cross-component checks through the real command ring, sample driver and WAV exporter.
use super::*;
use crate::export::{ExportJob, ExportRequest, ExportSettings};
use crate::lane_mix::LaneMix;
use crate::patch_studio_ui::{PatchLayoutMode, PatchSettings};
use crate::visual_timeline::VisualSnapshot;
use crate::wav::WavEncoding;
use leviathan_core::control::{ControlCell, ControlLane, ControlOp, ControlSource, ControlTarget, RunMode};
use leviathan_dsp::patchbay::{PatchCable, PatchDest, PatchGraph, PatchModule, PatchSource};
use leviathan_dsp::MachineKind;

const FRAMES: usize = 48_000;

fn cell(op: ControlOp, value: f32, beats: f32) -> ControlCell {
    ControlCell { op, value, beats, ..Default::default() }
}

fn fixture() -> Project {
    let mut pattern = Pattern { length: 8, ..Pattern::default() };
    for row in [0, 4] {
        pattern.lanes[0][row] = NoteCell { active: true, midi: 55, velocity: 110, gate_fraction: 1.0, ..Default::default() };
    }
    let targets = [
        ControlTarget::Patch { node: 41, parameter: 0x100 },
        ControlTarget::Patch { node: 42, parameter: 0x2FF },
        ControlTarget::Voice { lane: 0, parameter: 0x703 },
        ControlTarget::Visual { parameter: 1 },
    ];
    for (lane, target) in pattern.controls.lanes.iter_mut().zip(targets) {
        *lane = ControlLane { enabled: true, target, source: ControlSource::Rows, ..Default::default() };
    }
    let aquifer = &mut pattern.controls.lanes[0].cells;
    aquifer[0] = cell(ControlOp::Set, 130.8128, 1.0);
    aquifer[1] = cell(ControlOp::Ramp, 261.6256, 0.5);
    aquifer[4] = cell(ControlOp::Return, 0.0, 1.0);
    aquifer[6] = cell(ControlOp::Reset, 0.0, 1.0);
    let av = &mut pattern.controls.lanes[1].cells;
    av[0] = cell(ControlOp::Set, 0.12, 1.0);
    av[2] = cell(ControlOp::Ramp, 0.3, 0.5);
    av[5] = cell(ControlOp::Return, 0.0, 1.0);
    let fm = &mut pattern.controls.lanes[2].cells;
    fm[0] = cell(ControlOp::Set, 12.0, 1.0);
    fm[2] = cell(ControlOp::Ramp, 100.0, 0.5);
    fm[4] = cell(ControlOp::Return, 0.0, 1.0);
    let visual = &mut pattern.controls.lanes[3].cells;
    visual[0] = cell(ControlOp::Set, 0.4, 1.0);
    visual[3] = cell(ControlOp::Ramp, 0.9, 0.5);
    visual[6] = cell(ControlOp::Reset, 0.0, 1.0);

    let mut graph = PatchGraph::default();
    graph.aux_gain = 0.18;
    graph.node_count = 2;
    graph.nodes[0].id = 41;
    graph.nodes[0].module = PatchModule::AquiferSwarm { params: Default::default() };
    graph.nodes[1].id = 42;
    graph.nodes[1].module = PatchModule::DualAvOsc { params: Default::default() };
    for node in &mut graph.nodes[..2] { node.run_mode = RunMode::Composition; }
    for index in 0..2 {
        graph.cables[index] = PatchCable {
            source: PatchSource::NodeOut { node_id: graph.nodes[index].id, port: 0 },
            dest: PatchDest::MasterAuxReturn,
        };
    }
    graph.cable_count = 2;
    let mut project = Project {
        bpm: 120.0, master_send: 0.0, delay_mode: Default::default(),
        bender_params: Default::default(), lane_mix: LaneMix::default(),
        lane_patches: leviathan_dsp::default_lane_patches(), patterns: vec![pattern],
        selected_pattern: 0, chain: PatternChain::default(), samples: Default::default(),
        sample_regions: Default::default(), custom_shader: None, voice_calibration: false,
        instruments: Default::default(),
    };
    project.lane_patches[0] = LanePatch::for_machine(MachineKind::FourOpFm);
    project.instruments.visual_mode = RunMode::Composition;
    project.instruments.patch_studio = PatchSettings::from_graph(&graph, PatchLayoutMode::RightSplit);
    project
}

fn worker_for(project: &Project, visual: bool) -> (AudioControl, RtAudioWorker) {
    let (send, receive) = rtrb::RingBuffer::new(8);
    let (telemetry, _receive_telemetry) = rtrb::RingBuffer::new(16);
    let mut audio = AudioControl::new(send);
    let worker = RtAudioWorker::new(&Pattern::default(), 48_000.0, receive, telemetry, None);
    if visual { audio.enable_visual_stream(); }
    let mut prepared = AudioProject::prepare(project, 1);
    // The program must arrive via the normal bulk-edit command, not just project install.
    prepared.patterns[0].controls = Default::default();
    audio.send(AudioCommand::ReplaceProject(Arc::new(prepared)));
    audio.send(AudioCommand::SetPattern { index: 0, pattern: Arc::new(project.patterns[0].clone()) });
    audio.send(AudioCommand::SetPlaying { playing: true, request: 1 });
    (audio, worker)
}

fn drain_visual(audio: &mut AudioControl, snapshots: &mut Vec<VisualSnapshot>) {
    if let Some(consumer) = audio.visual_stream() {
        while let Some(snapshot) = consumer.pop() { snapshots.push(snapshot); }
    }
}

#[test]
fn audio_worker_installs_and_renders_delay_and_esq1_on_a_small_stack() {
    let mut project = fixture();
    let mut graph = PatchGraph { node_count: 2, cable_count: 3, ..PatchGraph::default() };
    graph.nodes[0].id = 1;
    graph.nodes[0].module = PatchModule::Esq1Voice {
        patch: Default::default(),
        wave_scan_mode: false,
        bytebus_modes: false,
        performance: [0.0; 3],
    };
    graph.nodes[1].id = 2;
    graph.nodes[1].module = PatchModule::Delay { params: Default::default() };
    graph.cables[..3].copy_from_slice(&[
        PatchCable { source: PatchSource::LaneGate(0), dest: PatchDest::NodeIn { node_id: 1, port: 1 } },
        PatchCable { source: PatchSource::NodeOut { node_id: 1, port: 0 }, dest: PatchDest::NodeIn { node_id: 2, port: 0 } },
        PatchCable { source: PatchSource::NodeOut { node_id: 2, port: 0 }, dest: PatchDest::MasterAuxReturn },
    ]);
    assert!(graph.compile());
    project.instruments.patch_studio = PatchSettings::from_graph(&graph, PatchLayoutMode::Off);
    let project = Box::new(project);

    std::thread::Builder::new()
        .name("small-stack-audio-worker".into())
        .stack_size(crate::SMALL_STACK_BYTES)
        .spawn(move || {
            let (tx, rx) = rtrb::RingBuffer::new(8);
            let (tel_tx, _tel_rx) = rtrb::RingBuffer::new(8);
            let mut worker = RtAudioWorker::new(&project.patterns[0], 48_000.0, rx, tel_tx, None);
            let mut audio = AudioControl::new(tx);
            audio.send(AudioCommand::ReplaceProject(Arc::new(AudioProject::prepare(&project, 1))));
            audio.send(AudioCommand::SetPlaying { playing: true, request: 1 });
            let mut block = [0.0; 512];
            worker.render_output(&mut block, 2, false, |sample| sample, 0.0);
            assert_eq!(worker.generation, 1);
            assert!(worker.patch_host.is_active());
            assert_eq!(worker.patch_host.telemetry().runtime_error, None);
            assert!(block.iter().all(|sample| sample.is_finite()));
        })
        .unwrap()
        .join()
        .unwrap();
}

fn render(project: &Project, block_size: usize, visual: bool, drain_each_block: bool) -> (Vec<[f32; 2]>, Vec<VisualSnapshot>) {
    let (mut audio, mut worker) = worker_for(project, visual);
    let mut samples = vec![[0.0_f32; 2]; FRAMES];
    let mut snapshots = Vec::new();
    for block in samples.chunks_mut(block_size) {
        worker.render_output(block.as_flattened_mut(), 2, false, |sample| sample, 0.0);
        if drain_each_block { drain_visual(&mut audio, &mut snapshots); }
    }
    assert_eq!(worker.patterns[0].controls, project.patterns[0].controls);
    if let Some(consumer) = audio.visual_stream() { assert!(!consumer.overflowed(consumer.epoch())); }
    drain_visual(&mut audio, &mut snapshots);
    (samples, snapshots)
}

#[test]
fn saved_control_program_commands_match_live_block_sizes_and_float_wav() {
    let directory = std::env::temp_dir().join(format!("leviathan-control-audio-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("controls.leviathan.json");
    crate::project::save(&path, fixture()).unwrap();
    let project = crate::project::load(&path).unwrap();
    assert!(!project.patterns[0].controls.is_empty());
    let (one_sample, _) = render(&project, 1, false, false);
    let (odd_blocks, stalled) = render(&project, 127, true, false);
    let (large_blocks, drained) = render(&project, 1024, true, true);
    assert_eq!(one_sample, odd_blocks);
    assert_eq!(one_sample, large_blocks);
    assert!(one_sample.iter().flatten().all(|sample| sample.is_finite()));
    assert!(one_sample.iter().flatten().map(|sample| sample * sample).sum::<f32>() > 0.1);
    assert_eq!(stalled.len(), 60);
    assert_eq!(stalled.len(), drained.len());
    for (index, (after_stall, live)) in stalled.iter().zip(&drained).enumerate() {
        assert_eq!(after_stall.tick, index as u64);
        assert_eq!(after_stall.sample_position, index as u64 * 800);
        assert_eq!(after_stall.cv.controls, live.cv.controls);
        assert_eq!(after_stall.reset, live.reset);
        assert_eq!(after_stall.cv.sample_position, after_stall.sample_position);
    }
    assert!(stalled[45].reset, "the sample-timed visual Reset must survive a UI stall");
    let root_midpoint = stalled[15].cv.controls.apply(ControlTarget::Patch { node: 41, parameter: 0x100 }, 130.8128);
    assert!((root_midpoint - 196.2192).abs() < 0.001);

    let mut unsequenced = fixture();
    unsequenced.patterns[0].controls = Default::default();
    let (baseline, _) = render(&unsequenced, 127, false, false);
    let difference: f32 = one_sample.iter().zip(baseline).map(|(a, b)| (a[0] - b[0]).abs() + (a[1] - b[1]).abs()).sum();
    assert!(difference > 1.0, "named controls must materially change the rendered music");

    let destination = directory.join("controls.wav");
    ExportJob::start(project, false, ExportRequest {
        destination: destination.clone(),
        settings: ExportSettings { encoding: WavEncoding::Float32, tail_seconds: 0.0, ..ExportSettings::default() },
    }).unwrap().finish().unwrap();
    let bytes = std::fs::read(destination).unwrap();
    let data_start = bytes.len() - FRAMES * 8;
    assert_eq!(&bytes[data_start - 8..data_start - 4], b"data");
    for (index, bytes) in bytes[data_start..].chunks_exact(8).enumerate() {
        let pair = [f32::from_le_bytes(bytes[..4].try_into().unwrap()), f32::from_le_bytes(bytes[4..].try_into().unwrap())];
        assert_eq!(pair, one_sample[index], "WAV frame {index}");
    }
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn worker_visual_clock_holds_on_pause_and_restarts_in_a_new_epoch() {
    let (mut audio, mut worker) = worker_for(&fixture(), true);
    let mut block = vec![[0.0_f32; 2]; 1200];
    worker.render_output(block.as_flattened_mut(), 2, false, |sample| sample, 0.0);
    let mut snapshots = Vec::new();
    drain_visual(&mut audio, &mut snapshots);
    assert_eq!(snapshots.len(), 2);
    let epoch = snapshots[0].epoch;
    assert_eq!(snapshots[0].sample_position, 0);
    assert_eq!(snapshots[1].sample_position, 800);

    audio.send(AudioCommand::SetPlaying { playing: false, request: 2 });
    worker.render_output(block.as_flattened_mut(), 2, false, |sample| sample, 0.0);
    assert_eq!(audio.visual_stream().unwrap().pending(), 0);
    assert_eq!(audio.visual_stream().unwrap().epoch(), epoch);
    audio.send(AudioCommand::SetPlaying { playing: true, request: 3 });
    worker.render_output(&mut block[..800].as_flattened_mut(), 2, false, |sample| sample, 0.0);
    snapshots.clear();
    drain_visual(&mut audio, &mut snapshots);
    assert_eq!(snapshots.len(), 1);
    assert_eq!(snapshots[0].epoch, epoch);
    assert_eq!(snapshots[0].sample_position, 1600);

    audio.send(AudioCommand::Reset);
    worker.render_output(&mut block[..64].as_flattened_mut(), 2, false, |sample| sample, 0.0);
    snapshots.clear();
    drain_visual(&mut audio, &mut snapshots);
    assert_eq!(snapshots.len(), 1);
    assert_ne!(snapshots[0].epoch, epoch);
    assert_eq!(snapshots[0].tick, 0);
    assert_eq!(snapshots[0].sample_position, 0);
    assert!(!audio.visual_stream().unwrap().overflowed(snapshots[0].epoch));
}

#[test]
fn worker_visual_ticks_capture_effective_morph_analysis_and_optical_before_later_commands() {
    use leviathan_core::morph::MorphEntry;
    use leviathan_dsp::control::{OPTICAL_SLIT_X, OPTICAL_THRESHOLD};
    use leviathan_gpu::VisualUniforms;

    let mut project = fixture();
    project.instruments.audio_reactive = true;
    project.instruments.optical_reader.enabled = true;
    project.instruments.optical_reader.slit_spread = 0.07;
    for (index, parameter, value) in [(4, OPTICAL_SLIT_X, 0.2), (5, OPTICAL_THRESHOLD, 0.63)] {
        let lane = &mut project.patterns[0].controls.lanes[index];
        lane.enabled = true;
        lane.target = ControlTarget::Optical { parameter };
        lane.cells[0] = cell(ControlOp::Set, value, 1.0);
    }
    let morph = &mut project.instruments.performance_morph;
    morph.live_morph = 0.25;
    for (snapshot, zoom, slit_x) in [(0, 0.1, 0.75), (1, 0.9, 0.25)] {
        morph.snapshots[snapshot].entries = vec![
            MorphEntry { target: ControlTarget::Visual { parameter: 1 }, value: zoom, depth: 1.0 },
            MorphEntry { target: ControlTarget::Optical { parameter: OPTICAL_SLIT_X }, value: slit_x, depth: 1.0 },
        ];
    }
    let (mut audio, mut worker) = worker_for(&project, true);
    let mut block = vec![[0.0_f32; 2]; 1600];
    worker.render_output(block.as_flattened_mut(), 2, false, |sample| sample, 0.0);
    // Retain two original ticks while a subsequent host command installs a
    // different bank and disables audio reactivity.
    let mut later_bank = project.instruments.performance_morph.to_bank();
    later_bank.snapshots[0].entries[0].value = 0.8;
    later_bank.snapshots[0].entries[1].value = 0.4;
    audio.send(AudioCommand::SetMorphBank(Arc::new(later_bank)));
    audio.send(AudioCommand::SetAudioReactive(false));
    let mut later_optical = project.instruments.optical_reader;
    later_optical.slit_spread = 0.22;
    audio.send(AudioCommand::SetOpticalReader(later_optical.to_dsp_params()));
    worker.render_output(block[..800].as_flattened_mut(), 2, false, |sample| sample, 0.0);
    let mut snapshots = Vec::new();
    drain_visual(&mut audio, &mut snapshots);
    assert_eq!(snapshots.len(), 3);
    for (index, snapshot) in snapshots.iter().enumerate() {
        assert_eq!(snapshot.sample_position, index as u64 * 800);
        let mut uniforms = VisualUniforms::from_cv(&snapshot.cv, snapshot.tick as u32, 32, 18);
        snapshot.morph.apply(&mut uniforms);
        let expected_zoom = if index < 2 { 0.3 } else { 0.825 };
        assert!((uniforms.z_norm - expected_zoom).abs() < 1e-6, "tick {index}: {} != {expected_zoom}", uniforms.z_norm);
        let scan = snapshot.optical.unwrap();
        assert!((scan.slit_x - if index < 2 { 0.625 } else { 0.3625 }).abs() < 1e-6);
        assert_eq!(scan.threshold, 0.63);
        assert_eq!(scan.slit_spread, if index < 2 { 0.07 } else { 0.22 });
        assert_eq!(snapshot.audio.reactive, if index < 2 { 1.0 } else { 0.0 });
    }
    assert!(snapshots[1].audio.level > 0.0, "the retained analysis contains the rendered music");
    assert_eq!(snapshots[2].audio, leviathan_gpu::AudioUniforms::default());
}

#[test]
fn return_centre_x_lane_reaches_the_published_request() {
    use leviathan_dsp::control::RETURN_CENTRE_X;

    let mut project = fixture();
    project.instruments.shader_bus.route.lane = Some(0);
    project.instruments.optical_reader.enabled = true;
    project.instruments.audio_reactive = true;

    let lane_index = 4;
    project.patterns[0].controls.lanes[lane_index].enabled = true;
    project.patterns[0].controls.lanes[lane_index].target = ControlTarget::Optical { parameter: RETURN_CENTRE_X };
    project.patterns[0].controls.lanes[lane_index].cells[0] = cell(ControlOp::Set, 0.25, 1.0);

    let (_, mut worker) = worker_for(&project, false);
    let mut block = vec![[0.0_f32; 2]; 48000];

    let mut request = None;
    for chunk in block.chunks_mut(512) {
        worker.render_output(chunk.as_flattened_mut(), 2, false, |sample| sample, 0.0);
        if let Some(req) = worker.shader.status().request {
            request = Some(req);
            break;
        }
    }

    assert!(request.is_some(), "No shader request was published - ByteBus clock did not fire");
    let request = request.unwrap();

    let expected_x: u16 = ((0.25 * 65535.0) + 0.5) as u16;
    assert_eq!(request.centre[0], expected_x, "centre[0] should be {expected_x}");
    assert_eq!(request.centre[1], 32768, "centre[1] should be 32768 (default)");

    let mut project_no_lane = fixture();
    project_no_lane.instruments.shader_bus.route.lane = Some(0);
    project_no_lane.instruments.optical_reader.enabled = true;
    project_no_lane.instruments.audio_reactive = true;

    let (_, mut worker_no_lane) = worker_for(&project_no_lane, false);
    let mut block_no_lane = vec![[0.0_f32; 2]; 48000];

    let mut request_no_lane = None;
    for chunk in block_no_lane.chunks_mut(512) {
        worker_no_lane.render_output(chunk.as_flattened_mut(), 2, false, |sample| sample, 0.0);
        if let Some(req) = worker_no_lane.shader.status().request {
            request_no_lane = Some(req);
            break;
        }
    }

    assert!(request_no_lane.is_some(), "No shader request was published in control case");
    let request_no_lane = request_no_lane.unwrap();
    assert_eq!(request_no_lane.centre, [32768, 32768], "Control case should have default centre [32768, 32768]");
}

#[test]
fn return_threshold_offset_lane_changes_the_latched_word() {
    use leviathan_dsp::control::RETURN_THRESHOLD_OFFSET;

    let mut project = fixture();
    project.instruments.shader_bus.route.lane = Some(0);
    project.instruments.optical_reader.enabled = true;
    project.instruments.audio_reactive = true;

    let lane_index = 4;
    project.patterns[0].controls.lanes[lane_index].enabled = true;
    project.patterns[0].controls.lanes[lane_index].target = ControlTarget::Optical { parameter: RETURN_THRESHOLD_OFFSET };
    project.patterns[0].controls.lanes[lane_index].cells[0] = cell(ControlOp::Set, 0.6, 1.0);

    let (mut audio, mut worker) = worker_for(&project, false);
    let mut block = vec![[0.0_f32; 2]; 48000];

    let mut responded = None;
    for chunk in block.chunks_mut(512) {
        worker.render_output(chunk.as_flattened_mut(), 2, false, |sample| sample, 0.0);
        if let Some(req) = worker.shader.status().request.filter(|&r| Some(r) != responded) {
            responded = Some(req);
            audio.send(AudioCommand::ShaderReply(shader_bus::LumaReply {
                measures: Default::default(),
                request: req,
                wedges: [0.9; 8],
                rotation: 0,
            }));
        }
    }

    assert!(responded.is_some(), "No shader request was published - ByteBus clock did not fire");

    worker.drain_commands();

    let latched = worker.shader.frame();
    assert!(latched.is_some(), "No word was latched");
    let (_, latched_word) = latched.unwrap();
    assert_eq!(latched_word, 0x00, "With offset 0.6, threshold becomes 1.0, so wedges at 0.9 should not pass, word should be 0x00");

    let mut project_no_lane = fixture();
    project_no_lane.instruments.shader_bus.route.lane = Some(0);
    project_no_lane.instruments.optical_reader.enabled = true;
    project_no_lane.instruments.audio_reactive = true;

    let (mut audio_no_lane, mut worker_no_lane) = worker_for(&project_no_lane, false);
    let mut block_no_lane = vec![[0.0_f32; 2]; 48000];

    for chunk in block_no_lane.chunks_mut(512) {
        worker_no_lane.render_output(chunk.as_flattened_mut(), 2, false, |sample| sample, 0.0);
        if let Some(req) = worker_no_lane.shader.status().request {
            audio_no_lane.send(AudioCommand::ShaderReply(shader_bus::LumaReply {
                measures: Default::default(),
                request: req,
                wedges: [0.9; 8],
                rotation: 0,
            }));
        }
    }

    worker_no_lane.drain_commands();

    let latched_no_lane = worker_no_lane.shader.frame();
    assert!(latched_no_lane.is_some(), "No word was latched in control case");
    let (_, latched_word_no_lane) = latched_no_lane.unwrap();
    assert_eq!(latched_word_no_lane, 0xFF, "Without offset, threshold is default 0.44 (112/255), wedges at 0.9 should pass, word should be 0xFF");
}

#[test]
fn return_centre_follows_the_patch_base_when_no_lane() {
    let mut project = fixture();
    project.instruments.shader_bus.route.lane = Some(0);
    project.instruments.shader_bus.centre = [16384, 49152];
    project.instruments.optical_reader.enabled = true;
    project.instruments.audio_reactive = true;

    let (_, mut worker) = worker_for(&project, false);
    let mut block = vec![[0.0_f32; 2]; 48000];

    let mut request = None;
    for chunk in block.chunks_mut(512) {
        worker.render_output(chunk.as_flattened_mut(), 2, false, |sample| sample, 0.0);
        if let Some(req) = worker.shader.status().request {
            request = Some(req);
            break;
        }
    }

    assert!(request.is_some(), "No shader request was published - ByteBus clock did not fire");
    let request = request.unwrap();

    assert_eq!(request.centre, [16384, 49152], "centre should match the project's shader_bus.centre [16384, 49152]");
}

#[test]
fn linked_pattern_reads_bulk_edits_and_matches_float_export() {
    use leviathan_core::phrase::{Phrase, Slice};
    let mut project = fixture();
    let original = render(&project, 127, false, false).0;
    project.patterns.push(project.patterns[0].clone());
    for (i, lane) in project.patterns[0].controls.lanes.iter_mut().take(4).enumerate() {
        lane.cells.fill(ControlCell::default());
        lane.phrase = Some(Phrase::new(Slice { pattern: 1, lane: i as u8, start: 0, length: 8 }));
    }
    let bytes = crate::project::encode(project).unwrap();
    let mut project = crate::project::decode(&bytes).unwrap();
    assert_eq!(render(&project, 251, false, false).0, original);

    // A single command for the unplayed source must update the consumer.
    let (mut audio, mut worker) = worker_for(&project, false);
    project.patterns[1].controls.lanes[0].cells[0].value = 440.;
    audio.send(AudioCommand::SetPattern { index: 1, pattern: Arc::new(project.patterns[1].clone()) });
    let mut live = vec![[0.0_f32; 2]; FRAMES];
    for block in live.chunks_mut(97) {
        worker.render_output(block.as_flattened_mut(), 2, false, |sample| sample, 0.0);
    }
    assert!(live != original);
    assert!(live == render(&project, 128, false, false).0);
    let path = std::env::temp_dir().join(format!("leviathan-phrases-{}.wav", std::process::id()));
    ExportJob::start(project, false, ExportRequest {
        destination: path.clone(),
        settings: ExportSettings { encoding: WavEncoding::Float32, tail_seconds: 0., ..Default::default() },
    }).unwrap().finish().unwrap();
    let bytes = std::fs::read(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    for (sample, encoded) in live.as_flattened().iter().zip(bytes[bytes.len()-FRAMES*8..].chunks_exact(4)) {
        assert_eq!(sample.to_le_bytes().as_slice(), encoded);
    }
}

#[test]
fn mix_bus_roundtrip_live_edit_and_float_bundle_agree() {
    let mut project = fixture();
    let baseline = render(&project, 127, false, false).0;
    let buses = &mut project.lane_mix.mix_buses;
    buses.routes[0] = 1;
    buses.sends[0] = [0.7, 0.4];
    buses.strips[0].level = 0.6;
    buses.strips[0].drive.0.mix = 0.3;
    buses.strips[1].print_stem = false;
    buses.strips[4].balance = 0.25;
    buses.strips[5].dynamics.0.high_pass.enabled = true;
    // Group A level, delay send, delay return level and Echo/BEND balance.
    for (lane, (parameter, start, end)) in project.patterns[0].controls.lanes[4..].iter_mut()
        .zip([(0x8a0, 0., 0.95), (0x8a2, 0.2, 0.8), (0x8b0, 1., 0.25), (0x8b3, -0.5, 0.5)])
    {
        *lane = ControlLane { enabled: true, target: ControlTarget::Master { parameter },
            source: ControlSource::Rows, ..Default::default() };
        lane.cells[0] = cell(ControlOp::Set, start, 1.);
        lane.cells[1] = cell(ControlOp::Ramp, end, 0.5);
        lane.cells[5] = cell(ControlOp::Return, 0., 1.);
    }
    assert!(baseline == render(&project, 97, false, false).0);
    let (mut audio, mut worker) = worker_for(&project, false);
    project.lane_mix.mix_buses.enabled = true;
    let settings = project.lane_mix.mix_buses.settings();
    audio.send(AudioCommand::SetMixBuses(settings));
    let mut live = vec![[0.0_f32; 2]; FRAMES];
    for block in live.chunks_mut(123) {
        worker.render_output(block.as_flattened_mut(), 2, false, |sample| sample, 0.0);
    }
    assert!(live != baseline);
    let bytes = crate::project::encode(project).unwrap();
    let mut bad: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    bad["mix_buses"]["routes"][0] = 5.into();
    assert!(crate::project::decode(&serde_json::to_vec(&bad).unwrap()).is_err());
    let project = crate::project::decode(&bytes).unwrap();
    assert_eq!(settings, project.lane_mix.mix_buses.settings());
    assert!(live == render(&project, 251, false, false).0);

    let path = std::env::temp_dir().join(format!("leviathan-buses-{}", std::process::id()));
    ExportJob::start(project, false, ExportRequest {
        destination: path.clone(),
        settings: ExportSettings { stems: true, encoding: WavEncoding::Float32,
            tail_seconds: 0., ..Default::default() },
    }).unwrap().finish().unwrap();
    let manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(path.join("stems.json")).unwrap()).unwrap();
    assert!(manifest["mix_buses"]["groups"][1].is_null());
    assert!(!path.join("group_b.wav").exists());
    let master = std::fs::read(path.join("master.wav")).unwrap();
    for (v, b) in live.as_flattened().iter().zip(master[master.len()-FRAMES*8..].chunks_exact(4)) {
        assert_eq!(&v.to_le_bytes()[..], b);
    }
    for name in ["group_a.wav", "delay_return.wav", "fx_return.wav"] {
        let data = std::fs::read(path.join(name)).unwrap();
        assert_eq!(data.len(), master.len());
        if name == "group_a.wav" {
            let samples = &data[data.len()-FRAMES*8..];
            // The first row holds the group at zero while the FM note plays.
            assert!(samples[..1024*8].chunks_exact(4)
                .all(|b| f32::from_le_bytes(b.try_into().unwrap()) == 0.));
        }
        assert!(data[data.len()-FRAMES*8..].chunks_exact(4)
            .any(|b| f32::from_le_bytes(b.try_into().unwrap()).abs() > 1e-6), "{name}");
    }
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn convolution_project_live_stem_and_kernel_retention() {
    use crate::convolution;
    let mut project = fixture();
    let buses = &mut project.lane_mix.mix_buses;
    buses.enabled = true;
    buses.routes[0] = 3;
    buses.ir_sends[2] = 0.5;
    buses.ir_return.solo = true;
    let ir = crate::capture::Take::new(48000, vec![[16000, -8000], [0, 0]]).unwrap();
    project.instruments.impulse = Some(ir.clone());
    let bytes = crate::project::encode(project).unwrap();
    let project = crate::project::decode(&bytes).unwrap();
    assert_eq!(project.instruments.impulse.as_ref().unwrap().frames, ir.frames);
    let (mut audio, mut worker) = worker_for(&project, false);
    let kernel = convolution::prepare(Some(&ir), 48000).unwrap();
    let weak = Arc::downgrade(&kernel);
    audio.send(AudioCommand::SetConvolution(Some(kernel)));
    let mut live = vec![[0.0_f32; 2]; FRAMES];
    for block in live.chunks_mut(127) {
        worker.render_output(block.as_flattened_mut(), 2, false, |sample| sample, 0.0);
    }
    audio.flush();
    assert!(weak.strong_count() >= 2);
    audio.send(AudioCommand::SetConvolution(None));
    worker.drain_commands();
    assert!(weak.upgrade().is_some());
    audio.flush();
    assert!(weak.upgrade().is_none());

    let path = std::env::temp_dir().join(format!("leviathan-conv-{}", std::process::id()));
    ExportJob::start(project, false, ExportRequest {
        destination: path.clone(),
        settings: ExportSettings { stems: true, encoding: WavEncoding::Float32,
            tail_seconds: 0., ..Default::default() },
    }).unwrap().finish().unwrap();
    let manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(path.join("stems.json")).unwrap()).unwrap();
    assert_eq!(manifest["mix_buses"]["convolution_latency_frames"], 512);
    let master = std::fs::read(path.join("master.wav")).unwrap();
    let stem = std::fs::read(path.join("convolution_return.wav")).unwrap();
    assert_eq!(stem.len(), master.len());
    let wet = &stem[stem.len() - FRAMES * 8..];
    assert!(wet[..512 * 8].chunks_exact(4).all(|b| f32::from_le_bytes(b.try_into().unwrap()) == 0.));
    assert!(wet.chunks_exact(4).any(|b| f32::from_le_bytes(b.try_into().unwrap()).abs() > 1e-6));
    for (v, b) in live.as_flattened().iter().zip(master[master.len()-FRAMES*8..].chunks_exact(4)) {
        assert_eq!(v.to_le_bytes().as_slice(), b);
    }
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn rhythmic_gain_round_trips_and_matches_live_and_export() {
    use leviathan_dsp::rhythmic_gain::Shape;
    let mut project = fixture();
    project.lane_mix.mix_buses.enabled = true;
    project.lane_mix.mix_buses.routes[0] = 2;
    let dry = render(&project, 127, false, false).0;
    let legacy = crate::project::encode(project).unwrap();
    let mut document: serde_json::Value = serde_json::from_slice(&legacy).unwrap();
    assert!(document["mix_buses"]["strips"][1].get("shape").is_none());
    assert!(document["mix_buses"]["strips"][1].get("resonators").is_none());
    assert!(document["mix_buses"]["strips"][1].get("eq").is_none());
    assert!(document["mix_buses"]["strips"][1].get("insert_mix").is_none());
    let mut project = crate::project::decode(&legacy).unwrap();
    let shape = Shape { ticks: 8, offset: 0.25, ..Shape::EXCHANGE };
    project.lane_mix.mix_buses.strips[1].shape = shape;
    let lane = &mut project.patterns[0].controls.lanes[4];
    lane.enabled = true;
    lane.target = ControlTarget::Master { parameter: 0x8bb };
    lane.cells[2] = cell(ControlOp::Ramp, 0.1, 0.5);
    lane.cells[6] = cell(ControlOp::Return, 0., 1.);
    let bytes = crate::project::encode(project).unwrap();
    document = serde_json::from_slice(&bytes).unwrap();
    document["mix_buses"]["strips"][1]["shape"]["ticks"] = 0.into();
    assert!(crate::project::decode(&serde_json::to_vec(&document).unwrap()).is_err());
    let project = crate::project::decode(&bytes).unwrap();
    assert_eq!(project.lane_mix.mix_buses.strips[1].shape, shape);
    check_strip_render(project, dry, "duck");
}

#[test]
fn tuned_resonators_round_trip_and_match_live_and_export() {
    use leviathan_dsp::resonators::Bank;
    let mut project = fixture();
    project.lane_mix.mix_buses.enabled = true;
    project.lane_mix.mix_buses.routes[0] = 2;
    let dry = render(&project, 127, false, false).0;
    let mut bank = Bank::EXCHANGE;
    bank.hz[0] = 220.;
    bank.decay_ms[3] = 1400.;
    project.lane_mix.mix_buses.strips[1].resonators = bank;
    let lane = &mut project.patterns[0].controls.lanes[4];
    lane.enabled = true;
    lane.target = ControlTarget::Master { parameter: 0x8c2 };
    lane.cells[2] = cell(ControlOp::Ramp, 0.25, 0.5);
    lane.cells[6] = cell(ControlOp::Return, 0., 1.);
    let bytes = crate::project::encode(project).unwrap();
    let mut document: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    document["mix_buses"]["strips"][1]["resonators"]["decay_ms"][3] = 0.into();
    assert!(crate::project::decode(&serde_json::to_vec(&document).unwrap()).is_err());
    let project = crate::project::decode(&bytes).unwrap();
    assert_eq!(project.lane_mix.mix_buses.strips[1].resonators, bank);
    check_strip_render(project, dry, "ring");
}

fn check_strip_render(project: Project, dry: Vec<[f32; 2]>, effect: &str) {
    let live = render(&project, 97, false, false).0;
    assert_ne!(live, dry);
    assert_eq!(live, render(&project, 512, false, false).0);
    let path = std::env::temp_dir().join(format!("leviathan-{effect}-{}.wav", std::process::id()));
    ExportJob::start(project, false, ExportRequest {
        destination: path.clone(),
        settings: ExportSettings { encoding: WavEncoding::Float32, tail_seconds: 0., ..Default::default() },
    }).unwrap().finish().unwrap();
    let data = std::fs::read(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    for (v, b) in live.as_flattened().iter().zip(data[data.len()-FRAMES*8..].chunks_exact(4)) {
        assert_eq!(v.to_le_bytes().as_slice(), b);
    }
}

#[test]
fn parallel_eq_round_trips_and_matches_live_and_export() {
    let mut project = fixture();
    project.lane_mix.mix_buses.enabled = true;
    project.lane_mix.mix_buses.routes[0] = 2;
    let dry = render(&project, 127, false, false).0;
    let strip = &mut project.lane_mix.mix_buses.strips[1];
    strip.eq.enabled = true;
    strip.eq.bands[2].hz = 522.;
    strip.eq.bands[2].gain_db = -6.5;
    strip.eq.bands[2].q = 8.;
    strip.insert_mix = 0.35;
    let expected = *strip;
    let lane = &mut project.patterns[0].controls.lanes[4];
    lane.enabled = true;
    lane.target = ControlTarget::Master { parameter: 0x8c9 };
    lane.cells[2] = cell(ControlOp::Ramp, 1., 0.5);
    lane.cells[6] = cell(ControlOp::Return, 0., 1.);
    let bytes = crate::project::encode(project).unwrap();
    let mut doc: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    doc["mix_buses"]["strips"][1]["eq"]["bands"][2]["q"] = 0.into();
    assert!(crate::project::decode(&serde_json::to_vec(&doc).unwrap()).is_err());
    let project = crate::project::decode(&bytes).unwrap();
    assert_eq!(project.lane_mix.mix_buses.strips[1], expected);
    check_strip_render(project, dry, "parallel-eq");
}

#[test]
fn picture_brightness_drives_morph_on_the_next_pulse() {
    let mut project = fixture();
    let patch = &mut project.instruments.shader_bus;
    patch.route.lane = Some(0);
    patch.mapping.source = shader_bus::image_control::Source::Brightness;
    patch.mapping.morph = 100;
    let bytes = crate::project::encode(project).unwrap();
    let project = crate::project::decode(&bytes).unwrap();
    let (mut audio, mut worker) = worker_for(&project, false);
    let mut block = [0.0; 512];
    worker.render_output(&mut block, 2, false, |s|s, 0.0);
    let request = worker.shader.status().request.unwrap();
    let probe = shader_bus::Probe { request, rotation: 0 };
    let grid = [0.75; shader_bus::LUMA_GRID_W * shader_bus::LUMA_GRID_H];
    audio.send(AudioCommand::ShaderReply(probe.luma_reply_from_grid(&grid, 640, 360)));
    assert!(worker.shader.frame().is_none());
    for _ in 0..48 {
        worker.render_output(&mut block, 2, false, |s|s, 0.0);
        if worker.shader.frame().is_some() {break;}
    }
    assert_eq!(worker.shader.frame(), Some((0, 191)));
    assert!((worker.last_effective_morph - 191.0/255.0).abs() < 1e-5);
}
