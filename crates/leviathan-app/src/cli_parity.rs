use std::fs;
use std::path::Path;

use leviathan_core::control::{ControlOp, ControlSource, ControlTarget, RunMode, MAX_CONTROL_LANES};
use leviathan_core::morph::{MAX_MORPH_SNAPSHOTS, MAX_SNAPSHOT_TARGETS};
use leviathan_core::{
    FillCondition, PlaybackRate, MAX_CHAIN_ENTRIES, NUM_LANES, ROWS_PER_PATTERN, SOUND_PARAMS,
};
use leviathan_dsp::control::{PARAMETERS, PERFORMANCE_MORPH, VOICE_MACRO_BASE};
use leviathan_dsp::lane_fx::InsertKind;
use leviathan_dsp::sampler::{EXTENDED_BANKS, EXTENDED_FRAMES, MAX_WAVE_LEN};
use leviathan_dsp::{DelayMode, MachineKind, MACHINE_SPECS};
use leviathan_gpu::visual_control::VISUAL_PARAMETERS;
use serde::Serialize;
use serde_json::{json, Value};

use crate::export::{estimate_duration_seconds, ExportSettings, ExportSource};
use crate::project::{self, Project, PATTERN_BANK_CAPACITY};
use crate::wav::WavEncoding;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CliOutcome {
    LaunchGui,
    Exit(i32),
}

#[derive(Clone, Debug, Serialize)]
pub struct Diagnostic {
    pub path: String,
    pub code: &'static str,
    pub message: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct ValidationReport {
    pub ok: bool,
    pub errors: Vec<Diagnostic>,
    pub warnings: Vec<Diagnostic>,
    pub infos: Vec<Diagnostic>,
}

#[derive(Clone, Debug, Serialize)]
pub struct AudioStats {
    pub duration_s: f64,
    pub sample_rate: u32,
    pub channels: u16,
    pub frames: usize,
    pub peak_linear: f64,
    pub peak_dbfs: f64,
    pub rms_dbfs: f64,
    pub dc_offset: f64,
    pub clipped_samples: usize,
}

/// Patch Studio: every module the palette offers (its saved JSON with the palette's settings, and its ports), the
/// cable endpoints with their signal kinds, the lane return modes and the graph limits.
fn patch_catalog() -> Value {
    use leviathan_dsp::patchbay::{
        PatchDest, PatchGraph, PatchSource, SignalKind, MAX_PATCH_CABLES, MAX_PATCH_NODES,
    };
    use crate::patch_studio_ui::{palette_modules, StoredDest, StoredModule, StoredSource};
    let kind = |k: SignalKind| match k {
        SignalKind::Audio => "audio",
        SignalKind::Cv => "cv",
        SignalKind::Gate => "gate",
        SignalKind::ByteBus => "byte_bus",
    };
    let ports = |list: &[(&str, SignalKind)]| -> Vec<Value> {
        list.iter().map(|(name, k)| json!({ "name": name, "kind": kind(*k) })).collect()
    };
    let modules: Vec<Value> = palette_modules()
        .into_iter()
        .map(|(group, label, module)| {
            let stored = serde_json::to_value(StoredModule::from(module)).unwrap_or(Value::Null);
            json!({
                "group": group,
                "label": label,
                "type": stored["type"].clone(),
                "inputs": ports(module.input_ports()),
                "outputs": ports(module.output_ports()),
                "module": stored,
            })
        })
        .collect();
    let graph = PatchGraph::default();
    let sources: Vec<Value> = [
        PatchSource::LaneAudio(0), PatchSource::LanePitch(0), PatchSource::LaneGate(0), PatchSource::LaneVel(0),
        PatchSource::TransportClock, PatchSource::TransportReset, PatchSource::TransportRun, PatchSource::TransportFill,
        PatchSource::TrackerByteBus, PatchSource::ShaderReturn, PatchSource::AutomationZ, PatchSource::AutomationRoll,
        PatchSource::AutomationFeedback, PatchSource::KitAudio, PatchSource::NodeOut { node_id: 1, port: 0 },
    ]
    .into_iter()
    .map(|s| json!({ "source": StoredSource::from(s), "kind": graph.source_kind(s).map_or("the output port's kind", kind) }))
    .collect();
    let dests: Vec<Value> = [
        PatchDest::NodeIn { node_id: 1, port: 0 }, PatchDest::LaneAudioReturn(0), PatchDest::LanePitchMod(0),
        PatchDest::LaneGateOverride(0), PatchDest::LaneByteBus(0), PatchDest::MasterAuxReturn,
    ]
    .into_iter()
    .map(|d| json!({ "dest": StoredDest::from(d), "kind": graph.dest_kind(d).map_or("the input port's kind", kind) }))
    .collect();
    json!({
        "modules": modules,
        "sources": sources,
        "dests": dests,
        "lane_return_modes": ["auto", "sum", "replace"],
        "max_nodes": MAX_PATCH_NODES,
        "max_cables": MAX_PATCH_CABLES,
    })
}

pub fn build_catalog(section: Option<&str>) -> Result<Value, String> {
    let machines: Vec<Value> = MACHINE_SPECS
        .iter()
        .map(|spec| {
            let params: Vec<Value> = spec
                .params
                .iter()
                .enumerate()
                .map(|(idx, p)| {
                    json!({
                        "idx": idx,
                        "label": p.name,
                        "default": p.default,
                    })
                })
                .collect();
            json!({
                "id": spec.id,
                "slug": spec.slug,
                "badge": spec.badge,
                "name": spec.name,
                "params": params,
            })
        })
        .collect();

    let mut controls: Vec<Value> = PARAMETERS
        .iter()
        .map(|d| {
            let group = match d.id {
                0x001..=0x008 => "voice_macro",
                0x100..=0x1FF => "patch_aquifer",
                0x200..=0x2FF => "patch_dual_av",
                0x300..=0x3FF => "patch_ans",
                0x400..=0x4FF => "voice_jungle",
                0x500..=0x5FF => "voice_membrane",
                0x600..=0x6FF => "voice_beater",
                0x700..=0x7FF => "voice_native_fm",
                0x800..=0x80F => "mixer",
                0x810..=0x81F => "lane_insert",
                0x820..=0x82F => "master",
                0x830..=0x83F => "optical",
                0x840..=0x84F => "performance",
                0x850..=0x85B => "mixer_eq",
                0x860..=0x862 => "drive",
                0x870..=0x872 => "echo_drive",
                0x880..=0x885 => "patch_seance",
                0x890..=0x895 => "patch_delay",
                0x8A0..=0x8CE => "mix_buses",
                0x900..=0x9FF => "patch_pickup_looper",
                0xB00..=0xBFF => "voice_esq1",
                0xC00..=0xCFF => "voice_cz5000",
                0xD00..=0xDFF => "patch_mn3209_chorus",
                _ => "other",
            };
            json!({
                "id_hex": format!("0x{:03X}", d.id),
                "id": d.id,
                "key": d.key,
                "name": d.name,
                "group": group,
                "unit": d.unit,
                "min": d.min,
                "max": d.max,
                "default": d.default,
            })
        })
        .collect();

    controls.push(json!({
        "id_hex": "0x000", "id": 0, "key": "visual.reset", "name": "Reset feedback",
        "group": "visual", "scalar": false, "operations": [ControlOp::Reset],
    }));
    for vp in VISUAL_PARAMETERS {
        controls.push(json!({
            "id_hex": format!("0x{:03X}", vp.id),
            "id": vp.id,
            "key": format!("visual.{}", vp.id),
            "name": vp.label,
            "group": "visual",
            "unit": vp.unit,
            "min": vp.min,
            "max": vp.max,
        }));
    }

    let fx = json!({
        "kinds": ["off", "chorus", "phaser", "ring_mod"],
        "params": [
            { "name": "mix", "min": 0.0, "max": 1.0, "default": 0.5 },
            { "name": "rate", "min": 0.0, "max": 1.0, "default": 0.3 },
            { "name": "depth", "min": 0.0, "max": 1.0, "default": 0.5 },
            { "name": "tone", "min": 0.0, "max": 1.0, "default": 0.5 },
        ],
    });

    let morph = json!({
        "snapshots": MAX_MORPH_SNAPSHOTS,
        "max_targets_per_snapshot": MAX_SNAPSHOT_TARGETS,
        "fader_range": [0.0, 1.0],
        "midi_cc_range": [0, 127],
        "timeline_control_target": ControlTarget::Performance { parameter: PERFORMANCE_MORPH },
        "target_domains": ["voice", "mixer", "lane_insert", "master", "optical", "visual", "patch"],
        "json_path": "instruments.performance_morph",
    });

    let optical = json!({
        "modes": ["slit", "contour_xy", "hybrid"],
        "json_path": "instruments.optical_reader",
        "params": {
            "gain": [0.0, 1.0],
            "scan_hz": [20.0, 440.0],
            "tone_hz": [250.0, 8000.0],
            "slit_x": [0.0, 1.0],
            "slit_spread": [0.0, 0.45],
            "threshold": [0.05, 0.95],
        },
    });

    let lane_indices = format!("0..{}", NUM_LANES - 1);
    let enums = json!({
        "rate": [
            PlaybackRate::Quarter,
            PlaybackRate::Half,
            PlaybackRate::OneX,
            PlaybackRate::TwoX,
            PlaybackRate::FourX,
            PlaybackRate::EightX,
        ],
        "fill": [
            FillCondition::Always,
            FillCondition::WhenFill,
            FillCondition::WhenNoFill,
        ],
        "delay_mode": ["slapback", "long_ping_pong"],
        "insert_kind": ["off", "chorus", "phaser", "ring_mod"],
        "lane_input": ["instrument", "capture", { "lane": lane_indices }],
        "byte_lookup": ["identity", "invert", "square", "fold"],
        "sampler_window": ["off", "trim", "slices4", "slices8", "slices16"],
        "optical_mode": ["slit", "contour_xy", "hybrid"],
        "run_mode": [RunMode::Free, RunMode::Composition],
        "echo_sync": ["free", "transport", "byte_bus"],
        "esp_mode": ["off", "rate336", "rate224", "rate128"],
        "modulation_shape": leviathan_core::modulation::ModulationShape::ALL,
        "control_op": [
            ControlOp::Empty,
            ControlOp::Set,
            ControlOp::Ramp,
            ControlOp::Lfo,
            ControlOp::Return,
            ControlOp::Trigger,
            ControlOp::Reset,
        ],
        "control_source": [
            ControlSource::Rows,
            ControlSource::Notes(0),
        ],
        "control_target_variants": [
            ControlTarget::None,
            { "visual": { "parameter": "u16" } },
            { "patch": { "node": "u16", "parameter": "u16" } },
            { "voice": { "lane": lane_indices, "parameter": "u16" } },
            { "mixer": { "lane": lane_indices, "parameter": "0x800..=0x803, 0x850..=0x85B, 0x860..=0x862" } },
            { "lane_insert": { "lane": lane_indices, "parameter": "0x810..=0x813" } },
            { "master": { "parameter": "0x820..=0x825, 0x850..=0x85B, 0x860..=0x862, 0x870..=0x872, 0x8A0..=0x8CE" } },
            { "optical": { "parameter": "0x830..=0x835" } },
            { "performance": { "parameter": "0x840..=0x842" } },
        ],
    });

    let limits = json!({
        "lanes": NUM_LANES,
        "rows_per_pattern": ROWS_PER_PATTERN,
        "sound_params_per_lane": SOUND_PARAMS,
        "max_patterns": PATTERN_BANK_CAPACITY,
        "max_chain": MAX_CHAIN_ENTRIES,
        "bpm_range": [40.0, 240.0],
        "swing_range": [0.5, 0.75],
        "max_wave_len": MAX_WAVE_LEN,
        "extended_sampler_banks": EXTENDED_BANKS,
        "extended_sampler_max_frames": EXTENDED_FRAMES,
        "control_lanes_per_pattern": MAX_CONTROL_LANES,
        "morph_snapshots": MAX_MORPH_SNAPSHOTS,
        "morph_targets_per_snapshot": MAX_SNAPSHOT_TARGETS,
        "voice_macro_base": VOICE_MACRO_BASE,
    });

    let quirks = json!([
        "ControlLane.enabled defaults to false; set enabled: true for control automation to fire.",
        "instruments.visual_mode selects free/composition. Composition and visual Reset were introduced in project version 4; visual targets reject Trigger.",
        "Voice macro IDs are 0x001..=0x008 (LanePatch.params[0..8]); 0x000 is reserved for Trigger/Reset actions.",
        "Optional CZ tracker layers live in instruments.cz.extensions[lane] and are disabled by default. Named Cxx lane controls do not enable the extension; enable it explicitly in saved settings.",
        "CZ-5000 node modes are poly8_normal, tone_mix4_stack, key_split and multi8_polyrhythm. Multi is eight pulse-divided slots with explicit track_transpose, not stored note phrases.",
        "PlaybackRate ('OneX') and FillCondition ('Always') are PascalCase; delay_mode/insert_kind/optical_mode/control_op are snake_case.",
        "Legacy P2 lock mask bit-2 on machines 0..=6 sweeps tonal/filter character; check p2_lock_coverage in --inspect.",
        "SubBass notes below MIDI 36 lose fundamental energy under high-pass filtering; keep bass fundamentals >= MIDI 36.",
        "Keep lane level sum <= 4.5 and bender_params.decay <= 0.62 to avoid master saturation and runaway tail buildup.",
    ]);

    match section {
        None => Ok(json!({
            "schema_version": 3,
            "machines": machines,
            "enums": enums,
            "controls": controls,
            "fx": fx,
            "morph": morph,
            "optical": optical,
            "limits": limits,
            "quirks": quirks,
            "patch": patch_catalog(),
        })),
        Some("machines") => Ok(json!({ "schema_version": 3, "machines": machines })),
        Some("enums") => Ok(json!({ "schema_version": 3, "enums": enums })),
        Some("controls" | "params") => Ok(json!({ "schema_version": 3, "controls": controls })),
        Some("fx") => Ok(json!({ "schema_version": 3, "fx": fx })),
        Some("morph") => Ok(json!({ "schema_version": 3, "morph": morph })),
        Some("optical") => Ok(json!({ "schema_version": 3, "optical": optical })),
        Some("limits") => Ok(json!({ "schema_version": 3, "limits": limits })),
        Some("quirks") => Ok(json!({ "schema_version": 3, "quirks": quirks })),
        Some("patch") => Ok(json!({ "schema_version": 3, "patch": patch_catalog() })),
        Some(other) => Err(format!(
            "Unknown --section {other:?} (expected one of: machines, params, controls, fx, morph, optical, enums, limits, quirks, patch)"
        )),
    }
}

pub fn collect_warnings(project: &Project) -> Vec<Diagnostic> {
    collect_warnings_for_lanes(project, NUM_LANES)
}

fn warn_sampler_ties(project: &Project, warnings: &mut Vec<Diagnostic>) {
    use leviathan_core::rack_routing::LaneInput;
    use leviathan_dsp::sampler::{window_bank, ExtendedMemory, SamplerWindow, NUM_BANKS, ROM_WAVE_LEN};

    let settings = &project.instruments;
    let mode = settings.sampler_window;
    if mode == SamplerWindow::Off || settings.note_gates.enabled {
        return;
    }
    let extended = settings.active_extended_sampler();
    let bank_count = extended.map_or(NUM_BANKS, ExtendedMemory::bank_count);

    for (pattern_index, pattern) in project.patterns.iter().enumerate() {
        for (lane, notes) in pattern.lanes.iter().enumerate() {
            if settings.routing.inputs[lane] != LaneInput::Instrument || settings.jungle.grain(lane) {
                continue;
            }
            let patch = &project.lane_patches[lane];
            let window = |note: &leviathan_core::NoteCell| {
                if !note.active || note.probability == 0 || note.retrig != 1 || note.micro_offset != 0
                    || MachineKind::from_patch_and_lock(patch, &note.lock) != MachineKind::VarSampler
                {
                    return None;
                }
                let lock = patch.resolve_lock(&note.lock);
                let index = window_bank(&lock, bank_count);
                let frames = if let Some(extended) = extended {
                    let bank = extended.bank(index)?;
                    bank.region.frames(bank.pcm.len()).len()
                } else {
                    let frames = project.samples[index].as_ref().map_or(ROM_WAVE_LEN, |sample| sample.samples.len());
                    project.sample_regions[index].frames(frames).len()
                };
                Some(mode.range(frames, leviathan_dsp::lock_param(&lock, 4, 0.0),
                    leviathan_dsp::lock_param(&lock, 5, 0.85)))
            };
            for (row, pair) in notes[..pattern.length.min(ROWS_PER_PATTERN)].windows(2).enumerate() {
                let [previous, next] = &pair[..] else { continue; };
                if previous.gate_fraction != 1.0
                    || (previous.fill != next.fill && previous.fill != FillCondition::Always && next.fill != FillCondition::Always)
                {
                    continue;
                }
                if let (Some(a), Some(b)) = (window(previous), window(next)) {
                    if a != b {
                        warnings.push(Diagnostic {
                            path: format!("patterns[{pattern_index}].lanes[{lane}]"),
                            code: "sampler_window_tie",
                            message: format!(
                                "Pattern {pattern_index}, lane {}, rows {row:02X}–{:02X} tie across different sampler windows. Lower the first gate or enable note retriggering.",
                                lane + 1, row + 1
                            ),
                        });
                    }
                }
            }
        }
    }
}

fn collect_warnings_for_lanes(project: &Project, lane_count: usize) -> Vec<Diagnostic> {
    let mut warnings = Vec::new();
    if let Some(clips) = &project.instruments.clip_lanes {
        warnings.extend(clips.tempo_warnings(project.bpm).map(|(path, message)| Diagnostic {
            path,
            code: "clip_tempo_mismatch",
            message,
        }));
    }
    if project.instruments.optical_reader.enabled {
        warnings.push(Diagnostic {
            path: "instruments.optical_reader.enabled".into(),
            code: "live_optical_export_unavailable",
            message: crate::export::LIVE_OPTICAL_EXPORT_MESSAGE.into(),
        });
    }
    let channels = project.lane_mix.dsp_channels();
    let audible_mask = project.lane_mix.audible_mask();

    let level_sum: f32 = (0..lane_count)
        .filter(|&l| audible_mask & (1 << l) != 0)
        .map(|l| channels[l].level)
        .sum();
    if level_sum > 4.5 {
        warnings.push(Diagnostic {
            path: "lane_mix".into(),
            code: "high_level_sum",
            message: format!("Audible lane level sum is {level_sum:.2} (> 4.5); risk of master clipping"),
        });
    }

    if project.bender_params.decay > 0.62 {
        warnings.push(Diagnostic {
            path: "bender_params.decay".into(),
            code: "high_bend_decay",
            message: format!(
                "bender_params.decay is {:.2} (> 0.62); long tail buildup possible",
                project.bender_params.decay
            ),
        });
    }
    if project.bender_params.freeze {
        warnings.push(Diagnostic {
            path: "bender_params.freeze".into(),
            code: "bend_frozen",
            message: "bender_params.freeze is true at project start".into(),
        });
    }
    if project.custom_shader.is_some() {
        warnings.push(Diagnostic {
            path: "custom_shader".into(),
            code: "custom_shader_present",
            message: "Project embeds a custom WGSL shader".into(),
        });
    }

    use leviathan_dsp::patch_delay::MAX_DELAY_SECONDS;
    use leviathan_dsp::patchbay::PatchModule;
    let patch = &project.instruments.patch_studio;
    if patch.enabled {
        for (index, node) in patch.nodes.iter().enumerate() {
            if let PatchModule::Delay { params } = PatchModule::from(node.module.clone()) {
                let seconds = params.requested_seconds(project.bpm);
                if seconds > MAX_DELAY_SECONDS && !node.bypassed {
                    warnings.push(Diagnostic {
                        path: format!("instruments.patch_studio.nodes[{index}].module.params.beats"),
                        code: "delay_time_clamped",
                        message: format!(
                            "Delay #{} requests {:.3} s at {:.3} BPM. Its time is clamped to {:.0} s.",
                            node.id, seconds, project.bpm, MAX_DELAY_SECONDS,
                        ),
                    });
                }
            }
        }
    }

    for lane in 0..lane_count {
        let is_clip = project.instruments.clip_lanes.as_ref().is_some_and(|clips| clips.has_lane(lane));
        let mut active_notes = 0usize;
        let mut sub_min_midi = u8::MAX;
        let mut sub_notes = 0usize;
        let mut p2_sensitive_notes = 0usize;
        let mut p2_sensitive_locked = 0usize;
        let mut sub_slug = "";
        let mut p2_slug = "";
        for pattern in &project.patterns {
            for cell in pattern.lanes[lane].iter().take(pattern.length) {
                if cell.active {
                    active_notes += 1;
                    if is_clip { continue; }
                    let eff = MachineKind::from_patch_and_lock(&project.lane_patches[lane], &cell.lock);
                    if matches!(eff, MachineKind::SubBass | MachineKind::Bass) {
                        sub_notes += 1;
                        if cell.midi < sub_min_midi {
                            sub_min_midi = cell.midi;
                            sub_slug = eff.slug();
                        }
                    }
                    if matches!(eff, MachineKind::SubBass | MachineKind::NoiseWash) {
                        p2_sensitive_notes += 1;
                        if p2_slug.is_empty() {
                            p2_slug = eff.slug();
                        }
                        if cell.lock.mask & (1 << 2) != 0 {
                            p2_sensitive_locked += 1;
                        }
                    }
                }
            }
        }
        let muted = audible_mask & (1 << lane) == 0;
        if active_notes > 0 && (muted || channels[lane].level <= 0.001) {
            warnings.push(Diagnostic {
                path: format!("lanes[{lane}]"),
                code: "silent_lane_with_notes",
                message: format!("Lane {lane} has {active_notes} active notes but is muted or at zero level"),
            });
        }
        if sub_notes > 0 && sub_min_midi < 36 {
            warnings.push(Diagnostic {
                path: format!("lanes[{lane}]"),
                code: "sub_below_midi_36",
                message: format!(
                    "Lane {lane} ({sub_slug}) reaches MIDI {sub_min_midi} (< 36); low fundamentals attenuate under HPF",
                ),
            });
        }
        if p2_sensitive_notes > 0 && p2_sensitive_locked == 0 {
            warnings.push(Diagnostic {
                path: format!("lanes[{lane}]"),
                code: "unlocked_p2",
                message: format!(
                    "Lane {lane} ({p2_slug}) has no P2 (bit-2) step locks across {p2_sensitive_notes} notes",
                ),
            });
        }
    }

    warn_sampler_ties(project, &mut warnings);
    warnings
}

pub fn validate_project_file(path: &Path) -> Result<ValidationReport, String> {
    if !path.exists() {
        return Err(format!("Project file not found: {}", path.display()));
    }
    match project::load_for_validation(path) {
        Ok((proj, lane_count, padded, unknown_keys)) => {
            let mut errors = Vec::new();
            let graph = proj.instruments.patch_studio.to_graph();
            if !graph.is_empty() {
                if let Err(err) = leviathan_dsp::patchbay::validate_runtime(&graph) {
                    errors.push(Diagnostic {
                        path: "instruments.patch_studio".into(),
                        code: "invalid_patch_graph",
                        message: crate::patch_studio_ui::describe_runtime_error(&graph, &err),
                    });
                }
            }
            let mut warnings = collect_warnings_for_lanes(&proj, lane_count);
            warnings.extend(unknown_keys.into_iter().map(|path| Diagnostic {
                path,
                code: "unknown_top_level_key",
                message: "Unknown top-level project key".into(),
            }));
            Ok(ValidationReport {
                ok: errors.is_empty(),
                errors,
                warnings,
                infos: padded.into_iter().map(|array| Diagnostic {
                    path: array.path,
                    code: "padded_array",
                    message: format!("Padded {} entries to {}", array.actual, array.full),
                }).collect(),
            })
        }
        Err(message) => Ok(ValidationReport {
            ok: false,
            errors: vec![Diagnostic {
                path: "$".into(),
                code: "load_error",
                message,
            }],
            warnings: Vec::new(),
            infos: Vec::new(),
        }),
    }
}

pub fn inspect_project(project: &Project) -> Value {
    let source = if project.chain.as_slice().is_empty() {
        ExportSource::Pattern
    } else {
        ExportSource::Chain
    };
    let settings = ExportSettings {
        source,
        ..ExportSettings::default()
    };
    let est_duration_s = estimate_duration_seconds(project, settings)
        .map(|s| (s * 100.0).round() / 100.0)
        .unwrap_or(0.0);

    let channels = project.lane_mix.dsp_channels();
    let audible_mask = project.lane_mix.audible_mask();

    let lanes: Vec<Value> = (0..NUM_LANES)
        .map(|lane| {
            let mut active_notes = 0usize;
            let mut min_midi = u8::MAX;
            let mut max_midi = 0u8;
            let mut p2_locked = 0usize;
            let mut step_machines: Vec<&'static str> = Vec::new();
            for pattern in &project.patterns {
                for cell in pattern.lanes[lane].iter().take(pattern.length) {
                    if cell.active {
                        active_notes += 1;
                        min_midi = min_midi.min(cell.midi);
                        max_midi = max_midi.max(cell.midi);
                        let eff_slug =
                            MachineKind::from_patch_and_lock(&project.lane_patches[lane], &cell.lock)
                                .slug();
                        if !step_machines.contains(&eff_slug) {
                            step_machines.push(eff_slug);
                        }
                        if cell.lock.mask & (1 << 2) != 0 {
                            p2_locked += 1;
                        }
                    }
                }
            }
            let midi_range = if active_notes > 0 {
                json!([min_midi, max_midi])
            } else {
                Value::Null
            };
            let ins = project.instruments.lane_inserts[lane];
            let insert_val = if ins.kind == InsertKind::Off {
                Value::Null
            } else {
                json!({
                    "kind": match ins.kind {
                        InsertKind::Off => "off",
                        InsertKind::Chorus => "chorus",
                        InsertKind::Phaser => "phaser",
                        InsertKind::RingMod => "ring_mod",
                    },
                    "mix": ins.mix,
                    "rate": ins.rate,
                    "depth": ins.depth,
                    "tone": ins.tone,
                })
            };
            let ch = channels[lane];
            json!({
                "lane": lane,
                "machine": project.lane_patches[lane].machine.slug(),
                "step_machines": step_machines,
                "level": ch.level,
                "pan": ch.pan,
                "delay_send": ch.delay_send,
                "fx_send": ch.fx_send,
                "audible": audible_mask & (1 << lane) != 0,
                "routing": project.instruments.routing.inputs[lane],
                "insert": insert_val,
                "active_notes": active_notes,
                "midi_range": midi_range,
                "p2_lock_coverage": if active_notes > 0 {
                    (p2_locked as f64 / active_notes as f64 * 100.0).round() / 100.0
                } else {
                    0.0
                },
            })
        })
        .collect();

    let mut morph_driven_by_lane = false;
    let patterns: Vec<Value> = project
        .patterns
        .iter()
        .enumerate()
        .map(|(idx, pat)| {
            let note_counts: [usize; NUM_LANES] = std::array::from_fn(|l| {
                pat.lanes[l].iter().take(pat.length).filter(|c| c.active).count()
            });
            let control_lanes: Vec<Value> = pat
                .controls
                .lanes
                .iter()
                .enumerate()
                .filter(|(_, cl)| cl.enabled || cl.target != ControlTarget::None)
                .map(|(cidx, cl)| {
                    if cl.enabled
                        && cl.target
                            == (ControlTarget::Performance {
                                parameter: PERFORMANCE_MORPH,
                            })
                    {
                        morph_driven_by_lane = true;
                    }
                    let mut active_steps = 0usize;
                    let mut min_v = f32::INFINITY;
                    let mut max_v = f32::NEG_INFINITY;
                    for cell in cl.cells.iter().take(pat.length) {
                        if cell.op != ControlOp::Empty {
                            active_steps += 1;
                            if let Some([min, max]) = cell.value_range() {
                                min_v = min_v.min(min);
                                max_v = max_v.max(max);
                            }
                        }
                    }
                    json!({
                        "idx": cidx,
                        "enabled": cl.enabled,
                        "target": cl.target,
                        "target_label": crate::morph_ui::describe_target(cl.target, &project.lane_patches),
                        "source": cl.source,
                        "active_steps": active_steps,
                        "value_range": if min_v.is_finite() { json!([min_v, max_v]) } else { Value::Null },
                    })
                })
                .collect();
            json!({
                "idx": idx,
                "length": pat.length,
                "rate": pat.rate,
                "swing": pat.swing,
                "note_counts": note_counts,
                "control_lanes": control_lanes,
            })
        })
        .collect();

    let morph_cfg = &project.instruments.performance_morph;
    let active_snapshots: Vec<Value> = morph_cfg
        .snapshots
        .iter()
        .enumerate()
        .filter(|(_, s)| !s.entries.is_empty() || !s.name.is_empty())
        .map(|(i, s)| {
            json!({
                "idx": i,
                "name": s.name,
                "entries": s.entries.len(),
            })
        })
        .collect();

    let legacy_banks_used: Vec<usize> = project
        .samples
        .iter()
        .enumerate()
        .filter_map(|(i, s)| s.as_ref().map(|_| i))
        .collect();
    let extended_banks: Vec<Value> = project
        .instruments
        .extended_sampler
        .as_deref()
        .map(|ext| {
            ext.banks
                .iter()
                .enumerate()
                .filter_map(|(i, b)| {
                    b.as_ref().map(|wav| {
                        let r = ext.regions[i];
                        json!({
                            "idx": i,
                            "name": wav.name,
                            "frames": wav.samples.len(),
                            "sr": wav.original_sr,
                            "trim": [r.trim_start, r.trim_end],
                            "looped": r.loop_enabled,
                        })
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let delay_mode = match project.delay_mode {
        DelayMode::Slapback => "slapback",
        DelayMode::LongPingPong => "long_ping_pong",
    };

    json!({
        "meta": {
            "bpm": project.bpm,
            "selected_pattern": project.selected_pattern,
            "chain": project.chain.as_slice(),
            "chain_settings": (0..project.chain.as_slice().len())
                .filter_map(|i| project.chain.entry_overrides(i)).collect::<Vec<_>>(),
            "chain_passes": project.chain.passes().count(),
            "est_duration_s": est_duration_s,
            "voice_calibration": project.voice_calibration,
            "master_send": project.master_send,
            "delay_mode": delay_mode,
            "bender_params": {
                "shift_norm": project.bender_params.shift_norm,
                "feedback": project.bender_params.feedback,
                "decay": project.bender_params.decay,
                "freeze": project.bender_params.freeze,
            },
        },
        "lanes": lanes,
        "patterns": patterns,
        "morph": {
            "active_a": morph_cfg.active_a,
            "active_b": morph_cfg.active_b,
            "live_morph": morph_cfg.live_morph,
            "midi_cc": morph_cfg.midi_cc,
            "active_snapshots": active_snapshots,
            "driven_by_control_lane": morph_driven_by_lane,
        },
        "optical": {
            "enabled": project.instruments.optical_reader.enabled,
            "mode": project.instruments.optical_reader.mode,
            "gain": project.instruments.optical_reader.gain,
            "scan_hz": project.instruments.optical_reader.scan_hz,
            "tone_hz": project.instruments.optical_reader.tone_hz,
        },
        "samples": {
            "legacy_banks_used": legacy_banks_used,
            "extended_banks": extended_banks,
        },
        "eq_response_db": {
            "sample_rate": settings.sample_rate,
            "bands_hz": leviathan_dsp::audio_analysis::PROBE_BAND_HZ,
            "taps": crate::probes::eq_curves(project.instruments.mixer_eq, settings.sample_rate),
        },
        "warnings": collect_warnings(project),
    })
}

pub fn format_inspect_summary(inspect: &Value) -> String {
    let mut out = String::new();
    if let Some(curves) = inspect["eq_response_db"]["taps"].as_object().filter(|curves| !curves.is_empty()) {
        out.push_str(&format!("EQ bands (Hz): {}\n", inspect["eq_response_db"]["bands_hz"]));
        for (tap, curve) in curves {
            out.push_str(&format!("EQ {tap} (dB): {curve}\n"));
        }
    }
    let meta = &inspect["meta"];
    out.push_str(&format!(
        "BPM: {} | Duration: ~{}s | Delay: {} | Master Send: {:.2}\n",
        meta["bpm"],
        meta["est_duration_s"],
        meta["delay_mode"],
        meta["master_send"].as_f64().unwrap_or(0.0),
    ));
    if let Some(lanes) = inspect["lanes"].as_array() {
        out.push_str("Lanes:\n");
        for l in lanes {
            let base = l["machine"].as_str().unwrap_or("?");
            let display_machine = match l["step_machines"].as_array() {
                Some(list) if !list.is_empty() => {
                    let slugs: Vec<&str> = list.iter().filter_map(|v| v.as_str()).collect();
                    if slugs.len() == 1 && slugs[0] == base {
                        base.to_string()
                    } else {
                        slugs.join("+")
                    }
                }
                _ => base.to_string(),
            };
            out.push_str(&format!(
                "  L{} {:12} lvl={:.2} pan={:+.2} notes={} midi={} insert={}\n",
                l["lane"].as_u64().unwrap_or(0) + 1,
                display_machine,
                l["level"].as_f64().unwrap_or(0.0),
                l["pan"].as_f64().unwrap_or(0.0),
                l["active_notes"].as_u64().unwrap_or(0),
                l["midi_range"],
                l["insert"]["kind"].as_str().unwrap_or("off"),
            ));
        }
    }
    if let Some(warnings) = inspect["warnings"].as_array() {
        if !warnings.is_empty() {
            out.push_str(&format!("Warnings ({}):\n", warnings.len()));
            for w in warnings {
                out.push_str(&format!(
                    "  - [{}] {}: {}\n",
                    w["code"].as_str().unwrap_or("warn"),
                    w["path"].as_str().unwrap_or("$"),
                    w["message"].as_str().unwrap_or("")
                ));
            }
        }
    }
    out
}

/// Compute quick loudness/peak/DC/clip stats from a rendered WAV file (PCM16, PCM24 or Float32).
pub fn compute_wav_stats(wav_path: &Path) -> Result<AudioStats, String> {
    let bytes = fs::read(wav_path)
        .map_err(|e| format!("Failed to read WAV {}: {e}", wav_path.display()))?;
    // Parse RIFF/WAVE headers emitted by the stereo exporter.
    if bytes.len() >= 44 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WAVE" {
        let format_tag = u16::from_le_bytes([bytes[20], bytes[21]]);
        let channels = u16::from_le_bytes([bytes[22], bytes[23]]);
        let sample_rate = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]);
        let bits = u16::from_le_bytes([bytes[34], bytes[35]]);
        if let Some(data_pos) = find_data_chunk(&bytes) {
            let data = &bytes[data_pos..];
            let mut sum = 0.0_f64;
            let mut sum_sq = 0.0_f64;
            let mut peak = 0.0_f64;
            let mut clipped = 0usize;
            let mut count = 0usize;

            if format_tag == 3 && bits == 32 {
                for chunk in data.chunks_exact(4) {
                    let s = f64::from(f32::from_le_bytes(chunk.try_into().unwrap()));
                    let s = if s.is_finite() { s } else { 0.0 };
                    let a = s.abs();
                    if a > peak { peak = a; }
                    if a >= 0.9999 { clipped += 1; }
                    sum += s;
                    sum_sq += s * s;
                    count += 1;
                }
            } else if format_tag == 1 && matches!(bits, 16 | 24) {
                let scale = 1_i32 << (bits - 1);
                for chunk in data.chunks_exact(usize::from(bits / 8)) {
                    let raw = if bits == 16 {
                        i32::from(i16::from_le_bytes(chunk.try_into().unwrap()))
                    } else {
                        i32::from_le_bytes([0, chunk[0], chunk[1], chunk[2]]) >> 8
                    };
                    let s = f64::from(raw) / f64::from(scale);
                    let a = s.abs();
                    if a > peak { peak = a; }
                    if raw == scale - 1 || raw == -scale { clipped += 1; }
                    sum += s;
                    sum_sq += s * s;
                    count += 1;
                }
            }

            if count > 0 && channels > 0 && sample_rate > 0 {
                let frames = count / usize::from(channels);
                let rms = (sum_sq / count as f64).sqrt();
                let to_db = |v: f64| if v > 1e-12 { 20.0 * v.log10() } else { -120.0 };
                return Ok(AudioStats {
                    duration_s: frames as f64 / f64::from(sample_rate),
                    sample_rate,
                    channels,
                    frames,
                    peak_linear: peak,
                    peak_dbfs: to_db(peak),
                    rms_dbfs: to_db(rms),
                    dc_offset: sum / count as f64,
                    clipped_samples: clipped,
                });
            }
        }
    }

    Err(format!(
        "Unsupported WAV layout for stats in {}",
        wav_path.display()
    ))
}

fn find_data_chunk(bytes: &[u8]) -> Option<usize> {
    let mut pos = 12;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().ok()?) as usize;
        if id == b"data" {
            return Some(pos + 8);
        }
        pos = pos.saturating_add(8).saturating_add(size);
        if size % 2 == 1 {
            pos = pos.saturating_add(1);
        }
    }
    None
}

pub fn parse_render_wav_encoding(flag: &str) -> Option<WavEncoding> {
    match flag {
        "--pcm24" => Some(WavEncoding::Pcm24),
        "--pcm16" => Some(WavEncoding::Pcm16),
        "--float32" => Some(WavEncoding::Float32),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use leviathan_dsp::MACHINE_COUNT;

    #[test]
    fn catalog_exposes_all_machines_controls_and_sections() {
        let full = build_catalog(None).unwrap();
        assert_eq!(full["schema_version"], 3);
        let machines = full["machines"].as_array().unwrap();
        assert_eq!(machines.len(), MACHINE_COUNT);
        assert_eq!(machines[23]["slug"], "sid");
        assert!(full["controls"].as_array().unwrap().iter().any(|c| c["id"] == 0x840));
        assert!(full["controls"].as_array().unwrap().iter().any(|c| c["group"] == "visual"));
        assert!(full["controls"].as_array().unwrap().iter().any(|c|
            c["key"] == "visual.reset" && c["id"] == 0 && c["operations"][0] == "reset"));
        let delay_ids: Vec<_> = full["controls"].as_array().unwrap().iter()
            .filter(|control| control["group"] == "patch_delay")
            .map(|control| control["id"].as_u64().unwrap())
            .collect();
        assert_eq!(delay_ids, (0x890..=0x895).collect::<Vec<_>>());
        let bus_ids: Vec<_> = full["controls"].as_array().unwrap().iter()
            .filter(|control| control["group"] == "mix_buses")
            .map(|control| control["id"].as_u64().unwrap())
            .collect();
        assert_eq!(bus_ids, (0x8A0..=0x8CE).collect::<Vec<_>>());
        assert_eq!(full["enums"]["run_mode"], json!(["free", "composition"]));

        let sec = build_catalog(Some("morph")).unwrap();
        assert_eq!(sec["morph"]["snapshots"], MAX_MORPH_SNAPSHOTS);
        let parsed_target: ControlTarget =
            serde_json::from_value(sec["morph"]["timeline_control_target"].clone()).unwrap();
        assert_eq!(
            parsed_target,
            ControlTarget::Performance { parameter: PERFORMANCE_MORPH }
        );
        assert!(build_catalog(Some("bogus")).is_err());
    }

    #[test]
    fn delay_project_round_trip_defaults_and_clamp_diagnostics() {
        use leviathan_dsp::patch_delay::{DelayParams, DelayTimeMode};
        use leviathan_dsp::patchbay::PatchModule;

        let demo = include_bytes!("../../../examples/delay-triplets-demo.leviathan.json");
        let project = project::decode(demo).unwrap();
        let original = project.instruments.patch_studio.clone();
        let reopened = project::decode(&project::encode(project).unwrap()).unwrap();
        assert_eq!(reopened.instruments.patch_studio, original);

        let mut json: Value = serde_json::from_slice(demo).unwrap();
        let nodes = &mut json["instruments"]["patch_studio"]["nodes"];
        nodes[0]["module"] = json!({"type": "delay"});
        nodes[1]["module"] = json!({"type": "delay", "params": {"time_mode": "ms", "ms": 1.5}});
        let omitted = project::decode(&serde_json::to_vec(&json).unwrap()).unwrap();
        let graph = omitted.instruments.patch_studio.to_graph();
        assert_eq!(graph.nodes[0].module, PatchModule::Delay { params: DelayParams::default() });
        assert_eq!(graph.nodes[1].module, PatchModule::Delay { params: DelayParams {
            time_mode: DelayTimeMode::Ms, ms: 1.5, ..DelayParams::default()
        }});

        let path = std::env::temp_dir().join(format!("leviathan-delay-validation-{}.json", std::process::id()));
        json["instruments"]["patch_studio"]["nodes"][0]["module"]["params"] = json!({"beats": 16});
        let bytes = serde_json::to_vec(&json).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        let report = validate_project_file(&path).unwrap();
        assert!(report.ok);
        assert!(report.warnings.iter().any(|w| w.code == "delay_time_clamped" && w.message.contains("clamped to 4 s")));
        let summary = inspect_project(&project::decode(&bytes).unwrap());
        assert!(summary["warnings"].as_array().unwrap().iter().any(|w| w["code"] == "delay_time_clamped"));

        let patch = &mut json["instruments"]["patch_studio"];
        patch["next_node_id"] = json!(6);
        let nodes = patch["nodes"].as_array_mut().unwrap();
        for node in nodes.iter_mut() {
            node["module"] = json!({"type": "delay"});
        }
        nodes.push(json!({"id": 5, "pos": [0, 0], "module": {"type": "delay"}}));
        std::fs::write(&path, serde_json::to_vec(&json).unwrap()).unwrap();
        let report = validate_project_file(&path).unwrap();
        assert!(!report.ok);
        assert!(report.errors.iter().any(|e| e.message.contains("up to 4 Delay modules")));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn validate_and_inspect_report_clean_json_and_warnings() {
        let dir = std::env::temp_dir().join(format!("leviathan-cli-parity-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("test.leviathan.json");

        let mut proj = Project {
            bpm: 132.0,
            master_send: 0.25,
            delay_mode: DelayMode::default(),
            bender_params: leviathan_dsp::BenderParams {
                decay: 0.85,
                ..Default::default()
            },
            lane_mix: crate::lane_mix::LaneMix::default(),
            lane_patches: leviathan_dsp::default_lane_patches(),
            patterns: crate::starter_pattern_bank(),
            selected_pattern: 0,
            chain: leviathan_core::PatternChain::default(),
            samples: core::array::from_fn(|_| None),
            sample_regions: [leviathan_dsp::sampler::SampleRegion::default(); leviathan_dsp::sampler::NUM_BANKS],
            custom_shader: None,
            voice_calibration: false,
            instruments: project::InstrumentSettings::default(),
        };
        proj.patterns[0].length = 16;
        project::save(&path, proj).unwrap();

        let report = validate_project_file(&path).unwrap();
        assert!(report.ok, "expected valid project: {:?}", report.errors);
        assert!(report.warnings.iter().any(|w| w.code == "high_bend_decay"));

        let loaded = project::load(&path).unwrap();
        let inspected = inspect_project(&loaded);
        assert_eq!(inspected["lanes"].as_array().unwrap().len(), NUM_LANES);
        let rendered_json = serde_json::to_string(&inspected).unwrap();
        assert!(rendered_json.len() < 4096, "inspect JSON too large: {}", rendered_json.len());
        assert!(format_inspect_summary(&inspected).contains("BPM:"));

        let mut short: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let pattern = &mut short["patterns"][0];
        pattern["automation"].as_array_mut().unwrap().truncate(10);
        pattern["controls"] = json!({ "lanes": [{ "cells": [{ "op": "set", "value": 0.5 }] }] });
        short["lane_dynamic"] = json!({});
        short["lane_dynamics"] = json!([{}, {}, {}, {}, {}, {}]);
        fs::write(&path, serde_json::to_vec(&short).unwrap()).unwrap();
        let report = validate_project_file(&path).unwrap();
        assert!(report.ok);
        let unknown: Vec<_> = report.warnings.iter()
            .filter(|entry| entry.code == "unknown_top_level_key")
            .map(|entry| entry.path.as_str())
            .collect();
        assert_eq!(unknown, ["lane_dynamic"]);
        let paths: Vec<_> = report.infos.iter().map(|entry| entry.path.as_str()).collect();
        assert_eq!(paths, ["patterns[0].automation", "patterns[0].controls.lanes", "patterns[0].controls.lanes[0].cells"]);
        let loaded = project::load(&path).unwrap();
        assert_eq!(loaded.patterns[0].automation[10], leviathan_core::AutomationRow::default());
        assert_eq!(loaded.patterns[0].controls.lanes[1], leviathan_core::control::ControlLane::default());
        assert_eq!(loaded.patterns[0].controls.lanes[0].cells[1], leviathan_core::control::ControlCell::default());

        let mut too_many = short.clone();
        let row = too_many["patterns"][0]["automation"][0].clone();
        too_many["patterns"][0]["automation"] = json!(vec![row; 65]);
        let error = project::decode(&serde_json::to_vec(&too_many).unwrap()).err().expect("oversize array");
        assert!(error.contains("automation with at most 64"), "{error}");
        let mut too_many = short.clone();
        too_many["patterns"][0]["controls"]["lanes"] = json!(vec![json!({}); 9]);
        let error = project::decode(&serde_json::to_vec(&too_many).unwrap()).err().expect("oversize array");
        assert!(error.contains("controls.lanes with at most 8"), "{error}");
        short["patterns"][0]["controls"]["lanes"][0]["cells"] = json!(vec![json!({}); 65]);
        let error = project::decode(&serde_json::to_vec(&short).unwrap()).err().expect("oversize array");
        assert!(error.contains("controls.lanes[].cells with at most 64"), "{error}");

        short["patterns"][0]["controls"] = json!({});
        let mut tied = project::decode(&serde_json::to_vec(&short).unwrap()).unwrap();
        tied.instruments.sampler_window = leviathan_dsp::sampler::SamplerWindow::Slices4;
        for row in 0..2 {
            let cell = &mut tied.patterns[0].lanes[0][row];
            cell.active = true;
            cell.gate_fraction = 1.0;
            cell.lock.machine = MachineKind::VarSampler as i16;
            cell.lock.mask = 1 << 4;
            cell.lock.values[4] = row as f32 * 0.25;
        }
        project::save(&path, tied).unwrap();
        let report = validate_project_file(&path).unwrap();
        let tie = report.warnings.iter().find(|w| w.code == "sampler_window_tie").unwrap();
        assert_eq!(tie.path, "patterns[0].lanes[0]");
        assert!(tie.message.contains("lane 1, rows 00–01"));
        let mut tied = project::load(&path).unwrap();
        let inspected = inspect_project(&tied);
        assert!(format_inspect_summary(&inspected).contains("sampler_window_tie"));
        tied.instruments.note_gates.enabled = true;
        assert!(!collect_warnings(&tied).iter().any(|w| w.code == "sampler_window_tie"));

        // Invalid JSON produces ok=false with structured error.
        fs::write(&path, b"{ not valid json").unwrap();
        let bad = validate_project_file(&path).unwrap();
        assert!(!bad.ok);
        assert!(!bad.errors.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cli_reports_argument_errors_without_usage() {
        for (args, expected) in [
            (&["--render-wav", "project.json", "out.wav", "--stems"][..],
                "--stems needs an output folder, got out.wav"),
            (&["--render-wav", "project.json", "--stems", "out.wav"],
                "--stems needs an output folder, got out.wav"),
            (&["--export-heavy", "--starter", "out.wav"],
                "--export-heavy needs an output folder, got out.wav"),
            (&["--inspect", "--summary"], "--inspect requires a project file"),
            (&["--catalog", "--section", "--pretty"], "--section requires a section name"),
            (&["--render-wav", "project.json", "out.wav", "--rate", "fast"], "Invalid --rate \"fast\""),
        ] {
            assert_eq!(crate::try_run_cli(args.iter().map(|arg| (*arg).to_owned())).unwrap_err(), expected);
        }
    }

    #[test]
    fn cli_end_to_end_validate_exit_codes_and_float32_wav_stats_work() {
        let dir = std::env::temp_dir().join(format!("leviathan-cli-e2e-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let proj_path = dir.join("score.leviathan.json");
        let wav_path = dir.join("out.wav");
        let stats_path = dir.join("stats.json");

        let mut proj = Project {
            bpm: 132.0,
            master_send: 0.2,
            delay_mode: DelayMode::default(),
            bender_params: leviathan_dsp::BenderParams::default(),
            lane_mix: crate::lane_mix::LaneMix::default(),
            lane_patches: leviathan_dsp::default_lane_patches(),
            patterns: crate::starter_pattern_bank(),
            selected_pattern: 0,
            chain: leviathan_core::PatternChain::default(),
            samples: core::array::from_fn(|_| None),
            sample_regions: [leviathan_dsp::sampler::SampleRegion::default(); leviathan_dsp::sampler::NUM_BANKS],
            custom_shader: None,
            voice_calibration: false,
            instruments: project::InstrumentSettings::default(),
        };
        proj.patterns[0].length = 8;
        project::save(&proj_path, proj).unwrap();

        let str_args = |items: &[&str]| items.iter().map(|s| s.to_string()).collect::<Vec<_>>();

        // --catalog + section
        assert_eq!(
            crate::run_cli_main(str_args(&["--catalog", "--section", "machines"])),
            CliOutcome::Exit(0)
        );
        // --validate valid -> 0
        assert_eq!(
            crate::run_cli_main(str_args(&["--validate", proj_path.to_str().unwrap(), "--json"])),
            CliOutcome::Exit(0)
        );
        // --inspect -> 0
        assert_eq!(
            crate::run_cli_main(str_args(&["--inspect", proj_path.to_str().unwrap(), "--summary"])),
            CliOutcome::Exit(0)
        );
        // --render-wav --float32 --stats-json -> 0 + valid stats JSON
        assert_eq!(
            crate::run_cli_main(str_args(&[
                "--render-wav",
                proj_path.to_str().unwrap(),
                wav_path.to_str().unwrap(),
                "--float32",
                "--tail",
                "0.1",
                "--stats-json",
                stats_path.to_str().unwrap(),
            ])),
            CliOutcome::Exit(0)
        );
        let stats_val: Value = serde_json::from_slice(&fs::read(&stats_path).unwrap()).unwrap();
        assert_eq!(stats_val["sample_rate"], 48000);
        assert_eq!(stats_val["channels"], 2);
        assert!(stats_val["peak_linear"].as_f64().unwrap() > 0.01);

        // --validate invalid JSON -> exit 1
        fs::write(&proj_path, b"{ broken").unwrap();
        assert_eq!(
            crate::run_cli_main(str_args(&["--validate", proj_path.to_str().unwrap()])),
            CliOutcome::Exit(1)
        );
        // --validate missing file -> exit 2
        assert_eq!(
            crate::run_cli_main(str_args(&["--validate", dir.join("missing.json").to_str().unwrap()])),
            CliOutcome::Exit(2)
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn step_locked_machines_drive_warnings_and_inspect_summary_accurately() {
        let mut pat = leviathan_core::Pattern { length: 8, ..Default::default() };
        // Lane 2 defaults to SubBass, but every step locks to AcidLead (5) at MIDI 30 -> no sub_below_midi_36 or unlocked_p2!
        pat.lanes[2][0] = leviathan_core::NoteCell {
            active: true,
            midi: 30,
            velocity: 100,
            lock: leviathan_core::SoundLock {
                machine: MachineKind::AcidLead as i16,
                ..Default::default()
            },
            ..Default::default()
        };
        // Lane 1 defaults to FourOpFm, but step locks to SubBass (2) at MIDI 32 with no P2 lock -> SHOULD warn!
        pat.lanes[1][0] = leviathan_core::NoteCell {
            active: true,
            midi: 32,
            velocity: 100,
            lock: leviathan_core::SoundLock {
                machine: MachineKind::SubBass as i16,
                ..Default::default()
            },
            ..Default::default()
        };
        let proj = Project {
            bpm: 120.0,
            master_send: 0.14,
            delay_mode: DelayMode::default(),
            bender_params: leviathan_dsp::BenderParams::default(),
            lane_mix: crate::lane_mix::LaneMix::default(),
            lane_patches: leviathan_dsp::default_lane_patches(),
            patterns: vec![pat],
            selected_pattern: 0,
            chain: leviathan_core::PatternChain::default(),
            samples: core::array::from_fn(|_| None),
            sample_regions: [leviathan_dsp::sampler::SampleRegion::default(); leviathan_dsp::sampler::NUM_BANKS],
            custom_shader: None,
            voice_calibration: false,
            instruments: project::InstrumentSettings::default(),
        };

        let warnings = collect_warnings(&proj);
        assert!(
            !warnings.iter().any(|w| w.path == "lanes[2]" && (w.code == "sub_below_midi_36" || w.code == "unlocked_p2")),
            "unexpected false-positive on acid-locked lane 2: {warnings:?}"
        );
        assert!(warnings.iter().any(|w| w.path == "lanes[1]" && w.code == "sub_below_midi_36"));
        assert!(warnings.iter().any(|w| w.path == "lanes[1]" && w.code == "unlocked_p2"));

        let inspected = inspect_project(&proj);
        assert_eq!(inspected["lanes"][2]["step_machines"], json!(["acid"]));
        assert_eq!(inspected["lanes"][1]["step_machines"], json!(["sub"]));
        let summary = format_inspect_summary(&inspected);
        assert!(summary.contains("Master Send: 0.14\n"), "summary={summary}");
        assert!(summary.contains("L3 acid"), "summary={summary}");
    }
}
