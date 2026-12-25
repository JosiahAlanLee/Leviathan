// SPDX-License-Identifier: BSD-3-Clause
//! Pure-Rust Modular Patch Studio (`PatchSettings` and `PatchStudioUi`) — runtime-connected editor
//! supporting Josiah's dual-screen workflow:
//! - Left Screen: Leviathan Score v3 Tracker
//! - Right Screen: Native detached `egui` OS viewport (`RightWindow`) or docked `50/50` `RightSplit`
//!   hosting the interactive node-and-Bezier-cable modular patchbay.

use std::collections::HashMap;
use std::sync::Arc;

use eframe::egui;
use leviathan_core::NUM_LANES;
use leviathan_core::control::RunMode;
use leviathan_dsp::bytebus_lab::{
    AdapterParams, ByteFormat, ClockSource, ConverterParams, CounterRunMode, LatticeJumpMode,
    Lookup2Family, LookupFamily, NamagiriParams, SwitchMode,
};
use leviathan_dsp::crt_speaker::CrtModel;
use leviathan_dsp::dac::{ConverterProfile, CzRange};
use leviathan_dsp::droid_graph;
use leviathan_dsp::genesis_board::BoardModel;
use leviathan_dsp::genesis_dac::PcmMode;
use leviathan_dsp::k2000::K2000Preset;
use leviathan_dsp::patch_delay::{DelayParams, DelayTimeMode, MAX_DELAY_SECONDS, MIN_DELAY_BEATS};
use leviathan_dsp::patchbay::{
    GraphError, LaneReturnMode, OtisCaptureSource, PatchCable, PatchDest, PatchGraph, PatchModule, PatchNodeDef, PatchSource,
    PatchTelemetry, RuntimeError, SeanceSlotConfig, SignalKind, MAX_PATCH_CABLES, MAX_PATCH_NODES,
    MAX_DELAY_SLOTS, MAX_PATCH_POSITION, SEANCE_RELEASE_MS,
};
use leviathan_dsp::seance::{CrossMode, FftSize, MAX_FREEZE_SLOTS};
use serde::{Deserialize, Serialize};
use crate::ans_ui::{
    draw_ans_editor, draw_kb3_editor, paint_mini_ans_oled, paint_mini_kb3_oled, StoredAns,
};
use crate::dual_av_osc_ui::{
    draw_dual_av_osc_editor, paint_mini_chladni_oled, StoredDualAvOsc,
};
use crate::swarm_ui::{
    draw_aquifer_swarm_editor, paint_mini_swarm_oled, StoredAquiferSwarm,
};
use crate::perc_ui::{draw_beater_editor, draw_membrane_editor, StoredBeater, StoredMembrane};
use crate::coda_vowel_ui::StoredCodaVowel;
use crate::disorder_ui::StoredDisorder;
use crate::editing_history::{self, Action as HistoryAction, History, Scope as HistoryScope};

pub(crate) fn delay_capacity_message() -> String {
    format!("Patch Studio supports up to {MAX_DELAY_SLOTS} Delay modules, including bypassed modules.")
}

fn module_rate_label(sample_rate_hz: f32) -> Option<String> {
    if !sample_rate_hz.is_finite() || sample_rate_hz <= 0.0 {
        return None;
    }

    // Up to three decimals, so 22,050 Hz reads 22.05 and not 22.1.
    let rate_khz = format!("{:.3}", f64::from(sample_rate_hz) / 1_000.0);
    let rate_khz = rate_khz.trim_end_matches('0').trim_end_matches('.');
    Some(format!("{rate_khz} kHz RT"))
}

pub(crate) fn describe_runtime_error(graph: &PatchGraph, error: &RuntimeError) -> String {
    let node_name = |id| {
        graph.node_index(id).map_or_else(
            || format!("Module #{id}"),
            |index| format!("{} #{id}", graph.nodes[index].module.title()),
        )
    };
    match *error {
        RuntimeError::Graph if graph.compile_error == Some(GraphError::DelayCapacity) => delay_capacity_message(),
        RuntimeError::Graph => "The patch has invalid connections or parameters.".into(),
        RuntimeError::UnsupportedModule(id) => format!("{} is not available in this runtime. Keep it in a disabled draft or remove it to play.", node_name(id)),
        RuntimeError::UnsupportedConnection(id) => format!("{} does not yet support external audio input. Remove its audio input cable to play.", node_name(id)),
        RuntimeError::UnsupportedParameter(id) => format!("{} supports Jump bit 0 only. Set Jump bit to 0 to play.", node_name(id)),
        RuntimeError::InvalidProgram(id) => format!("{} has an unavailable instrument program.", node_name(id)),
        RuntimeError::Storage => "Patch audio storage is unavailable; restart the audio stream.".into(),
        RuntimeError::UnavailableFill => "The FILL signal is unavailable. Remove its cable to play.".into(),
    }
}

// ============================================================================
// 1. Serializable Project Representation (`PatchSettings`)
// ============================================================================

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PatchLayoutMode {
    #[default]
    Off,
    RightSplit,
    RightWindow,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PatchSettings {
    pub version: u8,
    pub enabled: bool,
    pub aux_gain: f32,
    #[serde(deserialize_with = "leviathan_core::lane_serde::deserialize")]
    pub lane_return_modes: [crate::drive_file::StoredReturnMode; NUM_LANES],
    #[serde(skip_serializing_if = "factory_voicings")]
    pub voicings: leviathan_dsp::cartridge::cathedral::Voicings,
    pub layout: PatchLayoutMode,
    /// Monotonic allocation watermark. Zero identifies pre-control-lane files.
    #[serde(default)]
    pub next_node_id: u32,
    pub nodes: Vec<StoredNode>,
    pub cables: Vec<StoredCable>,
    /// The third-party plugins behind `plugin` nodes.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub plugins: Vec<crate::plugin_ui::StoredPlugin>,
}

fn factory_voicings(bank: &leviathan_dsp::cartridge::cathedral::Voicings) -> bool {
    *bank == leviathan_dsp::cartridge::cathedral::FACTORY
}

impl Default for PatchSettings {
    fn default() -> Self {
        Self {
            version: 1,
            enabled: true,
            aux_gain: 0.8,
            lane_return_modes: Default::default(),
            voicings: leviathan_dsp::cartridge::cathedral::FACTORY,
            layout: PatchLayoutMode::Off,
            next_node_id: 1,
            nodes: Vec::new(),
            cables: Vec::new(),
            plugins: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StoredNode {
    pub id: u16,
    pub pos: [f32; 2],
    #[serde(default)]
    pub bypassed: bool,
    #[serde(default)]
    pub run_mode: RunMode,
    pub module: StoredModule,
}

/// The ByteBusLab modules as the Patch Studio palette adds them.
fn bytebus_palette() -> [(&'static str, PatchModule); 23] {
    [
        (
            "Clocked Register",
            PatchModule::BbRegister {
                seed: 0,
                source: ClockSource::Auto,
                rate_hz: 8.0,
            },
        ),
        (
            "Converter (ADC / DAC)",
            PatchModule::BbConverter {
                params: ConverterParams::default(),
            },
        ),
        (
            "Adapter (Offset/Signed/CZ/YM)",
            PatchModule::BbAdapter {
                params: AdapterParams::default(),
                source: ClockSource::Auto,
                rate_hz: 8.0,
            },
        ),
        (
            "Lookup (10 Families)",
            PatchModule::BbLookup {
                family: LookupFamily::Harmonic,
                shape: 8.0,
                phase: 0.0,
                seed: 0,
                jump_bit: 0,
            },
        ),
        (
            "Lookup2 (Logic/Math/Fold/Walsh)",
            PatchModule::BbLookup2 {
                family: Lookup2Family::Logic,
                shape: 3.0,
                b_word: 0x55,
            },
        ),
        (
            "Switch (Select/Bits/Mix)",
            PatchModule::BbSwitch {
                mode: SwitchMode::Select,
                sel_bit: 0,
                b_word: 0,
                c_word: 0,
            },
        ),
        (
            "Counter (Loop/1-Shot/Pend)",
            PatchModule::BbCounter {
                mode: CounterRunMode::Loop,
                inc: 1,
                modulus: 256,
                seed: 0,
                source: ClockSource::Auto,
                rate_hz: 8.0,
            },
        ),
        (
            "Counter 2 (N/D Polymeter)",
            PatchModule::BbCounter2 {
                n: 3,
                d: 16,
                seed: 0,
                source: ClockSource::Auto,
                rate_hz: 8.0,
            },
        ),
        (
            "Pipeline (1–64 Delay & Spread)",
            PatchModule::BbPipeline {
                delay: 16,
                spread: 0,
                loop_on: false,
                source: ClockSource::Auto,
                rate_hz: 8.0,
            },
        ),
        (
            "Fan (32-Way Router + Glitch)",
            PatchModule::BbFan {
                length: 32,
                count_down: false,
                seed: 0,
                hold_unselected: false,
                glitch: false,
                source: ClockSource::Auto,
                rate_hz: 8.0,
            },
        ),
        (
            "Lattice (4x4 XY Bindubba)",
            PatchModule::BbLattice {
                steps: [
                    0.0, 0.2, 0.4, 0.6, 0.25, 0.5, 0.75, 1.0, -0.2, 0.3, 0.7, 0.9, 0.1,
                    0.4, 0.8, 1.2,
                ],
                jump_mode: LatticeJumpMode::Follow,
                dir_h_down: false,
                dir_v_down: false,
                slew_a_s: 0.015,
                slew_b_s: 0.08,
                seed: 0,
                source: ClockSource::Auto,
                rate_hz: 8.0,
            },
        ),
        (
            "Parallel Sum (8-Stage FIR)",
            PatchModule::BbParallelSum {
                mask: 0xb8,
                xnor_sense: true,
                threshold_v: 1.2,
                weights: [1.0; 8],
                hot: false,
                seed: 0,
                source: ClockSource::Auto,
                rate_hz: 120.0,
            },
        ),
        (
            "Wheel (24-Stage Pseudo Loop)",
            PatchModule::BbWheel {
                loop_length: 16,
                offset: 0,
                stride: 1,
                seed: 0xa5,
                source: ClockSource::Auto,
                rate_hz: 8.0,
            },
        ),
        (
            "Roulette (4046 PLL Coast VCO)",
            PatchModule::BbRoulette {
                f_max_hz: 2000.0,
                filter_kohm: 50.0,
                cap_scale: 1.0,
            },
        ),
        ("Shield (geomancy)", PatchModule::BbShield { root: 45, flaw: 5 }),
        (
            "Sigil Reader", PatchModule::BbSigil { path: 0, reverse: false },
        ),
        (
            "Enochian Watchtower", PatchModule::BbWatchtower { table: 0, offset: 0 },
        ),
        (
            "Namagiri Dream", PatchModule::BbDream { auto: true },
        ),
        ("Kinetic Sculpture", PatchModule::Kinetic { params: Default::default() }),
        ("Double Helix", PatchModule::DoubleHelix { params: Default::default() }),
        (
            "Yarrow",
            PatchModule::BbYarrow {
                seed: 42,
                mode: 0,
                coins: false,
            },
        ),
        (
            "Kamea",
            PatchModule::BbKamea {
                order: 4,
                scan: 0.,
                columns: false,
                offset: 0.,
                morph: 0.,
                gain: 0.5,
            },
        ),
        (
            "Namagiri (Ramanujan CF)",
            PatchModule::BbNamagiri {
                params: NamagiriParams::default(),
                source: ClockSource::Auto,
                rate_hz: 6.0,
            },
        ),
    ]
}

/// The Séance core with its four expanders, as the palette adds it.
fn seance_default() -> PatchModule {
    PatchModule::Seance {
        size: FftSize::S2048,
        seed: 42,
        mix: 1.0,
        release_ms: leviathan_dsp::patchbay::SEANCE_RELEASE_MS,
        slots: [
            SeanceSlotConfig::Freeze {
                active: false,
                drift: 0.1,
            },
            SeanceSlotConfig::Scramble {
                range_semitones: 0.0,
                hold_frames: 8,
                phase_diffuse: 0.0,
            },
            SeanceSlotConfig::Wipe {
                wipe: 0.0,
                soft: 0.25,
            },
            SeanceSlotConfig::Bridge {
                thresh_dbfs: -36.0,
                hyst_db: 6.0,
                slew_ms: 20.0,
            },
        ],
    }
}

/// Every module the Patch Studio palette offers, with the settings it adds them with: (menu, label, module).
/// `--catalog --section patch` lists these. Keep it in step with the palette menus above.
pub(crate) fn palette_modules() -> Vec<(&'static str, String, PatchModule)> {
    let mut out: Vec<(&'static str, String, PatchModule)> = Vec::new();
    let mut add = |group: &'static str, label: &str, module: PatchModule| out.push((group, label.to_string(), module));
    add("Probe", "Probe", PatchModule::Probe { name: Default::default() });
    for module in [
        PatchModule::Cathedral { params: Default::default() },
        PatchModule::Vca { gain_db: 0.0, exponential: false },
        PatchModule::Mixer { levels: [1.0; 4], pans: [0.0; 4] },
        PatchModule::Drive { params: Default::default() },
        PatchModule::Mn3209Chorus { params: crate::cz5000_ui::audible_chorus() },
    ] {
        add("Gain / FX", module.title(), module);
    }
    add("Gain / FX", "Delay", PatchModule::Delay { params: DelayParams::default() });
    add("Gain / FX", "Pickup Looper (Synced Overdub)", PatchModule::PickupLooper { feedback: 0.5, beats: 4.0, gain: 1.0 });
    add("Séance STFT", "Séance Core + 4 Expanders (Freeze/Scramble/Cross/Wipe/Bridge)", seance_default());
    for (label, module) in bytebus_palette() {
        add("ByteBusLab", label, module);
    }
    for module in crate::esq1_ui::components() {
        add("ESQ-1", module.title(), module);
    }
    for (label, module) in crate::ion_patch_ui::new_modules() {
        add("Ion", label, module);
    }
    let synths = "Synths & Capture";
    add(synths, "GENDYN · stochastic oscillator", PatchModule::Gendyn {
        params: leviathan_dsp::MachineKind::Gendyn.spec().default_params(),
    });
    add(synths, "Parametron Ring · eight cores that hold a byte", PatchModule::Parametron { params: Default::default() });
    add(synths, "Coda Vowel · 8x Kirchhoff whale voice", PatchModule::CodaVowel { params: Default::default() });
    add(synths, "Waveset", PatchModule::Waveset { params: Default::default() });
    add(synths, "Tau Transform", PatchModule::Tau { params: Default::default() });
    add(synths, "Aggregate · 32-band resynthesis", PatchModule::Aggregate { params: Default::default() });
    add(synths, "Disorder Resonator · 32-site body", PatchModule::DisorderResonator {
        base_hz: crate::disorder_ui::default_base_hz(),
        params: Default::default(),
    });
    add(synths, "CZ-5000 · twin uPD933", PatchModule::Cz5000 {
        tone_a: Default::default(), tone_b: Default::default(), perf: Default::default(),
    });
    add(synths, "ESQ-1 · 8-voice hybrid", PatchModule::Esq1Voice {
        patch: Default::default(), wave_scan_mode: false, bytebus_modes: false, performance: [0.0; 3],
    });
    for source in droid_graph::Source::ALL {
        add(synths, &format!("Leviathan Droid Graph · {}", source.label()), PatchModule::DroidGraph {
            params: droid_graph::Params { source, ..Default::default() },
        });
    }
    add(synths, "K2000 31-Alg V.A.S.T. Voice", PatchModule::K2000Vast {
        preset: K2000Preset::GrandAndStrings, mono: false, portamento_keys_s: 40.0, gain: 0.85,
    });
    add(synths, "ES5505 Register OTIS Chip", PatchModule::Es5505Chip {
        bank: 0, clock_scale: 1.0, cutoff: 0.75, loop_on: true, gain: 1.2,
    });
    add(synths, "PVX Subtractive + Ext Filter In", PatchModule::PvxVoice {
        wave_mix: 0.35, cutoff: 0.45, resonance: 0.65, drive: 0.30, bandpass: false, decay: 0.40,
    });
    add(synths, "Fischinger Chladni Dual A/V Osc", PatchModule::DualAvOsc {
        params: leviathan_dsp::dual_av_osc::DualAvOscPreset::ChladniSandLoop.params(),
    });
    add(synths, "Murzin ANS Optical Photosynth (72-Track)", PatchModule::MurzinAns {
        params: leviathan_dsp::murzin_ans::AnsPreset::CoilAnsDrone.params(),
    });
    add(synths, "K2600 KB3 Tonewheel Organ (79 Wheels)", PatchModule::K2600Kb3 {
        drawbars: [8, 0, 8, 6, 0, 4, 0, 5, 7], percussion: true, percussion_high: true, percussion_fast: false,
        keyclick: 44, gain: 0.95,
    });
    add(synths, "3D Aquifer Pulsar Swarm + Probes (25 Scales)", PatchModule::AquiferSwarm {
        params: leviathan_dsp::aquifer_swarm::AquiferPreset::DeepListeningHive.params(),
    });
    add(synths, "Otis Capture (Beat-Loop -> OtisKit Slot)", PatchModule::OtisCapture {
        slot: 0, beats: 4.0, source: OtisCaptureSource::ExternalIn, gain: 1.0, arm_latch: 0,
    });
    let drums = "Membrane / Transient Drums";
    add(drums, "Bessel Modal Membrane + Shell", PatchModule::BesselMembrane {
        base_hz: 110.0,
        params: leviathan_dsp::bessel_membrane::MembranePreset::TightFieldSnare.params(),
    });
    add(drums, "Beater-Algebra Transient Impulse", PatchModule::BeaterImpulse {
        base_hz: 132.0,
        params: leviathan_dsp::beater_impulse::BeaterPreset::SubPunchClick.params(),
    });
    let genesis = "Genesis / DAC Stage";
    add(genesis, "Genesis Host PCM DAC (8/9-Bit)", PatchModule::GenesisPcmDac { mode: PcmMode::Ladder9 });
    add(genesis, "Genesis Motherboard (VA2/VA6/M2)", PatchModule::GenesisBoard { model: BoardModel::Model1Va2 });
    add(genesis, "CRT TV Speaker (13\" / 20\")", PatchModule::CrtSpeaker { model: CrtModel::Bedroom13Inch });
    add(genesis, "DAC Stage (YM3012 / CZ / Linear)", PatchModule::DacStage {
        profile: PatchGraph::dac_cz_syllabic(), clock_hold: 0.0, drive: 1.0,
    });
    out
}

/// Names every module type, so adding one fails to compile here. When it does, add the new type to this match and
/// to `palette_modules()` above, so `--catalog --section patch` lists it.
#[allow(dead_code)]
fn palette_covers(module: &StoredModule) {
    match module {
        StoredModule::Probe { .. } => {}
        StoredModule::Drive { .. } => {}
        StoredModule::Vca { .. } => {}
        StoredModule::Mixer { .. } => {}
        StoredModule::Seance { .. } => {}
        StoredModule::BbRegister { .. } => {}
        StoredModule::BbConverter { .. } => {}
        StoredModule::BbAdapter { .. } => {}
        StoredModule::BbLookup { .. } => {}
        StoredModule::BbLookup2 { .. } => {}
        StoredModule::BbSwitch { .. } => {}
        StoredModule::BbCounter { .. } => {}
        StoredModule::BbCounter2 { .. } => {}
        StoredModule::BbPipeline { .. } => {}
        StoredModule::BbFan { .. } => {}
        StoredModule::BbLattice { .. } => {}
        StoredModule::BbParallelSum { .. } => {}
        StoredModule::BbWheel { .. } => {}
        StoredModule::BbRoulette { .. } => {}
        StoredModule::Kinetic { .. } | StoredModule::DoubleHelix { .. } | StoredModule::BbShield { .. } | StoredModule::BbSigil { .. } | StoredModule::BbWatchtower { .. } | StoredModule::BbDream { .. } | StoredModule::BbYarrow { .. } | StoredModule::BbKamea { .. } => {}
        StoredModule::BbNamagiri { .. } => {}
        StoredModule::K2000Vast { .. } => {}
        StoredModule::Es5505Chip { .. } => {}
        StoredModule::PvxVoice { .. } => {}
        StoredModule::GenesisPcmDac { .. } => {}
        StoredModule::GenesisBoard { .. } => {}
        StoredModule::CrtSpeaker { .. } => {}
        StoredModule::DacStage { .. } => {}
        StoredModule::OtisCapture { .. } => {}
        StoredModule::BesselMembrane { .. } => {}
        StoredModule::Cathedral { .. } => {}
        StoredModule::Waveset { .. } => {}
        StoredModule::Tau { .. } => {}
        StoredModule::Aggregate { .. } => {}
        StoredModule::DisorderResonator { .. } => {}
        StoredModule::Gendyn { .. } => {}
        StoredModule::Parametron { .. } => {}
        // Added from the installed-plugin menu, not with fixed settings.
        StoredModule::Plugin => {}
        StoredModule::CodaVowel { .. } => {}
        StoredModule::BeaterImpulse { .. } => {}
        StoredModule::DualAvOsc { .. } => {}
        StoredModule::MurzinAns { .. } => {}
        StoredModule::K2600Kb3 { .. } => {}
        StoredModule::AquiferSwarm { .. } => {}
        StoredModule::DroidGraph { .. } => {}
        StoredModule::Delay { .. } => {}
        StoredModule::Cz5000 { .. } => {}
        StoredModule::Mn3209Chorus { .. } => {}
        StoredModule::Esq1Voice { .. } => {}
        StoredModule::PickupLooper { .. } => {}
        StoredModule::Esq1Osc { .. } => {}
        StoredModule::Esq1Filter { .. } => {}
        StoredModule::Esq1Envelope { .. } => {}
        StoredModule::Esq1Lfo { .. } => {}
        StoredModule::Esq1Dca { .. } => {}
        StoredModule::IonFilter { .. } => {}
        StoredModule::IonOsc { .. } => {}
        StoredModule::IonDrive { .. } => {}
        StoredModule::IonEnvelope { .. } => {}
        StoredModule::IonLfo { .. } => {}
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StoredSource {
    LaneAudio { lane: u8 },
    LanePitch { lane: u8 },
    LaneGate { lane: u8 },
    LaneVel { lane: u8 },
    TransportClock,
    TransportReset,
    TransportRun,
    TransportFill,
    TrackerByteBus,
    ShaderReturn,
    AutomationZ,
    AutomationRoll,
    AutomationFeedback,
    KitAudio,
    NodeOut { node_id: u16, port: u8 },
}

impl From<PatchSource> for StoredSource {
    fn from(s: PatchSource) -> Self {
        match s {
            PatchSource::LaneAudio(lane) => Self::LaneAudio { lane },
            PatchSource::LanePitch(lane) => Self::LanePitch { lane },
            PatchSource::LaneGate(lane) => Self::LaneGate { lane },
            PatchSource::LaneVel(lane) => Self::LaneVel { lane },
            PatchSource::TransportClock => Self::TransportClock,
            PatchSource::TransportReset => Self::TransportReset,
            PatchSource::TransportRun => Self::TransportRun,
            PatchSource::TransportFill => Self::TransportFill,
            PatchSource::TrackerByteBus => Self::TrackerByteBus,
            PatchSource::ShaderReturn => Self::ShaderReturn,
            PatchSource::AutomationZ => Self::AutomationZ,
            PatchSource::AutomationRoll => Self::AutomationRoll,
            PatchSource::AutomationFeedback => Self::AutomationFeedback,
            PatchSource::KitAudio => Self::KitAudio,
            PatchSource::NodeOut { node_id, port } => Self::NodeOut { node_id, port },
        }
    }
}

impl From<StoredSource> for PatchSource {
    fn from(s: StoredSource) -> Self {
        match s {
            StoredSource::LaneAudio { lane } => Self::LaneAudio(lane),
            StoredSource::LanePitch { lane } => Self::LanePitch(lane),
            StoredSource::LaneGate { lane } => Self::LaneGate(lane),
            StoredSource::LaneVel { lane } => Self::LaneVel(lane),
            StoredSource::TransportClock => Self::TransportClock,
            StoredSource::TransportReset => Self::TransportReset,
            StoredSource::TransportRun => Self::TransportRun,
            StoredSource::TransportFill => Self::TransportFill,
            StoredSource::TrackerByteBus => Self::TrackerByteBus,
            StoredSource::ShaderReturn => Self::ShaderReturn,
            StoredSource::AutomationZ => Self::AutomationZ,
            StoredSource::AutomationRoll => Self::AutomationRoll,
            StoredSource::AutomationFeedback => Self::AutomationFeedback,
            StoredSource::KitAudio => Self::KitAudio,
            StoredSource::NodeOut { node_id, port } => Self::NodeOut { node_id, port },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StoredDest {
    NodeIn { node_id: u16, port: u8 },
    LaneAudioReturn { lane: u8 },
    LanePitchMod { lane: u8 },
    LaneGateOverride { lane: u8 },
    LaneByteBus { lane: u8 },
    MasterAuxReturn,
}

impl From<PatchDest> for StoredDest {
    fn from(d: PatchDest) -> Self {
        match d {
            PatchDest::NodeIn { node_id, port } => Self::NodeIn { node_id, port },
            PatchDest::LaneAudioReturn(lane) => Self::LaneAudioReturn { lane },
            PatchDest::LanePitchMod(lane) => Self::LanePitchMod { lane },
            PatchDest::LaneGateOverride(lane) => Self::LaneGateOverride { lane },
            PatchDest::LaneByteBus(lane) => Self::LaneByteBus { lane },
            PatchDest::MasterAuxReturn => Self::MasterAuxReturn,
        }
    }
}

impl From<StoredDest> for PatchDest {
    fn from(d: StoredDest) -> Self {
        match d {
            StoredDest::NodeIn { node_id, port } => Self::NodeIn { node_id, port },
            StoredDest::LaneAudioReturn { lane } => Self::LaneAudioReturn(lane),
            StoredDest::LanePitchMod { lane } => Self::LanePitchMod(lane),
            StoredDest::LaneGateOverride { lane } => Self::LaneGateOverride(lane),
            StoredDest::LaneByteBus { lane } => Self::LaneByteBus(lane),
            StoredDest::MasterAuxReturn => Self::MasterAuxReturn,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredCable {
    pub source: StoredSource,
    pub dest: StoredDest,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "slot", rename_all = "snake_case")]
pub enum StoredSeanceSlot {
    Off,
    Freeze {
        active: bool,
        drift: f32,
    },
    Scramble {
        range_semitones: f32,
        hold_frames: u8,
        phase_diffuse: f32,
    },
    Cross {
        morph: bool,
        depth: f32,
        smooth: f32,
    },
    Wipe {
        wipe: f32,
        soft: f32,
    },
    Bridge {
        thresh_dbfs: f32,
        hyst_db: f32,
        slew_ms: f32,
    },
}

impl From<SeanceSlotConfig> for StoredSeanceSlot {
    fn from(s: SeanceSlotConfig) -> Self {
        match s {
            SeanceSlotConfig::Off => Self::Off,
            SeanceSlotConfig::Freeze { active, drift } => Self::Freeze { active, drift },
            SeanceSlotConfig::Scramble {
                range_semitones,
                hold_frames,
                phase_diffuse,
            } => Self::Scramble {
                range_semitones,
                hold_frames,
                phase_diffuse,
            },
            SeanceSlotConfig::Cross {
                mode,
                depth,
                smooth,
            } => Self::Cross {
                morph: mode == CrossMode::Morph,
                depth,
                smooth,
            },
            SeanceSlotConfig::Wipe { wipe, soft } => Self::Wipe { wipe, soft },
            SeanceSlotConfig::Bridge {
                thresh_dbfs,
                hyst_db,
                slew_ms,
            } => Self::Bridge {
                thresh_dbfs,
                hyst_db,
                slew_ms,
            },
        }
    }
}

impl From<StoredSeanceSlot> for SeanceSlotConfig {
    fn from(s: StoredSeanceSlot) -> Self {
        match s {
            StoredSeanceSlot::Off => Self::Off,
            StoredSeanceSlot::Freeze { active, drift } => Self::Freeze { active, drift },
            StoredSeanceSlot::Scramble {
                range_semitones,
                hold_frames,
                phase_diffuse,
            } => Self::Scramble {
                range_semitones,
                hold_frames,
                phase_diffuse,
            },
            StoredSeanceSlot::Cross {
                morph,
                depth,
                smooth,
            } => Self::Cross {
                mode: if morph {
                    CrossMode::Morph
                } else {
                    CrossMode::Multiply
                },
                depth,
                smooth,
            },
            StoredSeanceSlot::Wipe { wipe, soft } => Self::Wipe { wipe, soft },
            StoredSeanceSlot::Bridge {
                thresh_dbfs,
                hyst_db,
                slew_ms,
            } => Self::Bridge {
                thresh_dbfs,
                hyst_db,
                slew_ms,
            },
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoredDroidSource {
    #[default]
    Resonator,
    CoupledPhase,
    Neural,
    Recurrent,
    Granular,
    Imprint,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoredDroidShaper {
    #[default]
    Bypass,
    SineFold,
    Ring,
    Saturate,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoredDroidFilter {
    #[default]
    Bypass,
    LowPass,
    BandPass,
    HighPass,
}

/// Explicit saved fields keep the no_std DSP independent of serde. Missing
/// fields use the instrument defaults; unknown enum names remain an error.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StoredDroidGraph {
    pub source: StoredDroidSource,
    pub xyzw: [f32; 4],
    pub shaper: StoredDroidShaper,
    pub filter: StoredDroidFilter,
    pub neural_mix: f32,
    pub depth: f32,
    pub attack: f32,
    pub release: f32,
    pub level: f32,
    pub memory_bank: u8,
    pub reverse: bool,
}

impl Default for StoredDroidGraph {
    fn default() -> Self {
        droid_graph::Params::default().into()
    }
}

impl From<droid_graph::Params> for StoredDroidGraph {
    fn from(params: droid_graph::Params) -> Self {
        Self {
            source: match params.source {
                droid_graph::Source::Resonator => StoredDroidSource::Resonator,
                droid_graph::Source::CoupledPhase => StoredDroidSource::CoupledPhase,
                droid_graph::Source::Neural => StoredDroidSource::Neural,
                droid_graph::Source::Recurrent => StoredDroidSource::Recurrent,
                droid_graph::Source::Granular => StoredDroidSource::Granular,
                droid_graph::Source::Imprint => StoredDroidSource::Imprint,
            },
            xyzw: params.xyzw,
            shaper: match params.shaper {
                droid_graph::Shaper::Bypass => StoredDroidShaper::Bypass,
                droid_graph::Shaper::SineFold => StoredDroidShaper::SineFold,
                droid_graph::Shaper::Ring => StoredDroidShaper::Ring,
                droid_graph::Shaper::Saturate => StoredDroidShaper::Saturate,
            },
            filter: match params.filter {
                droid_graph::Filter::Bypass => StoredDroidFilter::Bypass,
                droid_graph::Filter::LowPass => StoredDroidFilter::LowPass,
                droid_graph::Filter::BandPass => StoredDroidFilter::BandPass,
                droid_graph::Filter::HighPass => StoredDroidFilter::HighPass,
            },
            neural_mix: params.neural_mix,
            depth: params.depth,
            attack: params.attack,
            release: params.release,
            level: params.level,
            memory_bank: params.memory_bank,
            reverse: params.reverse,
        }
    }
}

impl From<StoredDroidGraph> for droid_graph::Params {
    fn from(params: StoredDroidGraph) -> Self {
        Self {
            source: match params.source {
                StoredDroidSource::Resonator => droid_graph::Source::Resonator,
                StoredDroidSource::CoupledPhase => droid_graph::Source::CoupledPhase,
                StoredDroidSource::Neural => droid_graph::Source::Neural,
                StoredDroidSource::Recurrent => droid_graph::Source::Recurrent,
                StoredDroidSource::Granular => droid_graph::Source::Granular,
                StoredDroidSource::Imprint => droid_graph::Source::Imprint,
            },
            xyzw: params.xyzw,
            shaper: match params.shaper {
                StoredDroidShaper::Bypass => droid_graph::Shaper::Bypass,
                StoredDroidShaper::SineFold => droid_graph::Shaper::SineFold,
                StoredDroidShaper::Ring => droid_graph::Shaper::Ring,
                StoredDroidShaper::Saturate => droid_graph::Shaper::Saturate,
            },
            filter: match params.filter {
                StoredDroidFilter::Bypass => droid_graph::Filter::Bypass,
                StoredDroidFilter::LowPass => droid_graph::Filter::LowPass,
                StoredDroidFilter::BandPass => droid_graph::Filter::BandPass,
                StoredDroidFilter::HighPass => droid_graph::Filter::HighPass,
            },
            neural_mix: params.neural_mix,
            depth: params.depth,
            attack: params.attack,
            release: params.release,
            level: params.level,
            memory_bank: params.memory_bank,
            reverse: params.reverse,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoredDelayTimeMode {
    Beats,
    Ms,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StoredDelay {
    time_mode: StoredDelayTimeMode,
    beats: f32,
    ms: f32,
    feedback: f32,
    tone: f32,
    low_cut_hz: f32,
    mix: f32,
    ping_pong: bool,
}

impl Default for StoredDelay {
    fn default() -> Self {
        DelayParams::default().into()
    }
}

impl From<DelayParams> for StoredDelay {
    fn from(params: DelayParams) -> Self {
        Self {
            time_mode: match params.time_mode {
                DelayTimeMode::Beats => StoredDelayTimeMode::Beats,
                DelayTimeMode::Ms => StoredDelayTimeMode::Ms,
            },
            beats: params.beats,
            ms: params.ms,
            feedback: params.feedback,
            tone: params.tone,
            low_cut_hz: params.low_cut_hz,
            mix: params.mix,
            ping_pong: params.ping_pong,
        }
    }
}

impl From<StoredDelay> for DelayParams {
    fn from(params: StoredDelay) -> Self {
        Self {
            time_mode: match params.time_mode {
                StoredDelayTimeMode::Beats => DelayTimeMode::Beats,
                StoredDelayTimeMode::Ms => DelayTimeMode::Ms,
            },
            beats: params.beats,
            ms: params.ms,
            feedback: params.feedback,
            tone: params.tone,
            low_cut_hz: params.low_cut_hz,
            mix: params.mix,
            ping_pong: params.ping_pong,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StoredModule {
    Probe { name: String },
    Drive { params: crate::drive_file::StoredDrive },
    Vca { gain_db: f32, #[serde(default)] exponential: bool },
    Mixer { levels: [f32; 4], pans: [f32; 4] },
    Seance {
        fft_size: usize,
        seed: u16,
        mix: f32,
        slots: [StoredSeanceSlot; 4],
        #[serde(default = "default_seance_release")]
        release_ms: f32,
    },
    BbRegister {
        seed: u8,
        source: u8,
        rate_hz: f32,
    },
    BbConverter {
        range_10v: bool,
        adc_gain: f32,
        adc_offset_v: f32,
        dac_gain: f32,
        dac_offset_v: f32,
        clocked_adc: bool,
    },
    BbAdapter {
        in_fmt: u8,
        out_fmt: u8,
        bit_map: [u8; 8],
        keep_mask: u8,
        xor_mask: u8,
        idle_word: u8,
        cz_track_pct: f32,
        source: u8,
        rate_hz: f32,
    },
    BbLookup {
        family: u8,
        shape: f32,
        phase: f32,
        seed: u8,
        jump_bit: u8,
    },
    BbLookup2 {
        family: u8,
        shape: f32,
        b_word: u8,
    },
    BbSwitch {
        mode: u8,
        sel_bit: u8,
        b_word: u8,
        c_word: u8,
    },
    BbCounter {
        mode: u8,
        inc: u8,
        modulus: u16,
        seed: u8,
        source: u8,
        rate_hz: f32,
    },
    BbCounter2 {
        n: u8,
        d: u8,
        seed: u8,
        source: u8,
        rate_hz: f32,
    },
    BbPipeline {
        delay: u8,
        spread: u8,
        loop_on: bool,
        source: u8,
        rate_hz: f32,
    },
    BbFan {
        length: u8,
        count_down: bool,
        seed: u8,
        hold_unselected: bool,
        glitch: bool,
        source: u8,
        rate_hz: f32,
    },
    BbLattice {
        steps: [f32; 16],
        load_mode: bool,
        dir_h_down: bool,
        dir_v_down: bool,
        slew_a_s: f32,
        slew_b_s: f32,
        seed: u8,
        source: u8,
        rate_hz: f32,
    },
    BbParallelSum {
        mask: u8,
        xnor_sense: bool,
        threshold_v: f32,
        weights: [f32; 8],
        hot: bool,
        seed: u8,
        source: u8,
        rate_hz: f32,
    },
    BbWheel {
        loop_length: u8,
        offset: u8,
        stride: u8,
        seed: u8,
        source: u8,
        rate_hz: f32,
    },
    BbRoulette {
        f_max_hz: f32,
        filter_kohm: f32,
        cap_scale: f32,
    },
    BbShield { root: u8, flaw: u8 },
    BbSigil { path: u8, reverse: bool },
    BbWatchtower { table: u8, offset: u8 },
    BbDream { auto: bool },
    Kinetic {
        drive: f32, coupling: f32, damping: f32, threshold: f32,
        rate: u8, root: u8, gain: f32,
    },
    DoubleHelix {
        turns: f32, rotation: f32, reach: f32, coupling: f32,
        stride: u8, rate: u8, root: u8, gain: f32,
    },
    BbYarrow {
        seed: u32,
        mode: u8,
        coins: bool,
    },
    BbKamea {
        order: u8,
        scan: f32,
        columns: bool,
        offset: f32,
        morph: f32,
        gain: f32,
    },
    BbNamagiri {
        radius: f32,
        angle_turns: f32,
        depth: u8,
        root_midi: u8,
        span_semi: u8,
        thresh: f32,
        settle_v: f32,
        source: u8,
        rate_hz: f32,
    },
    K2000Vast {
        preset: u8,
        mono: bool,
        portamento_keys_s: f32,
        gain: f32,
    },
    Es5505Chip {
        bank: u8,
        clock_scale: f32,
        cutoff: f32,
        loop_on: bool,
        gain: f32,
    },
    PvxVoice {
        wave_mix: f32,
        cutoff: f32,
        resonance: f32,
        drive: f32,
        bandpass: bool,
        decay: f32,
    },
    GenesisPcmDac {
        kind: u8,
        rate_hz: f32,
        jitter: f32,
        ladder: bool,
        prefilter: bool,
    },
    GenesisBoard {
        model: u8,
    },
    CrtSpeaker {
        model: u8,
    },
    DacStage {
        kind: u8,
        bits: u8,
        skew: f32,
        track: f32,
        clock_hold: f32,
        drive: f32,
    },
    OtisCapture {
        slot: u8,
        beats: f32,
        source: u8,
        gain: f32,
    },
    BesselMembrane {
        base_hz: f32,
        params: StoredMembrane,
    },
    Cathedral {
        #[serde(with = "crate::cartridge_ui::CathedralDef")]
        params: leviathan_dsp::cartridge::cathedral::Params,
    },
    Waveset {
        #[serde(with = "crate::transform_ui::WavesetDef")]
        params: leviathan_dsp::waveset::Params,
    },
    Tau {
        #[serde(with = "crate::transform_ui::TauDef")]
        params: leviathan_dsp::aggregate::tau::Params,
    },
    Aggregate {
        #[serde(with = "crate::aggregate_ui::ParamDef")]
        params: leviathan_dsp::aggregate::Params,
    },
    DisorderResonator {
        #[serde(default = "crate::disorder_ui::default_base_hz")]
        base_hz: f32,
        #[serde(default)]
        params: StoredDisorder,
    },
    Gendyn { params: [f32; 8] },
    Parametron {
        #[serde(default)]
        params: crate::parametron_ui::StoredParametron,
    },
    Plugin,
    CodaVowel {
        #[serde(default)]
        params: StoredCodaVowel,
    },
    BeaterImpulse {
        base_hz: f32,
        params: StoredBeater,
    },
    DualAvOsc {
        params: StoredDualAvOsc,
    },
    MurzinAns {
        params: StoredAns,
    },
    K2600Kb3 {
        drawbars: [u8; 9],
        percussion: bool,
        percussion_high: bool,
        percussion_fast: bool,
        keyclick: u8,
        gain: f32,
    },
    AquiferSwarm {
        params: StoredAquiferSwarm,
    },
    DroidGraph {
        #[serde(default)]
        params: StoredDroidGraph,
    },
    Delay {
        #[serde(default)]
        params: StoredDelay,
    },
    Cz5000 {
        #[serde(default)]
        tone_a: crate::cz_ui::StoredTone,
        #[serde(default)]
        tone_b: crate::cz_ui::StoredTone,
        #[serde(default)]
        perf: crate::cz5000_ui::StoredPerformance,
    },
    Mn3209Chorus {
        #[serde(default)]
        params: crate::cz5000_ui::StoredChorus,
    },
    Esq1Voice {
        #[serde(default)]
        patch: crate::esq1_ui::StoredPatch,
        #[serde(default)]
        wave_scan_mode: bool,
        #[serde(default)]
        bytebus_modes: bool,
        #[serde(default)]
        performance: [f32; 3],
    },
    PickupLooper {
        feedback: f32,
        beats: f32,
        gain: f32,
    },
    Esq1Osc { patch: crate::esq1_ui::StoredPatch, sources: [u8; 2] },
    Esq1Filter { cutoff_hz: f32, resonance: f32 },
    Esq1Envelope { #[serde(with = "crate::esq1_ui::EnvDef")] env: leviathan_dsp::esq1::EnvRegs, reset: bool },
    Esq1Lfo { #[serde(with = "crate::esq1_ui::LfoDef")] regs: leviathan_dsp::esq1::LfoRegs },
    Esq1Dca { level: f32, pan: f32 },
    /// Ion module enums are saved by table index (`ion_patch_ui`).
    IonFilter {
        kind: u8,
        cutoff_hz: f32,
        resonance: f32,
    },
    IonOsc {
        oscs: [crate::ion_patch_ui::StoredIonOsc; 3],
        sync: u8,
        fm: u8,
        fm_amt: f32,
        drift: f32,
    },
    IonDrive {
        kind: u8,
        level: f32,
        output: f32,
    },
    IonEnvelope {
        env: crate::ion_patch_ui::StoredIonEnv,
    },
    IonLfo {
        rate_hz: f32,
    },
}

fn enc_clk(s: ClockSource) -> u8 {
    match s {
        ClockSource::Auto => 0,
        ClockSource::ClockJack => 1,
        ClockSource::BusClk => 2,
        ClockSource::Internal => 3,
        ClockSource::EngineRate => 4,
    }
}
fn dec_clk(v: u8) -> ClockSource {
    match v {
        1 => ClockSource::ClockJack,
        2 => ClockSource::BusClk,
        3 => ClockSource::Internal,
        4 => ClockSource::EngineRate,
        _ => ClockSource::Auto,
    }
}
fn enc_fmt(f: ByteFormat) -> u8 {
    match f {
        ByteFormat::OffsetRaw => 0,
        ByteFormat::SignedLinear => 1,
        ByteFormat::CzEncoded => 2,
        ByteFormat::YmEncoded => 3,
    }
}
fn dec_fmt(v: u8) -> ByteFormat {
    match v {
        1 => ByteFormat::SignedLinear,
        2 => ByteFormat::CzEncoded,
        3 => ByteFormat::YmEncoded,
        _ => ByteFormat::OffsetRaw,
    }
}

fn default_seance_release() -> f32 { SEANCE_RELEASE_MS }

impl From<PatchModule> for StoredModule {
    fn from(m: PatchModule) -> Self {
        match m {
            PatchModule::Probe { name } => Self::Probe { name: name.as_str().to_owned() },
            PatchModule::Drive { params } => Self::Drive { params: crate::drive_file::StoredDrive(params) },
            PatchModule::Vca { gain_db, exponential } => Self::Vca { gain_db, exponential },
            PatchModule::Mixer { levels, pans } => Self::Mixer { levels, pans },
            PatchModule::Seance {
                size,
                seed,
                mix,
                slots,
                release_ms,
            } => Self::Seance {
                fft_size: size.samples(),
                seed,
                mix,
                slots: slots.map(StoredSeanceSlot::from),
                release_ms,
            },
            PatchModule::BbRegister {
                seed,
                source,
                rate_hz,
            } => Self::BbRegister {
                seed,
                source: enc_clk(source),
                rate_hz,
            },
            PatchModule::BbConverter { params } => Self::BbConverter {
                range_10v: params.range_10v,
                adc_gain: params.adc_gain,
                adc_offset_v: params.adc_offset_v,
                dac_gain: params.dac_gain,
                dac_offset_v: params.dac_offset_v,
                clocked_adc: params.clocked_adc,
            },
            PatchModule::BbAdapter {
                params,
                source,
                rate_hz,
            } => Self::BbAdapter {
                in_fmt: enc_fmt(params.input_fmt),
                out_fmt: enc_fmt(params.output_fmt),
                bit_map: params.bit_map,
                keep_mask: params.keep_mask,
                xor_mask: params.xor_mask,
                idle_word: params.idle_word,
                cz_track_pct: params.cz_track_pct,
                source: enc_clk(source),
                rate_hz,
            },
            PatchModule::BbLookup {
                family,
                shape,
                phase,
                seed,
                jump_bit,
            } => Self::BbLookup {
                family: family as u8,
                shape,
                phase,
                seed,
                jump_bit,
            },
            PatchModule::BbLookup2 {
                family,
                shape,
                b_word,
            } => Self::BbLookup2 {
                family: family as u8,
                shape,
                b_word,
            },
            PatchModule::BbSwitch {
                mode,
                sel_bit,
                b_word,
                c_word,
            } => Self::BbSwitch {
                mode: mode as u8,
                sel_bit,
                b_word,
                c_word,
            },
            PatchModule::BbCounter {
                mode,
                inc,
                modulus,
                seed,
                source,
                rate_hz,
            } => Self::BbCounter {
                mode: mode as u8,
                inc,
                modulus,
                seed,
                source: enc_clk(source),
                rate_hz,
            },
            PatchModule::BbCounter2 {
                n,
                d,
                seed,
                source,
                rate_hz,
            } => Self::BbCounter2 {
                n,
                d,
                seed,
                source: enc_clk(source),
                rate_hz,
            },
            PatchModule::BbPipeline {
                delay,
                spread,
                loop_on,
                source,
                rate_hz,
            } => Self::BbPipeline {
                delay,
                spread,
                loop_on,
                source: enc_clk(source),
                rate_hz,
            },
            PatchModule::BbFan {
                length,
                count_down,
                seed,
                hold_unselected,
                glitch,
                source,
                rate_hz,
            } => Self::BbFan {
                length,
                count_down,
                seed,
                hold_unselected,
                glitch,
                source: enc_clk(source),
                rate_hz,
            },
            PatchModule::BbLattice {
                steps,
                jump_mode,
                dir_h_down,
                dir_v_down,
                slew_a_s,
                slew_b_s,
                seed,
                source,
                rate_hz,
            } => Self::BbLattice {
                steps,
                load_mode: jump_mode == LatticeJumpMode::Load,
                dir_h_down,
                dir_v_down,
                slew_a_s,
                slew_b_s,
                seed,
                source: enc_clk(source),
                rate_hz,
            },
            PatchModule::BbParallelSum {
                mask,
                xnor_sense,
                threshold_v,
                weights,
                hot,
                seed,
                source,
                rate_hz,
            } => Self::BbParallelSum {
                mask,
                xnor_sense,
                threshold_v,
                weights,
                hot,
                seed,
                source: enc_clk(source),
                rate_hz,
            },
            PatchModule::BbWheel {
                loop_length,
                offset,
                stride,
                seed,
                source,
                rate_hz,
            } => Self::BbWheel {
                loop_length,
                offset,
                stride,
                seed,
                source: enc_clk(source),
                rate_hz,
            },
            PatchModule::BbRoulette {
                f_max_hz,
                filter_kohm,
                cap_scale,
            } => Self::BbRoulette {
                f_max_hz,
                filter_kohm,
                cap_scale,
            },
            PatchModule::BbShield { root, flaw } => Self::BbShield { root, flaw },
            PatchModule::BbSigil { path, reverse } => Self::BbSigil { path, reverse },
            PatchModule::BbWatchtower { table, offset } => Self::BbWatchtower { table, offset },
            PatchModule::BbDream { auto } => Self::BbDream { auto },
            PatchModule::Kinetic { params: leviathan_dsp::kinetic::Params { drive, coupling, damping, threshold, rate, root, gain } } =>
                Self::Kinetic { drive, coupling, damping, threshold, rate, root, gain },
            PatchModule::DoubleHelix { params: leviathan_dsp::helix::Params { turns, rotation, reach, coupling, stride, rate, root, gain } } =>
                Self::DoubleHelix { turns, rotation, reach, coupling, stride, rate, root, gain },
            PatchModule::BbYarrow { seed, mode, coins } => Self::BbYarrow { seed, mode, coins },
            PatchModule::BbKamea {
                order,
                scan,
                columns,
                offset,
                morph,
                gain,
            } => Self::BbKamea {
                order,
                scan,
                columns,
                offset,
                morph,
                gain,
            },
            PatchModule::BbNamagiri {
                params,
                source,
                rate_hz,
            } => Self::BbNamagiri {
                radius: params.radius,
                angle_turns: params.angle_turns,
                depth: params.depth,
                root_midi: params.root_midi,
                span_semi: params.span_semi,
                thresh: params.thresh,
                settle_v: params.settle_v,
                source: enc_clk(source),
                rate_hz,
            },
            PatchModule::K2000Vast {
                preset,
                mono,
                portamento_keys_s,
                gain,
            } => Self::K2000Vast {
                preset: preset as u8,
                mono,
                portamento_keys_s,
                gain,
            },
            PatchModule::Es5505Chip {
                bank,
                clock_scale,
                cutoff,
                loop_on,
                gain,
            } => Self::Es5505Chip {
                bank,
                clock_scale,
                cutoff,
                loop_on,
                gain,
            },
            PatchModule::PvxVoice {
                wave_mix,
                cutoff,
                resonance,
                drive,
                bandpass,
                decay,
            } => Self::PvxVoice {
                wave_mix,
                cutoff,
                resonance,
                drive,
                bandpass,
                decay,
            },
            PatchModule::GenesisPcmDac { mode } => match mode {
                PcmMode::Bypass => Self::GenesisPcmDac {
                    kind: 0,
                    rate_hz: 13_300.0,
                    jitter: 0.15,
                    ladder: true,
                    prefilter: true,
                },
                PcmMode::Linear9 => Self::GenesisPcmDac {
                    kind: 1,
                    rate_hz: 13_300.0,
                    jitter: 0.15,
                    ladder: true,
                    prefilter: true,
                },
                PcmMode::Ladder9 => Self::GenesisPcmDac {
                    kind: 2,
                    rate_hz: 13_300.0,
                    jitter: 0.15,
                    ladder: true,
                    prefilter: true,
                },
                PcmMode::Pcm8 {
                    rate_hz,
                    jitter,
                    ladder,
                    prefilter,
                } => Self::GenesisPcmDac {
                    kind: 3,
                    rate_hz,
                    jitter,
                    ladder,
                    prefilter,
                },
            },
            PatchModule::GenesisBoard { model } => {
                let id = match model {
                    BoardModel::Raw => 0,
                    BoardModel::Model1Va2 => 1,
                    BoardModel::Model1Va6 => 2,
                    BoardModel::Model2Va1 => 3,
                };
                Self::GenesisBoard { model: id }
            }
            PatchModule::CrtSpeaker { model } => {
                let id = match model {
                    CrtModel::Off => 0,
                    CrtModel::Bedroom13Inch => 1,
                    CrtModel::Trinitron20Inch => 2,
                };
                Self::CrtSpeaker { model: id }
            }
            PatchModule::DacStage {
                profile,
                clock_hold,
                drive,
            } => match profile {
                ConverterProfile::Bypass => Self::DacStage {
                    kind: 0,
                    bits: 12,
                    skew: 0.3,
                    track: 0.2,
                    clock_hold,
                    drive,
                },
                ConverterProfile::R2rOffset { skew } => Self::DacStage {
                    kind: 1,
                    bits: 12,
                    skew,
                    track: 0.2,
                    clock_hold,
                    drive,
                },
                ConverterProfile::Ym3012Fp => Self::DacStage {
                    kind: 2,
                    bits: 12,
                    skew: 0.3,
                    track: 0.2,
                    clock_hold,
                    drive,
                },
                ConverterProfile::CzProvisional { range, track } => Self::DacStage {
                    kind: if range == CzRange::Syllabic { 4 } else { 3 },
                    bits: 12,
                    skew: 0.3,
                    track,
                    clock_hold,
                    drive,
                },
                ConverterProfile::LinearSigned { bits } => Self::DacStage {
                    kind: 5,
                    bits,
                    skew: 0.3,
                    track: 0.2,
                    clock_hold,
                    drive,
                },
            },
            PatchModule::OtisCapture {
                slot,
                beats,
                source,
                gain,
                ..
            } => Self::OtisCapture {
                slot,
                beats,
                source: source as u8,
                gain,
            },
            PatchModule::BesselMembrane { base_hz, params } => Self::BesselMembrane {
                base_hz,
                params: params.into(),
            },
            PatchModule::Cathedral { params } => Self::Cathedral { params },
            PatchModule::Waveset { params } => Self::Waveset { params },
            PatchModule::Tau { params } => Self::Tau { params },
            PatchModule::Aggregate { params } => Self::Aggregate { params },
            PatchModule::DisorderResonator { base_hz, params } => Self::DisorderResonator {
                base_hz,
                params: params.into(),
            },
            PatchModule::Gendyn { params } => Self::Gendyn { params },
            PatchModule::Parametron { params } => Self::Parametron { params: params.into() },
            PatchModule::Plugin => Self::Plugin,
            PatchModule::CodaVowel { params } => Self::CodaVowel {
                params: params.into(),
            },
            PatchModule::BeaterImpulse { base_hz, params } => Self::BeaterImpulse {
                base_hz,
                params: params.into(),
            },
            PatchModule::DualAvOsc { params } => Self::DualAvOsc {
                params: params.into(),
            },
            PatchModule::MurzinAns { params } => Self::MurzinAns {
                params: params.into(),
            },
            PatchModule::K2600Kb3 {
                drawbars,
                percussion,
                percussion_high,
                percussion_fast,
                keyclick,
                gain,
            } => Self::K2600Kb3 {
                drawbars,
                percussion,
                percussion_high,
                percussion_fast,
                keyclick,
                gain,
            },
            PatchModule::AquiferSwarm { params } => Self::AquiferSwarm {
                params: params.into(),
            },
            PatchModule::DroidGraph { params } => Self::DroidGraph {
                params: params.into(),
            },
            PatchModule::Delay { params } => Self::Delay { params: params.into() },
            PatchModule::Cz5000 { tone_a, tone_b, perf } => Self::Cz5000 {
                tone_a: tone_a.into(), tone_b: tone_b.into(),
                perf: crate::cz5000_ui::StoredPerformance(perf),
            },
            PatchModule::Esq1Osc { patch, sources } => Self::Esq1Osc { patch: patch.into(), sources },
            PatchModule::Esq1Filter { cutoff_hz, resonance } => Self::Esq1Filter { cutoff_hz, resonance },
            PatchModule::Esq1Envelope { env, reset } => Self::Esq1Envelope { env, reset },
            PatchModule::Esq1Lfo { regs } => Self::Esq1Lfo { regs },
            PatchModule::Esq1Dca { level, pan } => Self::Esq1Dca { level, pan },
            PatchModule::IonFilter { kind, cutoff_hz, resonance } => Self::IonFilter {
                kind: crate::ion_patch_ui::filter_index(kind),
                cutoff_hz,
                resonance,
            },
            PatchModule::IonOsc { oscs, sync, fm, fm_amt, drift } => Self::IonOsc {
                oscs: oscs.map(Into::into),
                sync: crate::ion_patch_ui::sync_index(sync),
                fm: crate::ion_patch_ui::fm_index(fm),
                fm_amt,
                drift,
            },
            PatchModule::IonDrive { kind, level, output } => Self::IonDrive {
                kind: crate::ion_patch_ui::drive_index(kind),
                level,
                output,
            },
            PatchModule::IonEnvelope { env } => Self::IonEnvelope { env: env.into() },
            PatchModule::IonLfo { rate_hz } => Self::IonLfo { rate_hz },
            PatchModule::Mn3209Chorus { params } => Self::Mn3209Chorus {
                params: crate::cz5000_ui::StoredChorus(params),
            },
            PatchModule::Esq1Voice { patch, wave_scan_mode, bytebus_modes, performance } => Self::Esq1Voice {
                patch: patch.into(), wave_scan_mode, bytebus_modes, performance,
            },
            PatchModule::PickupLooper {
                feedback,
                beats,
                gain,
            } => Self::PickupLooper {
                feedback,
                beats,
                gain,
            },
        }
    }
}

impl From<StoredModule> for PatchModule {
    fn from(s: StoredModule) -> Self {
        match s {
            StoredModule::Probe { name } => Self::Probe {
                name: leviathan_dsp::patchbay::ProbeName::new(&name).unwrap_or_default(),
            },
            StoredModule::Drive { params } => Self::Drive { params: params.0 },
            StoredModule::Vca { gain_db, exponential } => Self::Vca { gain_db, exponential },
            StoredModule::Mixer { levels, pans } => Self::Mixer { levels, pans },
            StoredModule::Seance {
                fft_size,
                seed,
                mix,
                slots,
                release_ms,
            } => Self::Seance {
                size: FftSize::nearest(fft_size),
                seed: seed % 1000,
                mix: mix.clamp(0.0, 1.0),
                slots: slots.map(SeanceSlotConfig::from),
                release_ms,
            },
            StoredModule::BbRegister {
                seed,
                source,
                rate_hz,
            } => Self::BbRegister {
                seed,
                source: dec_clk(source),
                rate_hz,
            },
            StoredModule::BbConverter {
                range_10v,
                adc_gain,
                adc_offset_v,
                dac_gain,
                dac_offset_v,
                clocked_adc,
            } => Self::BbConverter {
                params: ConverterParams {
                    range_10v,
                    adc_gain,
                    adc_offset_v,
                    dac_gain,
                    dac_offset_v,
                    clocked_adc,
                },
            },
            StoredModule::BbAdapter {
                in_fmt,
                out_fmt,
                bit_map,
                keep_mask,
                xor_mask,
                idle_word,
                cz_track_pct,
                source,
                rate_hz,
            } => Self::BbAdapter {
                params: AdapterParams {
                    input_fmt: dec_fmt(in_fmt),
                    output_fmt: dec_fmt(out_fmt),
                    bit_map,
                    keep_mask,
                    xor_mask,
                    idle_word,
                    cz_track_pct,
                },
                source: dec_clk(source),
                rate_hz,
            },
            StoredModule::BbLookup {
                family,
                shape,
                phase,
                seed,
                jump_bit,
            } => Self::BbLookup {
                family: LookupFamily::ALL
                    .get(usize::from(family))
                    .copied()
                    .unwrap_or_default(),
                shape,
                phase,
                seed,
                jump_bit,
            },
            StoredModule::BbLookup2 {
                family,
                shape,
                b_word,
            } => Self::BbLookup2 {
                family: Lookup2Family::ALL
                    .get(usize::from(family))
                    .copied()
                    .unwrap_or_default(),
                shape,
                b_word,
            },
            StoredModule::BbSwitch {
                mode,
                sel_bit,
                b_word,
                c_word,
            } => Self::BbSwitch {
                mode: match mode {
                    1 => SwitchMode::Bits,
                    2 => SwitchMode::Mix,
                    _ => SwitchMode::Select,
                },
                sel_bit,
                b_word,
                c_word,
            },
            StoredModule::BbCounter {
                mode,
                inc,
                modulus,
                seed,
                source,
                rate_hz,
            } => Self::BbCounter {
                mode: match mode {
                    1 => CounterRunMode::OneShot,
                    2 => CounterRunMode::Pendulum,
                    _ => CounterRunMode::Loop,
                },
                inc,
                modulus,
                seed,
                source: dec_clk(source),
                rate_hz,
            },
            StoredModule::BbCounter2 {
                n,
                d,
                seed,
                source,
                rate_hz,
            } => Self::BbCounter2 {
                n,
                d,
                seed,
                source: dec_clk(source),
                rate_hz,
            },
            StoredModule::BbPipeline {
                delay,
                spread,
                loop_on,
                source,
                rate_hz,
            } => Self::BbPipeline {
                delay,
                spread,
                loop_on,
                source: dec_clk(source),
                rate_hz,
            },
            StoredModule::BbFan {
                length,
                count_down,
                seed,
                hold_unselected,
                glitch,
                source,
                rate_hz,
            } => Self::BbFan {
                length,
                count_down,
                seed,
                hold_unselected,
                glitch,
                source: dec_clk(source),
                rate_hz,
            },
            StoredModule::BbLattice {
                steps,
                load_mode,
                dir_h_down,
                dir_v_down,
                slew_a_s,
                slew_b_s,
                seed,
                source,
                rate_hz,
            } => Self::BbLattice {
                steps,
                jump_mode: if load_mode {
                    LatticeJumpMode::Load
                } else {
                    LatticeJumpMode::Follow
                },
                dir_h_down,
                dir_v_down,
                slew_a_s,
                slew_b_s,
                seed,
                source: dec_clk(source),
                rate_hz,
            },
            StoredModule::BbParallelSum {
                mask,
                xnor_sense,
                threshold_v,
                weights,
                hot,
                seed,
                source,
                rate_hz,
            } => Self::BbParallelSum {
                mask,
                xnor_sense,
                threshold_v,
                weights,
                hot,
                seed,
                source: dec_clk(source),
                rate_hz,
            },
            StoredModule::BbWheel {
                loop_length,
                offset,
                stride,
                seed,
                source,
                rate_hz,
            } => Self::BbWheel {
                loop_length,
                offset,
                stride,
                seed,
                source: dec_clk(source),
                rate_hz,
            },
            StoredModule::BbRoulette {
                f_max_hz,
                filter_kohm,
                cap_scale,
            } => Self::BbRoulette {
                f_max_hz,
                filter_kohm,
                cap_scale,
            },
            StoredModule::BbShield { root, flaw } => Self::BbShield { root, flaw },
            StoredModule::BbSigil { path, reverse } => Self::BbSigil { path, reverse },
            StoredModule::BbWatchtower { table, offset } => Self::BbWatchtower { table, offset },
            StoredModule::BbDream { auto } => Self::BbDream { auto },
            StoredModule::Kinetic { drive, coupling, damping, threshold, rate, root, gain } =>
                Self::Kinetic { params: leviathan_dsp::kinetic::Params { drive, coupling, damping, threshold, rate, root, gain } },
            StoredModule::DoubleHelix { turns, rotation, reach, coupling, stride, rate, root, gain } =>
                Self::DoubleHelix { params: leviathan_dsp::helix::Params { turns, rotation, reach, coupling, stride, rate, root, gain } },
            StoredModule::BbYarrow { seed, mode, coins } => Self::BbYarrow { seed, mode, coins },
            StoredModule::BbKamea {
                order,
                scan,
                columns,
                offset,
                morph,
                gain,
            } => Self::BbKamea {
                order,
                scan,
                columns,
                offset,
                morph,
                gain,
            },
            StoredModule::BbNamagiri {
                radius,
                angle_turns,
                depth,
                root_midi,
                span_semi,
                thresh,
                settle_v,
                source,
                rate_hz,
            } => Self::BbNamagiri {
                params: NamagiriParams {
                    radius,
                    angle_turns,
                    depth,
                    root_midi,
                    span_semi,
                    thresh,
                    settle_v,
                },
                source: dec_clk(source),
                rate_hz,
            },
            StoredModule::K2000Vast {
                preset,
                mono,
                portamento_keys_s,
                gain,
            } => Self::K2000Vast {
                preset: K2000Preset::ALL
                    .get(usize::from(preset))
                    .copied()
                    .unwrap_or_default(),
                mono,
                portamento_keys_s,
                gain,
            },
            StoredModule::Es5505Chip {
                bank,
                clock_scale,
                cutoff,
                loop_on,
                gain,
            } => Self::Es5505Chip {
                bank,
                clock_scale,
                cutoff,
                loop_on,
                gain,
            },
            StoredModule::PvxVoice {
                wave_mix,
                cutoff,
                resonance,
                drive,
                bandpass,
                decay,
            } => Self::PvxVoice {
                wave_mix,
                cutoff,
                resonance,
                drive,
                bandpass,
                decay,
            },
            StoredModule::GenesisPcmDac {
                kind,
                rate_hz,
                jitter,
                ladder,
                prefilter,
            } => Self::GenesisPcmDac {
                mode: match kind {
                    1 => PcmMode::Linear9,
                    2 => PcmMode::Ladder9,
                    3 => PcmMode::Pcm8 {
                        rate_hz,
                        jitter,
                        ladder,
                        prefilter,
                    },
                    _ => PcmMode::Bypass,
                },
            },
            StoredModule::GenesisBoard { model } => Self::GenesisBoard {
                model: match model {
                    1 => BoardModel::Model1Va2,
                    2 => BoardModel::Model1Va6,
                    3 => BoardModel::Model2Va1,
                    _ => BoardModel::Raw,
                },
            },
            StoredModule::CrtSpeaker { model } => Self::CrtSpeaker {
                model: match model {
                    1 => CrtModel::Bedroom13Inch,
                    2 => CrtModel::Trinitron20Inch,
                    _ => CrtModel::Off,
                },
            },
            StoredModule::DacStage {
                kind,
                bits,
                skew,
                track,
                clock_hold,
                drive,
            } => Self::DacStage {
                profile: match kind {
                    1 => ConverterProfile::R2rOffset { skew },
                    2 => ConverterProfile::Ym3012Fp,
                    3 => ConverterProfile::CzProvisional {
                        range: CzRange::Instantaneous,
                        track,
                    },
                    4 => ConverterProfile::CzProvisional {
                        range: CzRange::Syllabic,
                        track,
                    },
                    5 => ConverterProfile::LinearSigned {
                        bits: bits.clamp(4, 16),
                    },
                    _ => ConverterProfile::Bypass,
                },
                clock_hold,
                drive,
            },
            StoredModule::OtisCapture {
                slot,
                beats,
                source,
                gain,
            } => Self::OtisCapture {
                slot: slot.min(7),
                beats,
                source: match source {
                    1 => OtisCaptureSource::KitOut,
                    2 => OtisCaptureSource::InPlusKit,
                    _ => OtisCaptureSource::ExternalIn,
                },
                gain,
                arm_latch: 0,
            },
            // Preserve stored values so validation rejects malformed patches
            // instead of silently changing their sound during conversion.
            StoredModule::BesselMembrane { base_hz, params } => Self::BesselMembrane {
                base_hz,
                params: params.into(),
            },
            StoredModule::Cathedral { params } => Self::Cathedral { params },
            StoredModule::Waveset { params } => Self::Waveset { params },
            StoredModule::Tau { params } => Self::Tau { params },
            StoredModule::Aggregate { params } => Self::Aggregate { params },
            StoredModule::DisorderResonator { base_hz, params } => Self::DisorderResonator {
                base_hz,
                params: params.into(),
            },
            StoredModule::Gendyn { params } => Self::Gendyn { params },
            StoredModule::Parametron { params } => Self::Parametron { params: params.into() },
            StoredModule::Plugin => Self::Plugin,
            StoredModule::CodaVowel { params } => Self::CodaVowel {
                params: params.into(),
            },
            StoredModule::BeaterImpulse { base_hz, params } => Self::BeaterImpulse {
                base_hz,
                params: params.into(),
            },
            StoredModule::DualAvOsc { params } => Self::DualAvOsc {
                params: params.into(),
            },
            StoredModule::MurzinAns { params } => Self::MurzinAns {
                params: params.into(),
            },
            StoredModule::K2600Kb3 {
                drawbars,
                percussion,
                percussion_high,
                percussion_fast,
                keyclick,
                gain,
            } => Self::K2600Kb3 {
                drawbars,
                percussion,
                percussion_high,
                percussion_fast,
                keyclick,
                gain,
            },
            StoredModule::AquiferSwarm { params } => Self::AquiferSwarm {
                params: params.into(),
            },
            StoredModule::DroidGraph { params } => Self::DroidGraph {
                params: params.into(),
            },
            StoredModule::Delay { params } => Self::Delay { params: params.into() },
            StoredModule::Cz5000 { tone_a, tone_b, perf } => Self::Cz5000 {
                tone_a: tone_a.tone(), tone_b: tone_b.tone(), perf: perf.0,
            },
            StoredModule::Mn3209Chorus { params } => Self::Mn3209Chorus { params: params.0 },
            StoredModule::Esq1Osc { patch, sources } => Self::Esq1Osc { patch: patch.patch(), sources },
            StoredModule::Esq1Filter { cutoff_hz, resonance } => Self::Esq1Filter { cutoff_hz, resonance },
            StoredModule::Esq1Envelope { env, reset } => Self::Esq1Envelope { env, reset },
            StoredModule::Esq1Lfo { regs } => Self::Esq1Lfo { regs },
            StoredModule::Esq1Dca { level, pan } => Self::Esq1Dca { level, pan },
            StoredModule::IonFilter { kind, cutoff_hz, resonance } => Self::IonFilter {
                kind: crate::ion_patch_ui::filter_from_index(kind),
                cutoff_hz,
                resonance,
            },
            StoredModule::IonOsc { oscs, sync, fm, fm_amt, drift } => Self::IonOsc {
                oscs: oscs.map(Into::into),
                sync: crate::ion_patch_ui::sync_from_index(sync),
                fm: crate::ion_patch_ui::fm_from_index(fm),
                fm_amt,
                drift,
            },
            StoredModule::IonDrive { kind, level, output } => Self::IonDrive {
                kind: crate::ion_patch_ui::drive_from_index(kind),
                level,
                output,
            },
            StoredModule::IonEnvelope { env } => Self::IonEnvelope { env: env.into() },
            StoredModule::IonLfo { rate_hz } => Self::IonLfo { rate_hz },
            StoredModule::Esq1Voice { patch, wave_scan_mode, bytebus_modes, performance } => Self::Esq1Voice {
                patch: patch.patch(), wave_scan_mode, bytebus_modes, performance,
            },
            StoredModule::PickupLooper {
                feedback,
                beats,
                gain,
            } => Self::PickupLooper {
                feedback,
                beats,
                gain,
            },
        }
    }
}

impl PatchSettings {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn is_valid(&self) -> bool {
        self.version == 1
            && self.plugins.iter().all(|p| p.valid_motion())
            && self.next_node_id <= u16::MAX as u32 + 1
            && (self.next_node_id == 0 || self.nodes.iter().all(|n| u32::from(n.id) < self.next_node_id))
            && self.nodes.len() <= MAX_PATCH_NODES
            && self.cables.len() <= MAX_PATCH_CABLES
            && self.aux_gain.is_finite()
            && (0.0..=1.5).contains(&self.aux_gain)
            && self
                .nodes
                .iter()
                .all(|n| n.pos[0].is_finite() && n.pos[1].is_finite())
            && self
                .nodes
                .iter()
                .all(|n| StoredModule::from(PatchModule::from(n.module.clone())) == n.module)
            && self.to_graph().compile_error.is_none()
    }

    pub fn to_graph(&self) -> PatchGraph {
        let mut g = PatchGraph {
            enabled: self.enabled,
            aux_gain: self.aux_gain.clamp(0.0, 1.5),
            lane_return_modes: self.lane_return_modes.map(|mode| mode.0),
            voicings: self.voicings,
            ..PatchGraph::default()
        };
        let n = self.nodes.len().min(MAX_PATCH_NODES);
        for i in 0..n {
            g.nodes[i] = PatchNodeDef {
                id: self.nodes[i].id,
                pos: self.nodes[i].pos,
                bypassed: self.nodes[i].bypassed,
                run_mode: self.nodes[i].run_mode,
                module: PatchModule::from(self.nodes[i].module.clone()),
            };
        }
        g.node_count = n as u8;
        let c = self.cables.len().min(MAX_PATCH_CABLES);
        for i in 0..c {
            g.cables[i] = PatchCable {
                source: PatchSource::from(self.cables[i].source),
                dest: PatchDest::from(self.cables[i].dest),
            };
        }
        g.cable_count = c as u8;
        g.compile();
        g
    }

    pub fn from_graph(g: &PatchGraph, layout: PatchLayoutMode) -> Self {
        let n = usize::from(g.node_count).min(MAX_PATCH_NODES);
        let c = usize::from(g.cable_count).min(MAX_PATCH_CABLES);
        Self {
            version: 1,
            enabled: g.enabled,
            aux_gain: g.aux_gain,
            lane_return_modes: g.lane_return_modes.map(crate::drive_file::StoredReturnMode),
            voicings: g.voicings,
            layout,
            next_node_id: next_id_after_graph(g),
            nodes: (0..n)
                .map(|i| StoredNode {
                    id: g.nodes[i].id,
                    pos: g.nodes[i].pos,
                    bypassed: g.nodes[i].bypassed,
                    run_mode: g.nodes[i].run_mode,
                    module: StoredModule::from(g.nodes[i].module),
                })
                .collect(),
            cables: (0..c)
                .map(|i| StoredCable {
                    source: StoredSource::from(g.cables[i].source),
                    dest: StoredDest::from(g.cables[i].dest),
                })
                .collect(),
            plugins: Vec::new(),
        }
    }
}

fn next_id_after_graph(graph: &PatchGraph) -> u32 {
    graph.nodes[..usize::from(graph.node_count).min(MAX_PATCH_NODES)]
        .iter().map(|node| u32::from(node.id) + 1).max().unwrap_or(1)
}

// ============================================================================
// 3. Interactive Dual-Screen / Split Visual Patching Studio (`PatchStudioUi`)
// ============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PendingWire {
    FromSource(PatchSource, SignalKind),
    FromDest(PatchDest, SignalKind),
}

#[derive(Clone, Copy, Default)]
enum CanvasAction {
    #[default]
    Fit,
    None,
    Zoom(f32),
    ActualSize,
    Focus,
}

#[derive(Clone, Copy)]
struct PaletteMenuBar {
    id: egui::Id,
    viewport: egui::ViewportId,
    layout: PatchLayoutMode,
    last_pass: u64,
}

fn patch_change_label(before: &PatchGraph, after: &PatchGraph) -> String {
    let old = &before.nodes[..usize::from(before.node_count)];
    let new = &after.nodes[..usize::from(after.node_count)];
    if new.is_empty() && (!old.is_empty() || before.cable_count > 0) && after.cable_count == 0 {
        return "Clear patch".into();
    }
    if new.len() == old.len() + 1 && old.iter().all(|node| new.contains(node)) {
        let node = new.iter().find(|node| !old.contains(node)).unwrap();
        return format!("Add {} #{}", node.module.title(), node.id);
    }
    if old.len() == new.len() + 1 && new.iter().all(|node| old.contains(node)) {
        let node = old.iter().find(|node| !new.contains(node)).unwrap();
        return format!("Remove {} #{}", node.module.title(), node.id);
    }
    if old.len() != new.len() || old.iter().zip(new).any(|(a, b)| a.id != b.id) {
        return "Load starter patch".into();
    }
    let old_cables = &before.cables[..usize::from(before.cable_count)];
    let new_cables = &after.cables[..usize::from(after.cable_count)];
    if old_cables != new_cables {
        return if new_cables.len() < old_cables.len() { "Disconnect cables" } else { "Connect cable" }.into();
    }
    if before.enabled != after.enabled {
        return if after.enabled { "Activate patch" } else { "Disable patch" }.into();
    }
    if before.aux_gain != after.aux_gain { return "Patch auxiliary gain".into(); }
    if before.voicings != after.voicings { return "Edit voicing memory".into(); }
    if before.lane_return_modes != after.lane_return_modes { return "Lane return mode".into(); }
    for (a, b) in old.iter().zip(new) {
        if a.run_mode != b.run_mode {
            return format!("{} #{}: {}", b.module.title(), b.id,
                if b.run_mode == RunMode::Composition { "Follow composition" } else { "Free running" });
        }
        if a.module != b.module || a.bypassed != b.bypassed {
            if let (PatchModule::MurzinAns { params: a }, PatchModule::MurzinAns { params: b }) = (a.module, b.module) {
                if let Some(preset) = leviathan_dsp::murzin_ans::AnsPreset::ALL.into_iter().find(|p| p.params() == b) {
                    return format!("ANS plate: {}", preset.label());
                }
                if a.stroke_count > 0 && b.stroke_count == 0 { return "Clear ANS plate".into(); }
                if a.strokes != b.strokes || a.stroke_count != b.stroke_count {
                    if b.stroke_count < a.stroke_count { return "Remove ANS stroke".into(); }
                    let erased = b.stroke_count > 0 && b.strokes[usize::from(b.stroke_count) - 1].intensity == 0;
                    return if erased { "Erase ANS stroke" } else { "Scratch ANS stroke" }.into();
                }
            }
            if let (PatchModule::AquiferSwarm { .. }, PatchModule::AquiferSwarm { params: b }) = (a.module, b.module) {
                if let Some(preset) = leviathan_dsp::aquifer_swarm::AquiferPreset::ALL.into_iter().find(|p| p.params() == b) {
                    return format!("Aquifer swarm: {}", preset.label());
                }
            }
            return format!("Edit {} #{}", b.module.title(), b.id);
        }
        if a.pos != b.pos { return format!("Move {} #{}", b.module.title(), b.id); }
    }
    "Edit patch".into()
}

fn same_audio_configuration(before: &PatchGraph, after: &PatchGraph) -> bool {
    let mut positions_ignored = *before;
    for (old, new) in positions_ignored.nodes.iter_mut().zip(&after.nodes) {
        old.pos = new.pos;
    }
    positions_ignored == *after
}

#[derive(Clone, PartialEq)]
struct PatchEditState {
    graph: PatchGraph,
    shader: Option<Arc<crate::project::CustomShader>>,
    route: crate::shader_bus::Route,
}

/// Ephemeral live A/V bridge state passed from `LeviathanApp` into Patch Studio.
/// Never serialized into `PatchGraph` or sent to the real-time audio thread.
#[derive(Clone, Default)]
pub struct AvPatchState {
    pub preview_tex: Option<egui::TextureId>,
    pub shader_route: crate::shader_bus::Route,
    pub shader_rotation: u16,
    pub shader_latched_word: Option<u8>,
    pub chladni_shader_active: bool,
    pub aquifer_shader_active: bool,
    pub scope: leviathan_gpu::AudioScopeSnapshot,
}

pub struct PatchStudioUi {
    pub(super) plugins: crate::plugin_ui::PluginRack,
    pub tracker_lane: usize,
    pub(super) cable_monitor: crate::cable_monitor::Monitor,
    pub(super) trace_mode: crate::signal_trace::Mode,
    pub graph: PatchGraph,
    /// Deliberately not part of undo: IDs must never be reassigned to another node.
    next_node_id: u32,
    pub layout: PatchLayoutMode,
    pub selected_node: Option<u16>,
    pending_wire: Option<PendingWire>,
    dragging_node: Option<(u16, egui::Vec2)>,
    pub status_msg: String,
    // View navigation never enters the saved graph or the audio command stream.
    scene_rect: egui::Rect,
    canvas_action: CanvasAction,
    view_scale: f32,
    inspector_height: f32,
    palette_menu_bar: Option<PaletteMenuBar>,
    probe_readings: Vec<(u16, leviathan_dsp::audio_analysis::ProbeReading)>,
    av_state: AvPatchState,
    history: History<PatchEditState>,
    history_restored: bool,
    history_layout_only: bool,
    custom_shader: Option<Arc<crate::project::CustomShader>>,
    history_shader_update: Option<Option<crate::project::CustomShader>>,
    history_route_update: Option<crate::shader_bus::Route>,
}

impl Default for PatchStudioUi {
    fn default() -> Self {
        Self {
            graph: PatchGraph::default(),
            plugins: Default::default(),
            tracker_lane: 0,
            trace_mode: Default::default(),
            cable_monitor: Default::default(),
            next_node_id: 1,
            layout: PatchLayoutMode::Off,
            selected_node: None,
            pending_wire: None,
            dragging_node: None,
            status_msg: String::new(),
            scene_rect: egui::Rect::ZERO,
            canvas_action: CanvasAction::Fit,
            view_scale: 1.0,
            inspector_height: 250.0,
            palette_menu_bar: None,
            probe_readings: Vec::new(),
            av_state: AvPatchState::default(),
            history: History::default(),
            history_restored: false,
            history_layout_only: false,
            custom_shader: None,
            history_shader_update: None,
            history_route_update: None,
        }
    }
}

#[derive(Default)]
pub struct StudioFrameActions {
    pub graph_changed: bool,
    /// Saved node positions or window layout changed without changing audio.
    pub layout_changed: bool,
    pub entered_right_window: bool,
    pub toggle_play: bool,
    pub play_from_cursor: bool,
    pub reset_transport: bool,
    pub open_scene_deck: bool,
    pub open_visual_studio: bool,
    pub shader_route_update: Option<crate::shader_bus::Route>,
    pub toggle_chladni_shader: bool,
    pub toggle_aquifer_shader: bool,
    pub show_shield_scene: bool,
    pub custom_shader_update: Option<Option<crate::project::CustomShader>>,
}

impl PatchStudioUi {
    pub fn set_av_state(&mut self, av_state: AvPatchState) {
        self.av_state = av_state;
    }

    pub fn set_custom_shader(&mut self, shader: Option<&crate::project::CustomShader>) {
        if self.custom_shader.as_deref() != shader {
            self.custom_shader = shader.cloned().map(Arc::new);
        }
    }

    fn edit_state(&self) -> PatchEditState {
        PatchEditState { graph: self.graph, shader: self.custom_shader.clone(), route: self.av_state.shader_route }
    }

    pub fn restore(&mut self, settings: &PatchSettings) {
        self.history = History::default();
        self.history_restored = false;
        self.history_layout_only = false;
        self.history_shader_update = None;
        self.history_route_update = None;
        self.status_msg.clear();
        self.graph = settings.to_graph();
        self.plugins.restore(&settings.plugins);
        self.next_node_id = settings.next_node_id.max(next_id_after_graph(&self.graph));
        if let Err(error) = leviathan_dsp::patchbay::validate_runtime(&self.graph) {
            self.graph.enabled = false;
            self.status_msg = format!(
                "Graph disabled: {}",
                describe_runtime_error(&self.graph, &error)
            );
        }
        self.layout =
            if cfg!(target_os = "android") && settings.layout == PatchLayoutMode::RightWindow {
                PatchLayoutMode::RightSplit
            } else {
                settings.layout
            };
        self.selected_node = (self.graph.node_count > 0).then(|| self.graph.nodes[0].id);
        self.pending_wire = None;
        self.dragging_node = None;
        self.canvas_action = CanvasAction::Fit;
        self.palette_menu_bar = None;
    }

    pub fn snapshot(&self) -> PatchSettings {
        let mut settings = PatchSettings::from_graph(&self.graph, self.layout);
        settings.next_node_id = self.next_node_id.max(settings.next_node_id);
        settings.plugins = self.plugins.stored(&self.graph);
        settings
    }

    pub fn poll_plugins(&mut self, ctx: &egui::Context, rate: u32, running: bool) -> Vec<crate::audio::AudioCommand> {
        self.plugins.poll(ctx, &self.graph, rate, running)
    }

    /// Imported files can retain controls for nodes that are no longer in the
    /// graph. Reserve those identities before allocating any new module.
    pub fn reserve_control_targets(&mut self, patterns: &[leviathan_core::Pattern]) {
        for pattern in patterns {
            for lane in &pattern.controls.lanes {
                if let leviathan_core::control::ControlTarget::Patch { node, .. } = lane.target {
                    self.next_node_id = self.next_node_id.max(u32::from(node) + 1);
                }
            }
        }
    }

    pub fn read_history_shortcut(&mut self, ctx: &egui::Context) {
        if self.layout != PatchLayoutMode::Off
            && editing_history::scope(ctx) == HistoryScope::Patch
            && !self.menu_open(ctx)
        {
            if let Some(action) = HistoryAction::read(ctx) {
                self.step_history(action);
            }
        }
    }

    fn step_history(&mut self, action: HistoryAction) {
        let before = self.graph;
        self.history.finish();
        let (shader_changed, route_changed) = self.history.change_for(action)
            .map(|(before, after)| (before.shader != after.shader, before.route != after.route))
            .unwrap_or_default();
        let mut restored = self.edit_state();
        let label = match action {
            HistoryAction::Undo => self.history.undo(&mut restored),
            HistoryAction::Redo => self.history.redo(&mut restored),
        };
        if let Some(label) = label {
            self.graph = restored.graph;
            self.next_node_id = self.next_node_id.max(next_id_after_graph(&self.graph));
            if shader_changed {
                self.history_shader_update = Some(restored.shader.as_deref().cloned());
            }
            if route_changed {
                self.history_route_update = Some(restored.route);
            }
            let verb = if action == HistoryAction::Undo { "Undid" } else { "Redid" };
            self.status_msg = format!("{verb}: {label}");
            self.pending_wire = None;
            self.dragging_node = None;
            if self.selected_node.is_none_or(|id| self.graph.node_index(id).is_none()) {
                self.selected_node = (self.graph.node_count > 0).then(|| self.graph.nodes[0].id);
            }
            self.history_restored = true;
            self.history_layout_only = same_audio_configuration(&before, &self.graph);
        }
    }

    /// egui 0.31 menu bars do not appear in Memory::any_popup_open(). Only
    /// count a palette drawn in this viewport during the current/previous
    /// pass, so a hidden or moved workspace cannot retain shortcut capture.
    pub fn menu_open(&self, ctx: &egui::Context) -> bool {
        let pass = ctx.cumulative_pass_nr();
        self.layout != PatchLayoutMode::Off && self.palette_menu_bar.is_some_and(|bar| {
            bar.layout == self.layout
                && bar.viewport == ctx.viewport_id()
                && bar.last_pass <= pass
                && pass - bar.last_pass <= 1
                && egui::menu::BarState::load(ctx, bar.id).is_some()
        })
    }

    pub fn read_shortcut(&mut self, ctx: &egui::Context) -> bool {
        if !crate::tracker_focus::owns_keyboard(ctx) || ctx.memory(|m| m.any_popup_open()) || self.menu_open(ctx) {
            return false;
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::SHIFT, egui::Key::F8)) {
            self.layout = if self.layout == PatchLayoutMode::RightWindow {
                PatchLayoutMode::Off
            } else {
                PatchLayoutMode::RightWindow
            };
            editing_history::set_scope(ctx, if self.layout == PatchLayoutMode::Off {
                HistoryScope::Pattern
            } else { HistoryScope::Patch });
            return self.layout == PatchLayoutMode::RightWindow;
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F8)) {
            self.layout = match self.layout {
                PatchLayoutMode::Off => PatchLayoutMode::RightSplit,
                PatchLayoutMode::RightSplit => PatchLayoutMode::RightWindow,
                PatchLayoutMode::RightWindow => PatchLayoutMode::Off,
            };
            editing_history::set_scope(ctx, if self.layout == PatchLayoutMode::Off {
                HistoryScope::Pattern
            } else { HistoryScope::Patch });
            return self.layout == PatchLayoutMode::RightWindow;
        }
        false
    }

    pub fn draw_toolbar_controls(&mut self, ui: &mut egui::Ui) -> bool {
        let prev = self.layout;
        let btn_label = match self.layout {
            PatchLayoutMode::Off => "Patchbay",
            PatchLayoutMode::RightSplit => "Patchbay · Split",
            PatchLayoutMode::RightWindow => "Patchbay · Right Screen",
        };
        ui.menu_button(btn_label, |ui| {
            for (mode, label, tip) in [
                (PatchLayoutMode::Off, "Tracker Only (F8)", "Hide Modular Patch Studio"),
                (
                    PatchLayoutMode::RightSplit,
                    "Split Left/Right (F8)",
                    "Left half Tracker · Right half Modular Patch Studio inside one window",
                ),
                (
                    PatchLayoutMode::RightWindow,
                    "Right Screen Window (Shift+F8)",
                    "Spawn a second native OS window for your right monitor while keeping the left screen pure Tracker",
                ),
            ] {
                if cfg!(target_os="android") && mode==PatchLayoutMode::RightWindow {continue;}
                if ui.selectable_label(self.layout == mode, label).on_hover_text(tip).clicked() {
                    self.layout = mode;
                    editing_history::set_scope(ui.ctx(), if mode == PatchLayoutMode::Off {
                        HistoryScope::Pattern
                    } else { HistoryScope::Patch });
                    ui.close_menu();
                }
            }
        })
        .response
        .on_hover_text("Modular Patch Studio: F8 cycles Tracker / Split / Right Screen · Shift+F8 toggles Right Screen window");
        prev != PatchLayoutMode::RightWindow && self.layout == PatchLayoutMode::RightWindow
    }

    /// Render the Modular Patch Studio in either `RightSplit` (docked right `SidePanel`) or
    /// `RightWindow` (native second OS viewport via `ctx.show_viewport_immediate`).
    pub(crate) fn set_probe_readings(&mut self, readings: &[(u16, leviathan_dsp::audio_analysis::ProbeReading)]) {
        self.probe_readings.clear();
        self.probe_readings.extend_from_slice(readings);
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        playing: bool,
        bpm: f64,
        telemetry: &PatchTelemetry,
        bytebus_studio: &mut crate::bytebus_studio::StudioUi,
    ) -> StudioFrameActions {
        let mut actions = StudioFrameActions::default();
        let previous_layout = self.layout;

        if cfg!(target_os = "android") && self.layout != PatchLayoutMode::Off {
            self.layout = PatchLayoutMode::RightSplit;
            let mut open = true;
            egui::Window::new("Modular Patch Studio")
                .open(&mut open)
                .default_size(ctx.screen_rect().size() * 0.9)
                .resizable(true)
                .show(ctx, |ui| {
                    self.draw_studio_contents(
                        ui,
                        playing,
                        bpm,
                        telemetry,
                        bytebus_studio,
                        &mut actions,
                    )
                });
            if !open {
                self.layout = PatchLayoutMode::Off;
            }
            actions.layout_changed |= self.layout != previous_layout;
            return actions;
        }
        match self.layout {
            PatchLayoutMode::Off => {
                self.history.finish();
                if let Some(bar) = self.palette_menu_bar.take() {
                    egui::menu::BarState::default().store(ctx, bar.id);
                }
            }
            PatchLayoutMode::RightSplit => {
                let screen_w = ctx.screen_rect().width();
                let max_w = Self::split_max_width(screen_w);
                let min_w = 340.0_f32.min(max_w);
                let default_w = (screen_w * 0.50).clamp(min_w, max_w);
                egui::SidePanel::right("modular_patch_studio_split")
                    .resizable(true)
                    .default_width(default_w)
                    .width_range(min_w..=max_w)
                    .show(ctx, |ui| {
                        self.draw_studio_contents(
                            ui,
                            playing,
                            bpm,
                            telemetry,
                            bytebus_studio,
                            &mut actions,
                        );
                    });
            }
            PatchLayoutMode::RightWindow => {
                let viewport_id = egui::ViewportId::from_hash_of("leviathan_modular_patch_studio");
                let builder = egui::ViewportBuilder::default()
                    .with_title("Leviathan · Modular Patch Studio (Right Screen)")
                    .with_inner_size([1280.0, 840.0]);
                ctx.show_viewport_immediate(viewport_id, builder, |vctx, class| {
                    if vctx.input(|i| i.viewport().close_requested()) {
                        self.layout = PatchLayoutMode::Off;
                        return;
                    }
                    self.read_shortcut(vctx);
                    if self.layout != PatchLayoutMode::RightWindow {
                        vctx.request_repaint_of(egui::ViewportId::ROOT);
                        return;
                    }
                    // Allow Space / Shift+Space inside the Right Screen window to control Tracker transport!
                    if !vctx.wants_keyboard_input() && !vctx.memory(|m| m.any_popup_open())
                        && !self.menu_open(vctx)
                    {
                        match crate::workflow_ui::TransportShortcut::read(vctx) {
                            Some(crate::workflow_ui::TransportShortcut::Toggle) => {
                                actions.toggle_play = true
                            }
                            Some(crate::workflow_ui::TransportShortcut::FromCursor) => {
                                actions.play_from_cursor = true
                            }
                            None => {}
                        }
                    }
                    match class {
                        egui::ViewportClass::Embedded => {
                            let mut open = true;
                            egui::Window::new("Leviathan · Modular Patch Studio")
                                .open(&mut open)
                                .default_size([920.0, 680.0])
                                .resizable(true)
                                .show(vctx, |ui| {
                                    self.draw_studio_contents(
                                        ui,
                                        playing,
                                        bpm,
                                        telemetry,
                                        bytebus_studio,
                                        &mut actions,
                                    );
                                });
                            if !open {
                                self.layout = PatchLayoutMode::Off;
                            }
                        }
                        _ => {
                            egui::CentralPanel::default().show(vctx, |ui| {
                                self.draw_studio_contents(
                                    ui,
                                    playing,
                                    bpm,
                                    telemetry,
                                    bytebus_studio,
                                    &mut actions,
                                );
                            });
                        }
                    }
                });
            }
        }

        actions.layout_changed |= self.layout != previous_layout;
        actions
    }

    fn add_module(&mut self, module: PatchModule) -> bool {
        let n = usize::from(self.graph.node_count);
        if n >= MAX_PATCH_NODES {
            self.status_msg = format!("Maximum of {MAX_PATCH_NODES} modules reached in one patch.");
            return false;
        }
        self.next_node_id = self.next_node_id.max(next_id_after_graph(&self.graph));
        let Ok(next_id) = u16::try_from(self.next_node_id) else {
            self.status_msg = "Module IDs are exhausted in this project. Existing control targets are preserved.".into();
            return false;
        };
        self.next_node_id += 1;
        let col = (n % 3) as f32;
        let row = (n / 3) as f32;
        self.graph.nodes[n] = PatchNodeDef {
            id: next_id,
            pos: [230.0 + col * 245.0, 48.0 + row * 195.0],
            bypassed: false,
            run_mode: RunMode::Free,
            module,
        };
        self.graph.node_count += 1;
        if !self.graph.compile() {
            self.status_msg = match (self.graph.compile_error, module) {
                (Some(GraphError::DelayCapacity), _) => delay_capacity_message(),
                (Some(GraphError::ProcessorCapacity), PatchModule::Cz5000 { .. }) =>
                    format!("Maximum of {} CZ-5000 modules per patch, including bypassed modules.", leviathan_dsp::patchbay::MAX_CZ5000_SLOTS),
                (Some(GraphError::ProcessorCapacity), PatchModule::Mn3209Chorus { .. }) =>
                    format!("Maximum of {} standalone MN3209 chorus modules per patch, including bypassed modules.", leviathan_dsp::patchbay::MAX_CHORUS_SLOTS),
                (Some(GraphError::ProcessorCapacity), PatchModule::IonFilter { .. }) =>
                    format!("Maximum of {} Ion filters per patch, including bypassed modules.", leviathan_dsp::patchbay::MAX_ION_FILTER_SLOTS),
                (Some(GraphError::ProcessorCapacity), PatchModule::Cathedral { .. }) =>
                    "One Cathedral cartridge per patch, including bypassed nodes.".into(),
                (Some(GraphError::ProcessorCapacity), PatchModule::Waveset { .. }) =>
                    "One Waveset per patch, including bypassed modules.".into(),
                (Some(GraphError::ProcessorCapacity), PatchModule::Tau { .. }) =>
                    "One Tau Transform per patch, including bypassed modules.".into(),
                (Some(GraphError::ProcessorCapacity), PatchModule::Aggregate { .. }) =>
                    format!("Maximum of {} Aggregate modules per patch, including bypassed modules.", leviathan_dsp::patchbay::MAX_AGGREGATE_SLOTS),
                (Some(GraphError::ProcessorCapacity), PatchModule::DisorderResonator { .. }) =>
                    format!("Maximum of {} Disorder Resonator modules per patch, including bypassed modules.", leviathan_dsp::patchbay::MAX_DISORDER_SLOTS),
                (Some(GraphError::ProcessorCapacity), PatchModule::CodaVowel { .. }) =>
                    format!("Maximum of {} Coda Vowel modules per patch, including bypassed modules.", leviathan_dsp::patchbay::MAX_CODA_VOWEL_SLOTS),
                _ => format!("Module rejected: {:?}", self.graph.compile_error),
            };
            self.graph.node_count -= 1;
            self.graph.compile();
            return false;
        }
        self.selected_node = Some(next_id);
        self.canvas_action = CanvasAction::Focus;
        true
    }

    /// Replacing a patch must not silently redirect controls for an old node to
    /// the unrelated node that happens to occupy the same preset slot.
    fn start_lane_delay(&mut self) -> bool {
        if self.tracker_lane >= NUM_LANES || self.graph.node_count != 0 || self.graph.cable_count != 0 {
            return false;
        }
        let lane = self.tracker_lane as u8;
        let mut graph = self.graph;
        graph.enabled = true;
        graph.nodes[0] = PatchNodeDef {
            id: 1, pos: [280., 150.], bypassed: false, run_mode: RunMode::Free,
            module: PatchModule::Delay { params: DelayParams { mix: 0.3, ..Default::default() } },
        };
        graph.node_count = 1;
        graph.cables[0] = PatchCable {
            source: PatchSource::LaneAudio(lane), dest: PatchDest::NodeIn { node_id: 1, port: 0 },
        };
        graph.cables[1] = PatchCable {
            source: PatchSource::NodeOut { node_id: 1, port: 0 }, dest: PatchDest::LaneAudioReturn(lane),
        };
        graph.cable_count = 2;
        graph.lane_return_modes[self.tracker_lane] = LaneReturnMode::Replace;
        if !self.load_preset(graph, 1) { return false; }
        self.status_msg = format!("Lane {} → Delay → lane return. Adjust Mix below or bypass the module to compare.", lane + 1);
        true
    }

    pub(crate) fn add_plugin(&mut self, info: &leviathan_plugins::Info) -> bool {
        if !self.add_module(PatchModule::Plugin) { return false; }
        let node = self.graph.nodes[usize::from(self.graph.node_count) - 1].id;
        self.plugins.choose(node, info);
        if info.instrument { self.start_instrument(node); }
        true
    }

    /// Make a new plugin instrument audible at once: the selected tracker lane
    /// plays it and hears it back.
    fn start_instrument(&mut self, node_id: u16) {
        let lane = self.tracker_lane.min(NUM_LANES - 1);
        self.plugins.play_from(node_id, lane);
        self.graph.enabled = true;
        self.status_msg = if self.connect(
            PatchSource::NodeOut { node_id, port: 0 }, PatchDest::LaneAudioReturn(lane as u8),
        ) {
            format!("Lane {} now plays this instrument. Choose more lanes below for chords.", lane + 1)
        } else {
            format!("Lane {} plays this instrument. Connect its Out to hear it.", lane + 1)
        };
    }

    fn load_preset(&mut self, mut graph: PatchGraph, selected: u16) -> bool {
        graph.voicings = self.graph.voicings;
        self.next_node_id = self.next_node_id.max(next_id_after_graph(&self.graph));
        let count = usize::from(graph.node_count);
        if self.next_node_id + count as u32 > u16::MAX as u32 + 1 {
            self.status_msg = "Not enough unused module IDs for this preset. Existing controls are preserved.".into();
            return false;
        }
        let old_ids: Vec<u16> = graph.nodes[..count].iter().map(|node| node.id).collect();
        let map = |id: u16| old_ids.iter().position(|old| *old == id)
            .map(|index| (self.next_node_id + index as u32) as u16);
        let selection = map(selected);
        for cable in graph.cables[..usize::from(graph.cable_count)].iter_mut() {
            if let PatchSource::NodeOut { node_id, .. } = &mut cable.source {
                if let Some(new) = map(*node_id) { *node_id = new; }
            }
            if let PatchDest::NodeIn { node_id, .. } = &mut cable.dest {
                if let Some(new) = map(*node_id) { *node_id = new; }
            }
        }
        for (index, node) in graph.nodes[..count].iter_mut().enumerate() {
            node.id = (self.next_node_id + index as u32) as u16;
        }
        if !graph.compile() {
            self.status_msg = "The preset could not be compiled; the current patch is unchanged.".into();
            return false;
        }
        self.next_node_id += count as u32;
        self.graph = graph;
        self.selected_node = selection;
        self.pending_wire = None;
        self.canvas_action = CanvasAction::Fit;
        self.status_msg = "Loaded preset with new module identities. Controls for removed modules remain marked missing.".into();
        true
    }

    fn remove_node(&mut self, node_id: u16) -> bool {
        let Some(idx) = self.graph.node_index(node_id) else {
            return false;
        };
        let n = usize::from(self.graph.node_count);
        for i in idx..(n - 1) {
            self.graph.nodes[i] = self.graph.nodes[i + 1];
        }
        self.graph.node_count -= 1;

        let mut write = 0usize;
        let c = usize::from(self.graph.cable_count);
        for read in 0..c {
            let cab = self.graph.cables[read];
            let touches = matches!(cab.source, PatchSource::NodeOut { node_id: id, .. } if id == node_id)
                || matches!(cab.dest, PatchDest::NodeIn { node_id: id, .. } if id == node_id);
            if !touches {
                self.graph.cables[write] = cab;
                write += 1;
            }
        }
        self.graph.cable_count = write as u8;
        if self.selected_node == Some(node_id) {
            self.selected_node = (self.graph.node_count > 0).then(|| self.graph.nodes[0].id);
        }
        self.graph.compile();
        self.status_msg = format!("Removed module #{node_id}. Its control lanes remain marked missing; Undo restores their target.");
        true
    }

    fn connect(&mut self, source: PatchSource, dest: PatchDest) -> bool {
        let c = usize::from(self.graph.cable_count);
        if self.graph.cables[..c]
            .iter()
            .any(|cab| cab.source == source && cab.dest == dest)
        {
            return false;
        }
        let mut candidate = self.graph;
        let existing = if matches!(
            candidate.dest_kind(dest),
            Some(SignalKind::Gate | SignalKind::ByteBus)
        ) {
            candidate.cables[..c]
                .iter()
                .position(|cab| cab.dest == dest)
        } else {
            None
        };
        if let Some(i) = existing {
            candidate.cables[i] = PatchCable { source, dest };
        } else {
            if c >= MAX_PATCH_CABLES {
                self.status_msg = "Patch cable capacity reached".into();
                return false;
            }
            candidate.cables[c] = PatchCable { source, dest };
            candidate.cable_count += 1;
        }
        if !candidate.compile() {
            self.status_msg = format!("Connection rejected: {:?}", candidate.compile_error);
            return false;
        }
        self.graph = candidate;
        self.status_msg.clear();
        true
    }

    fn complete_wire(&mut self, source: PatchSource, dest: PatchDest) -> bool {
        let already_connected = self.graph.cables[..usize::from(self.graph.cable_count)]
            .iter().any(|cable| cable.source == source && cable.dest == dest);
        let changed = self.connect(source, dest);
        if changed || already_connected {
            self.pending_wire = None;
            if already_connected {
                self.status_msg = "Already connected".into();
            }
        }
        // Keep the selected endpoint after rejection so another port can be tried.
        changed
    }

    fn connection_hint(&self, dest: PatchDest) -> &'static str {
        let occupied = self.graph.cables[..usize::from(self.graph.cable_count)]
            .iter().any(|cable| cable.dest == dest);
        match (self.graph.dest_kind(dest), occupied) {
            (Some(SignalKind::Gate | SignalKind::ByteBus), true) =>
                "Replaces the existing cable: Gate and ByteBus inputs accept one source.",
            (Some(SignalKind::Gate | SignalKind::ByteBus), false) =>
                "One source per Gate or ByteBus input; later connections replace it.",
            (Some(SignalKind::Audio | SignalKind::Cv), true) =>
                "Adds another input: Audio and CV cables are summed.",
            (Some(SignalKind::Audio | SignalKind::Cv), false) =>
                "Audio and CV inputs sum their connected cables.",
            _ => "Choose a compatible port to connect.",
        }
    }

    fn disconnect_source(&mut self, src: PatchSource) -> bool {
        let c = usize::from(self.graph.cable_count);
        let mut write = 0usize;
        for read in 0..c {
            if self.graph.cables[read].source != src {
                self.graph.cables[write] = self.graph.cables[read];
                write += 1;
            }
        }
        let changed = write != c;
        self.graph.cable_count = write as u8;
        if changed {
            self.graph.compile();
        }
        changed
    }

    fn disconnect_dest(&mut self, dst: PatchDest) -> bool {
        let c = usize::from(self.graph.cable_count);
        let mut write = 0usize;
        for read in 0..c {
            if self.graph.cables[read].dest != dst {
                self.graph.cables[write] = self.graph.cables[read];
                write += 1;
            }
        }
        let changed = write != c;
        self.graph.cable_count = write as u8;
        if changed {
            self.graph.compile();
        }
        changed
    }

    fn draw_studio_contents(
        &mut self,
        ui: &mut egui::Ui,
        playing: bool,
        bpm: f64,
        telemetry: &PatchTelemetry,
        bytebus_studio: &mut crate::bytebus_studio::StudioUi,
        actions: &mut StudioFrameActions,
    ) {
        self.history.begin_frame(ui.ctx());
        editing_history::mark_interaction(ui, HistoryScope::Patch);
        if ui.ctx().viewport_id() != egui::ViewportId::ROOT {
            editing_history::set_scope(ui.ctx(), HistoryScope::Patch);
            self.read_history_shortcut(ui.ctx());
        }
        let before = self.edit_state();
        self.draw_studio_contents_inner(ui, playing, bpm, telemetry, bytebus_studio, actions);
        if std::mem::take(&mut self.history_restored) {
            actions.graph_changed |= !self.history_layout_only;
            actions.layout_changed |= self.history_layout_only;
            actions.custom_shader_update = self.history_shader_update.take();
            actions.shader_route_update = self.history_route_update.take();
        } else if actions.graph_changed
            || actions.layout_changed
            || actions.toggle_chladni_shader
            || actions.toggle_aquifer_shader
            || actions.show_shield_scene
            || actions.shader_route_update.is_some()
        {
            let mut after = self.edit_state();
            if actions.toggle_chladni_shader {
                after.shader = if self.av_state.chladni_shader_active { None } else {
                    Some(Arc::new(crate::project::CustomShader {
                        name: "chladni_av_feedback.wgsl".into(),
                        wgsl: leviathan_gpu::CHLADNI_FEEDBACK_SHADER_WGSL.into(),
                    }))
                };
            } else if actions.toggle_aquifer_shader {
                after.shader = if self.av_state.aquifer_shader_active { None } else {
                    Some(Arc::new(crate::project::CustomShader {
                        name: "aquifer_swarm_3d.wgsl".into(),
                        wgsl: leviathan_gpu::AQUIFER_SWARM_SHADER_WGSL.into(),
                    }))
                };
            } else if actions.show_shield_scene {
                after.shader = Some(Arc::new(crate::project::CustomShader {
                    name: "shield.wgsl".into(),
                    wgsl: crate::gpu_view::SHIELD_WGSL.into(),
                }));
            }
            if let Some(route) = actions.shader_route_update { after.route = route; }
            let label = if before.graph != after.graph {
                patch_change_label(&before.graph, &after.graph)
            } else if before.shader != after.shader { "Patch feedback shader".into() }
            else { "Patch shader route".into() };
            self.history.observe(&before, &after, label,
                editing_history::gesture_active(ui.ctx()));
        }
        self.history.end_frame(ui.ctx());
    }

    fn draw_studio_contents_inner(
        &mut self,
        ui: &mut egui::Ui,
        playing: bool,
        bpm: f64,
        telemetry: &PatchTelemetry,
        bytebus_studio: &mut crate::bytebus_studio::StudioUi,
        actions: &mut StudioFrameActions,
    ) {
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
        // Keep transport in the main toolbar when docked; the second window
        // needs its own transport because it can be on another monitor.
        ui.horizontal_wrapped(|ui| {
            ui.strong("PATCH STUDIO");
            let undo = self.history.undo_label().map(str::to_owned);
            let redo = self.history.redo_label().map(str::to_owned);
            if ui.add_enabled(undo.is_some(), egui::Button::new("Undo patch"))
                .on_hover_text(undo.as_deref().unwrap_or("No patch edits to undo")).clicked()
            {
                editing_history::set_scope(ui.ctx(), HistoryScope::Patch);
                self.step_history(HistoryAction::Undo);
            }
            if ui.add_enabled(redo.is_some(), egui::Button::new("Redo patch"))
                .on_hover_text(redo.as_deref().unwrap_or("No patch edits to redo")).clicked()
            {
                editing_history::set_scope(ui.ctx(), HistoryScope::Patch);
                self.step_history(HistoryAction::Redo);
            }
            if ui.selectable_label(editing_history::scope(ui.ctx()) == HistoryScope::Patch,
                "Ctrl/Cmd+Z: Patch").on_hover_text("Target patch history for keyboard undo").clicked()
            {
                editing_history::set_scope(ui.ctx(), HistoryScope::Patch);
            }
            if self.layout == PatchLayoutMode::RightWindow {
                if ui.button(if playing { "Pause" } else { "Play" })
                    .on_hover_text("Play / pause (Space)").clicked()
                {
                    actions.toggle_play = true;
                }
                if ui.button("Reset").clicked() {
                    actions.reset_transport = true;
                }
                ui.monospace(format!("{bpm:.1} BPM"));
            }
            self.trace_menu(ui);
            if ui.checkbox(&mut self.graph.enabled, "Active").changed() {
                actions.graph_changed = true;
            }
            if ui.add(egui::DragValue::new(&mut self.graph.aux_gain)
                .range(0.0..=1.5).speed(0.01).max_decimals(2).prefix("Aux "))
                .on_hover_text("Master auxiliary return gain").changed()
            {
                actions.graph_changed = true;
            }
            ui.menu_button("Lane returns", |ui| {
                for (lane, mode) in self.graph.lane_return_modes.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(format!("Lane {}", lane + 1));
                        for (choice, label) in [(LaneReturnMode::Auto, "Auto"),
                            (LaneReturnMode::Sum, "Sum"), (LaneReturnMode::Replace, "Replace")]
                        {
                            actions.graph_changed |= ui.selectable_value(mode, choice, label).changed();
                        }
                    });
                }
            }).response.on_hover_text("Auto replaces when the lane's own audio is patched into the graph. Otherwise it adds the return.");
            if self.layout == PatchLayoutMode::RightWindow {
                if ui.button("Dock").on_hover_text("Return to the tracker split").clicked() {
                    self.layout = PatchLayoutMode::RightSplit;
                }
            } else if self.layout == PatchLayoutMode::RightSplit
                && !cfg!(target_os = "android")
                && ui.button("Detach").on_hover_text("Open the patch window on another monitor (Shift+F8)").clicked()
            {
                self.layout = PatchLayoutMode::RightWindow;
                actions.entered_right_window = true;
            }
            bytebus_studio.button(ui);
        });

        // 2. Module Browser & 1-Click Starter Templates
        ui.horizontal_wrapped(|ui| {
            let bar = PaletteMenuBar {
                id: ui.id(), viewport: ui.ctx().viewport_id(), layout: self.layout,
                last_pass: ui.ctx().cumulative_pass_nr(),
            };
            let continuous = self.palette_menu_bar.is_some_and(|previous| {
                previous.id == bar.id && previous.viewport == bar.viewport
                    && previous.layout == bar.layout && previous.last_pass <= bar.last_pass
                    && bar.last_pass - previous.last_pass <= 1
            });
            if !continuous {
                egui::menu::BarState::default().store(ui.ctx(), bar.id);
            }
            self.palette_menu_bar = Some(bar);
            if self.graph.node_count == 0 && self.graph.cable_count == 0
                && ui.button(format!("Start with delay on lane {}", self.tracker_lane + 1))
                    .on_hover_text("Connect the selected lane through a 30% wet delay and activate its return.")
                    .clicked() {
                actions.graph_changed |= self.start_lane_delay();
            }
            if ui.small_button("+ Probe").clicked() {
                actions.graph_changed |= self.add_module(PatchModule::Probe { name: Default::default() });
            }
            #[cfg(not(target_os = "android"))]
            ui.menu_button("+ Plugins", |ui| {
                if let Some(info) = self.plugins.menu(ui) {
                    actions.graph_changed |= self.add_plugin(&info);
                    ui.close_menu();
                }
            });
            ui.menu_button("+ Gain / FX", |ui| {
                for module in [
                    PatchModule::Cathedral { params: Default::default() },
                    PatchModule::Vca { gain_db: 0.0, exponential: false },
                    PatchModule::Mixer { levels: [1.0; 4], pans: [0.0; 4] },
                    PatchModule::Drive { params: Default::default() },
                    PatchModule::Mn3209Chorus { params: crate::cz5000_ui::audible_chorus() },
                ] {
                    if ui.button(module.title()).clicked() {
                        actions.graph_changed |= self.add_module(module);
                        ui.close_menu();
                    }
                }
                if ui.button("Delay").clicked() {
                    actions.graph_changed |= self.add_module(PatchModule::Delay {
                        params: DelayParams::default(),
                    });
                    ui.close_menu();
                }
                if ui.button("Pickup Looper (Synced Overdub)").clicked() {
                    actions.graph_changed |= self.add_module(PatchModule::PickupLooper {
                        feedback: 0.5,
                        beats: 4.0,
                        gain: 1.0,
                    });
                    ui.close_menu();
                }
            });
            ui.menu_button("+ Séance STFT", |ui| {
                if ui
                    .button("Séance Core + 4 Expanders (Freeze/Scramble/Cross/Wipe/Bridge)")
                    .clicked()
                {
                    actions.graph_changed |= self.add_module(seance_default());
                    ui.close_menu();
                }
            });

            ui.menu_button("+ ByteBusLab", |ui| {
                let items = bytebus_palette();
                for (label, m) in items {
                    if ui.button(label).clicked() {
                        actions.graph_changed |= self.add_module(m);
                        ui.close_menu();
                    }
                }
            });

            ui.menu_button("+ ESQ-1", |ui| {
                for module in crate::esq1_ui::components() {
                    if ui.button(module.title()).clicked() {
                        actions.graph_changed |= self.add_module(module);
                        ui.close_menu();
                    }
                }
            });

            ui.menu_button("+ Ion", |ui| {
                for (label, module) in crate::ion_patch_ui::new_modules() {
                    if ui.button(label).clicked() {
                        actions.graph_changed |= self.add_module(module);
                        ui.close_menu();
                    }
                }
            });

            ui.menu_button("+ Synths & Capture", |ui| {
                if ui.button("GENDYN · stochastic oscillator").clicked() {
                    actions.graph_changed |= self.add_module(PatchModule::Gendyn {
                        params: leviathan_dsp::MachineKind::Gendyn.spec().default_params(),
                    });
                    ui.close_menu();
                }
                if ui.button("Parametron Ring · eight cores that hold a byte").clicked() {
                    actions.graph_changed |= self.add_module(PatchModule::Parametron { params: Default::default() });
                    ui.close_menu();
                }
                if ui.button("Coda Vowel · 8x Kirchhoff whale voice").clicked() {
                    actions.graph_changed |= self.add_module(PatchModule::CodaVowel {
                        params: Default::default(),
                    });
                    ui.close_menu();
                }
                if ui.button("Waveset").clicked() {
                    actions.graph_changed |= self.add_module(PatchModule::Waveset { params: Default::default() });
                    ui.close_menu();
                }
                if ui.button("Tau Transform").clicked() {
                    actions.graph_changed |= self.add_module(PatchModule::Tau { params: Default::default() });
                    ui.close_menu();
                }
                if ui.button("Aggregate · 32-band resynthesis").clicked() {
                    actions.graph_changed |= self.add_module(PatchModule::Aggregate { params: Default::default() });
                    ui.close_menu();
                }
                if ui.button("Disorder Resonator · 32-site body").clicked() {
                    actions.graph_changed |= self.add_module(PatchModule::DisorderResonator {
                        base_hz: crate::disorder_ui::default_base_hz(),
                        params: Default::default(),
                    });
                    ui.close_menu();
                }
                if ui.button("CZ-5000 · twin uPD933").clicked() {
                    actions.graph_changed |= self.add_module(PatchModule::Cz5000 {
                        tone_a: Default::default(), tone_b: Default::default(), perf: Default::default(),
                    });
                    ui.close_menu();
                }
                if ui.button("ESQ-1 · 8-voice hybrid").clicked() {
                    actions.graph_changed |= self.add_module(PatchModule::Esq1Voice {
                        patch: Default::default(), wave_scan_mode: false,
                        bytebus_modes: false, performance: [0.0; 3],
                    });
                    ui.close_menu();
                }
                ui.menu_button("Leviathan Droid Graph", |ui| {
                    for source in droid_graph::Source::ALL {
                        if ui.button(source.label()).clicked() {
                            actions.graph_changed |= self.add_module(PatchModule::DroidGraph {
                                params: droid_graph::Params { source, ..Default::default() },
                            });
                            ui.close_menu();
                        }
                    }
                });
                if ui.button("K2000 31-Alg V.A.S.T. Voice").clicked() {
                    actions.graph_changed |= self.add_module(PatchModule::K2000Vast {
                        preset: K2000Preset::GrandAndStrings,
                        mono: false,
                        portamento_keys_s: 40.0,
                        gain: 0.85,
                    });
                    ui.close_menu();
                }
                if ui.button("ES5505 Register OTIS Chip").clicked() {
                    actions.graph_changed |= self.add_module(PatchModule::Es5505Chip {
                        bank: 0,
                        clock_scale: 1.0,
                        cutoff: 0.75,
                        loop_on: true,
                        gain: 1.2,
                    });
                    ui.close_menu();
                }
                if ui.button("PVX Subtractive + Ext Filter In").clicked() {
                    actions.graph_changed |= self.add_module(PatchModule::PvxVoice {
                        wave_mix: 0.35,
                        cutoff: 0.45,
                        resonance: 0.65,
                        drive: 0.30,
                        bandpass: false,
                        decay: 0.40,
                    });
                    ui.close_menu();
                }
                if ui
                    .button("Fischinger Chladni Dual A/V Osc")
                    .clicked()
                {
                    actions.graph_changed |= self.add_module(PatchModule::DualAvOsc {
                        params: leviathan_dsp::dual_av_osc::DualAvOscPreset::ChladniSandLoop.params(),
                    });
                    ui.close_menu();
                }
                if ui
                    .button("Murzin ANS Optical Photosynth (72-Track)")
                    .clicked()
                {
                    actions.graph_changed |= self.add_module(PatchModule::MurzinAns {
                        params: leviathan_dsp::murzin_ans::AnsPreset::CoilAnsDrone.params(),
                    });
                    ui.close_menu();
                }
                if ui
                    .button("K2600 KB3 Tonewheel Organ (79 Wheels)")
                    .clicked()
                {
                    actions.graph_changed |= self.add_module(PatchModule::K2600Kb3 {
                        drawbars: [8, 0, 8, 6, 0, 4, 0, 5, 7],
                        percussion: true,
                        percussion_high: true,
                        percussion_fast: false,
                        keyclick: 44,
                        gain: 0.95,
                    });
                    ui.close_menu();
                }
                if ui
                    .button("3D Aquifer Pulsar Swarm + Probes (25 Scales)")
                    .clicked()
                {
                    actions.graph_changed |= self.add_module(PatchModule::AquiferSwarm {
                        params: leviathan_dsp::aquifer_swarm::AquiferPreset::DeepListeningHive
                            .params(),
                    });
                    ui.close_menu();
                }
                if ui
                    .button("Otis Capture (Beat-Loop -> OtisKit Slot)")
                    .clicked()
                {
                    actions.graph_changed |= self.add_module(PatchModule::OtisCapture {
                        slot: 0,
                        beats: 4.0,
                        source: OtisCaptureSource::ExternalIn,
                        gain: 1.0,
                        arm_latch: 0,
                    });
                    ui.close_menu();
                }
            });

            ui.menu_button("+ Membrane / Transient Drums", |ui| {
                if ui.button("Bessel Modal Membrane + Shell").clicked() {
                    actions.graph_changed |= self.add_module(PatchModule::BesselMembrane {
                        base_hz: 110.0,
                        params: leviathan_dsp::bessel_membrane::MembranePreset::TightFieldSnare.params(),
                    });
                    ui.close_menu();
                }
                if ui.button("Beater-Algebra Transient Impulse").clicked() {
                    actions.graph_changed |= self.add_module(PatchModule::BeaterImpulse {
                        base_hz: 132.0,
                        params: leviathan_dsp::beater_impulse::BeaterPreset::SubPunchClick.params(),
                    });
                    ui.close_menu();
                }
            });

            ui.menu_button("+ Genesis / DAC Stage", |ui| {
                if ui.button("Genesis Host PCM DAC (8/9-Bit)").clicked() {
                    actions.graph_changed |= self.add_module(PatchModule::GenesisPcmDac {
                        mode: PcmMode::Ladder9,
                    });
                    ui.close_menu();
                }
                if ui.button("Genesis Motherboard (VA2/VA6/M2)").clicked() {
                    actions.graph_changed |= self.add_module(PatchModule::GenesisBoard {
                        model: BoardModel::Model1Va2,
                    });
                    ui.close_menu();
                }
                if ui.button("CRT TV Speaker (13\" / 20\")").clicked() {
                    actions.graph_changed |= self.add_module(PatchModule::CrtSpeaker {
                        model: CrtModel::Bedroom13Inch,
                    });
                    ui.close_menu();
                }
                if ui.button("DAC Stage (YM3012 / CZ / Linear)").clicked() {
                    actions.graph_changed |= self.add_module(PatchModule::DacStage {
                        profile: PatchGraph::dac_cz_syllabic(),
                        clock_hold: 0.0,
                        drive: 1.0,
                    });
                    ui.close_menu();
                }
            });

            ui.separator();
            ui.menu_button("Starter Patches", |ui| {
                if ui.button("Coda Vowel · 8x slowed 1+1+3 diphthong").clicked() {
                    if !self.load_preset(PatchGraph::preset_coda_vowel(), 1) { ui.close_menu(); return; }
                    self.pending_wire = None;
                    self.canvas_action = CanvasAction::Fit;
                    actions.graph_changed = true;
                    ui.close_menu();
                }
                for (name, with_loop) in [("Cathedral · lane 1", false), ("Cathedral · Waveset feedback", true)] {
                    if ui.button(name).clicked() {
                        let graph = if with_loop { PatchGraph::preset_cathedral_waveset() } else { PatchGraph::preset_cathedral() };
                        if !self.load_preset(graph, 1) { ui.close_menu(); return; }
                        self.pending_wire = None;
                        self.canvas_action = CanvasAction::Fit;
                        actions.graph_changed = true;
                        ui.close_menu();
                    }
                }
                if ui.button("Waveset · lanes 1 + 2").clicked() {
                    if !self.load_preset(PatchGraph::preset_waveset(), 1) { ui.close_menu(); return; }
                    self.pending_wire = None;
                    self.canvas_action = CanvasAction::Fit;
                    actions.graph_changed = true;
                    ui.close_menu();
                }
                if ui.button("Tau Transform · lanes 1 + 2").clicked() {
                    if !self.load_preset(PatchGraph::preset_tau(), 1) { ui.close_menu(); return; }
                    self.pending_wire = None;
                    self.canvas_action = CanvasAction::Fit;
                    actions.graph_changed = true;
                    ui.close_menu();
                }
                if ui.button("Aggregate · transform lane 1").clicked() {
                    if !self.load_preset(PatchGraph::preset_aggregate(), 1) { ui.close_menu(); return; }
                    self.pending_wire = None;
                    self.canvas_action = CanvasAction::Fit;
                    actions.graph_changed = true;
                    ui.close_menu();
                }
                if ui.button("Disorder Resonator · tracker strikes").clicked() {
                    if !self.load_preset(PatchGraph::preset_disorder_resonator(), 1) { ui.close_menu(); return; }
                    self.pending_wire = None;
                    self.canvas_action = CanvasAction::Fit;
                    actions.graph_changed = true;
                    ui.close_menu();
                }
                if ui
                    .button("1 · OTIS × Séance Spectral Byte Feedback")
                    .clicked()
                {
                    if !self.load_preset(PatchGraph::preset_seance_spectral_feedback(), 1) { ui.close_menu(); return; }
                    self.canvas_action = CanvasAction::Fit;
                    actions.graph_changed = true;
                    ui.close_menu();
                }
                if ui.button("Kinetic Sculpture").clicked() {
                    if !self.load_preset(PatchGraph::preset_kinetic(), 1) {
                        ui.close_menu();
                        return;
                    }
                    self.canvas_action = CanvasAction::Fit;
                    actions.graph_changed = true;
                    ui.close_menu();
                }
                if ui.button("Parametron Ring · Namagiri votes").clicked() {
                    if !self.load_preset(PatchGraph::preset_parametron(), 1) {
                        ui.close_menu();
                        return;
                    }
                    self.canvas_action = CanvasAction::Fit;
                    actions.graph_changed = true;
                    ui.close_menu();
                }
                if ui.button("Shield · lane 1 casts the chart")
                    .on_hover_text("Also loads the Shield scene. Notes on lane 2 spoil the sums.").clicked() {
                    if !self.load_preset(PatchGraph::preset_shield(), 1) {
                        ui.close_menu();
                        return;
                    }
                    self.canvas_action = CanvasAction::Fit;
                    actions.graph_changed = true;
                    actions.show_shield_scene = true;
                    ui.close_menu();
                }
                if ui.button("Double Helix").clicked() {
                    if !self.load_preset(PatchGraph::preset_double_helix(), 1) {
                        ui.close_menu();
                        return;
                    }
                    self.canvas_action = CanvasAction::Fit;
                    actions.graph_changed = true;
                    ui.close_menu();
                }
                if ui.button("Namagiri → Yarrow → Kamea").clicked() {
                    if !self.load_preset(PatchGraph::preset_yarrow_kamea(), 1) {
                        ui.close_menu();
                        return;
                    }
                    self.canvas_action = CanvasAction::Fit;
                    actions.graph_changed = true;
                    ui.close_menu();
                }
                if ui.button("Namagiri Dream → Kamea").clicked() {
                    if !self.load_preset(PatchGraph::preset_dream(), 1) {
                        ui.close_menu();
                        return;
                    }
                    self.canvas_action = CanvasAction::Fit;
                    actions.graph_changed = true;
                    ui.close_menu();
                }
                if ui.button("Namagiri → Watchtower Dream → Kamea").clicked() {
                    if !self.load_preset(PatchGraph::preset_watchtower(), 1) {
                        ui.close_menu();
                        return;
                    }
                    self.canvas_action = CanvasAction::Fit;
                    actions.graph_changed = true;
                    ui.close_menu();
                }
                if ui.button("Namagiri → Sigil Reader → Kamea").clicked() {
                    if !self.load_preset(PatchGraph::preset_sigil(), 1) {
                        ui.close_menu();
                        return;
                    }
                    self.canvas_action = CanvasAction::Fit;
                    actions.graph_changed = true;
                    ui.close_menu();
                }
                if ui.button("2 · Namagiri → K2000 V.A.S.T. Phrase").clicked() {
                    if !self.load_preset(PatchGraph::preset_namagiri_k2000_phrase(), 1) { ui.close_menu(); return; }
                    self.canvas_action = CanvasAction::Fit;
                    actions.graph_changed = true;
                    ui.close_menu();
                }
                if ui.button("3 · 1996 Bedroom Genesis + 13\" CRT").clicked() {
                    if !self.load_preset(PatchGraph::preset_genesis_1996_crt(), 1) { ui.close_menu(); return; }
                    self.canvas_action = CanvasAction::Fit;
                    actions.graph_changed = true;
                    ui.close_menu();
                }
                if ui.button("4 · NLC Polyrhythm + PVX Ext Filter").clicked() {
                    if !self.load_preset(PatchGraph::preset_nlc_cmos_polyrhythm(), 1) { ui.close_menu(); return; }
                    self.canvas_action = CanvasAction::Fit;
                    actions.graph_changed = true;
                    ui.close_menu();
                }
                if ui.button("5 · Beater → Bessel Sympathetic Drum Rig").clicked() {
                    if !self.load_preset(PatchGraph::preset_beater_bessel_sympathetic_rig(), 3) { ui.close_menu(); return; }
                    self.pending_wire = None;
                    self.canvas_action = CanvasAction::Fit;
                    actions.graph_changed = true;
                    ui.close_menu();
                }
                if ui.button("6 · Chladni A/V Optical Feedback Loop").clicked() {
                    if !self.load_preset(PatchGraph::preset_chladni_av_optical_loop(), 1) { ui.close_menu(); return; }
                    self.pending_wire = None;
                    self.canvas_action = CanvasAction::Fit;
                    actions.graph_changed = true;
                    if !self.av_state.chladni_shader_active {
                        actions.toggle_chladni_shader = true;
                    }
                    ui.close_menu();
                }
                if ui.button("7 · Coil ANS Photosynth × Chladni Loop").clicked() {
                    if !self.load_preset(PatchGraph::preset_ans_chladni_optical_loop(), 2) { ui.close_menu(); return; }
                    self.pending_wire = None;
                    self.canvas_action = CanvasAction::Fit;
                    actions.graph_changed = true;
                    if !self.av_state.chladni_shader_active {
                        actions.toggle_chladni_shader = true;
                    }
                    ui.close_menu();
                }
                if ui.button("8 · Twin Tonewheels: K2600 KB3 × Murzin ANS").clicked() {
                    if !self.load_preset(PatchGraph::preset_twin_tonewheels_kb3_ans(), 2) { ui.close_menu(); return; }
                    self.pending_wire = None;
                    self.canvas_action = CanvasAction::Fit;
                    actions.graph_changed = true;
                    if !self.av_state.chladni_shader_active {
                        actions.toggle_chladni_shader = true;
                    }
                    ui.close_menu();
                }
                if ui
                    .button("9 · Deep Listening Aquifer Swarm × Probes")
                    .clicked()
                {
                    if !self.load_preset(PatchGraph::preset_aquifer_pulsar_swarm(), 1) { ui.close_menu(); return; }
                    self.pending_wire = None;
                    self.canvas_action = CanvasAction::Fit;
                    actions.graph_changed = true;
                    if !self.av_state.aquifer_shader_active {
                        actions.toggle_aquifer_shader = true;
                    }
                    ui.close_menu();
                }
                ui.separator();
                if ui.button("Clear Patchbay").clicked() {
                    self.graph = PatchGraph { voicings: self.graph.voicings, ..Default::default() };
                    self.canvas_action = CanvasAction::Fit;
                    self.selected_node = None;
                    self.pending_wire = None;
                    actions.graph_changed = true;
                    ui.close_menu();
                }
            });

            if let Some(error) = telemetry.runtime_error {
                ui.colored_label(
                    egui::Color32::from_rgb(249, 199, 79),
                    describe_runtime_error(&self.graph, &error),
                );
            }
            if !self.status_msg.is_empty() {
                ui.colored_label(egui::Color32::from_rgb(249, 199, 79), &self.status_msg);
            }
        });

        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.pending_wire = None;
        }

        ui.separator();

        ui.horizontal_wrapped(|ui| {
            if ui.button("Fit patch").clicked() { self.canvas_action = CanvasAction::Fit; }
            if ui.button("−").on_hover_text("Zoom out").clicked() {
                self.canvas_action = CanvasAction::Zoom(1.0 / 1.25);
            }
            if ui.button(format!("{:.0}%", self.view_scale * 100.0))
                .on_hover_text("Restore actual size").clicked()
            {
                self.canvas_action = CanvasAction::ActualSize;
            }
            if ui.button("+").on_hover_text("Zoom in").clicked() {
                self.canvas_action = CanvasAction::Zoom(1.25);
            }
            if ui.add_enabled(self.selected_node.is_some(), egui::Button::new("Focus selected"))
                .clicked()
            {
                self.canvas_action = CanvasAction::Focus;
            }
            if ui.add_enabled(self.pending_wire.is_some(), egui::Button::new("Cancel wire"))
                .on_hover_text("Cancel the pending connection (Esc)").clicked()
            {
                self.pending_wire = None;
            }
            ui.label("Drag to pan")
                .on_hover_text("Ctrl + wheel or touchpad pinch zooms. Scroll also pans. Fit gives an overview; use 100% or Focus selected for readable wiring. Click ports to connect; right-click a port to disconnect.");
            ui.separator();
            for (lbl, col) in [
                ("● Audio", Self::signal_color(SignalKind::Audio)),
                ("● CV", Self::signal_color(SignalKind::Cv)),
                ("● Gate", Self::signal_color(SignalKind::Gate)),
                ("● ByteBus", Self::signal_color(SignalKind::ByteBus)),
                ("═ Field 60Hz", Self::FIELD_COLOR),
            ] {
                ui.label(egui::RichText::new(lbl).monospace().size(10.5).color(col));
            }
        });

        let available = (ui.available_height() - 2.0 * ui.spacing().item_spacing.y).max(0.0);
        let divider_h = 9.0_f32.min(available * 0.1);
        let min_canvas = 100.0_f32.min(available * 0.45);
        let min_inspector = 80.0_f32.min(available * 0.35);
        let max_inspector = (available - min_canvas - divider_h).max(min_inspector);
        let inspector_h = self.inspector_height.clamp(min_inspector, max_inspector);
        let canvas_h = (available - inspector_h - divider_h).max(0.0);
        let width = ui.available_width();
        let (canvas_rect, _) = ui.allocate_exact_size(egui::vec2(width, canvas_h), egui::Sense::hover());
        let extent = self.canvas_extent();
        self.apply_canvas_action(canvas_rect.size(), extent);
        let mut scene_rect = self.scene_rect;
        let mut canvas_ui = ui.new_child(egui::UiBuilder::new()
            .id_salt("patch_canvas_view").max_rect(canvas_rect));
        canvas_ui.set_clip_rect(canvas_rect.intersect(ui.clip_rect()));
        egui::Scene::new().zoom_range(0.00001..=2.0).max_inner_size(extent)
            .show(&mut canvas_ui, &mut scene_rect, |ui| {
                self.draw_patch_canvas(ui, telemetry, extent.y, canvas_rect, actions);
            });
        self.scene_rect = scene_rect;
        self.view_scale = Self::view_scale_for(canvas_rect.size(), scene_rect);

        let (divider, response) = ui.allocate_exact_size(egui::vec2(width, divider_h), egui::Sense::drag());
        let response = response.on_hover_cursor(egui::CursorIcon::ResizeVertical)
            .on_hover_text("Drag to resize the module inspector");
        let stroke = if response.hovered() || response.dragged() {
            ui.visuals().widgets.hovered.fg_stroke
        } else {
            ui.visuals().widgets.noninteractive.bg_stroke
        };
        ui.painter().line_segment([divider.left_center(), divider.right_center()], stroke);
        if response.dragged() {
            self.inspector_height = (inspector_h - response.drag_delta().y)
                .clamp(min_inspector, max_inspector);
        }

        egui::ScrollArea::vertical()
            .id_salt("patch_studio_inspector_scroll")
            .max_height(inspector_h)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                self.draw_bottom_inspector(ui, bpm, telemetry, actions);
            });
    }

    fn split_max_width(screen_width: f32) -> f32 {
        if screen_width < 620.0 {
            (screen_width * 0.5).max(1.0)
        } else {
            (screen_width - 610.0).max(340.0).min(screen_width - 280.0)
        }
    }

    fn canvas_extent(&self) -> egui::Vec2 {
        let mut extent = egui::vec2(1160.0_f32, 600.0_f32);
        for node in self.graph.nodes.iter().take(usize::from(self.graph.node_count).min(MAX_PATCH_NODES)) {
            extent.x = extent.x.max(node.pos[0] + 430.0);
            let rows = node.module.input_ports().len().max(node.module.output_ports().len()).max(2);
            extent.y = extent.y.max(node.pos[1] + 82.0 + rows as f32 * 20.0);
        }
        extent
    }

    fn node_card_rect(node: PatchNodeDef, extent: egui::Vec2) -> egui::Rect {
        let rows = node.module.input_ports().len().max(node.module.output_ports().len()).max(2);
        egui::Rect::from_min_size(
            egui::pos2(node.pos[0].clamp(196.0, extent.x - 412.0), node.pos[1].max(10.0)),
            egui::vec2(212.0, 66.0 + rows as f32 * 20.0),
        )
    }

    fn view_scale_for(viewport: egui::Vec2, scene: egui::Rect) -> f32 {
        (viewport / scene.size()).min_elem().clamp(0.00001, 2.0)
    }

    fn apply_canvas_action(&mut self, viewport: egui::Vec2, extent: egui::Vec2) {
        if !self.scene_rect.is_positive() || !self.scene_rect.is_finite() {
            self.canvas_action = CanvasAction::Fit;
        }
        let action = std::mem::replace(&mut self.canvas_action, CanvasAction::None);
        let center = self.scene_rect.center();
        match action {
            CanvasAction::None => {}
            CanvasAction::Fit => {
                self.scene_rect = egui::Rect::from_min_size(egui::Pos2::ZERO, extent).expand(12.0);
            }
            CanvasAction::Zoom(factor) => {
                let zoom = (Self::view_scale_for(viewport, self.scene_rect) * factor).clamp(0.00001, 2.0);
                self.scene_rect = egui::Rect::from_center_size(center, viewport / zoom);
            }
            CanvasAction::ActualSize => {
                self.scene_rect = egui::Rect::from_center_size(center, viewport);
            }
            CanvasAction::Focus => {
                if let Some(index) = self.selected_node.and_then(|id| self.graph.node_index(id)) {
                    let node = self.graph.nodes[index];
                    let center = Self::node_card_rect(node, extent).center();
                    let zoom = Self::view_scale_for(viewport, self.scene_rect).max(1.0);
                    self.scene_rect = egui::Rect::from_center_size(center, viewport / zoom);
                }
            }
        }
    }

    /// 5th signal domain: 60 Hz GPU visual field / optical probe boundary.
    const FIELD_COLOR: egui::Color32 = egui::Color32::from_rgb(198, 120, 255);

    fn signal_color(kind: SignalKind) -> egui::Color32 {
        match kind {
            SignalKind::Audio => egui::Color32::from_rgb(242, 125, 82), // warm coral
            SignalKind::Cv => egui::Color32::from_rgb(76, 201, 240),    // electric cyan
            SignalKind::Gate => egui::Color32::from_rgb(128, 237, 153), // phosphor green
            SignalKind::ByteBus => egui::Color32::from_rgb(249, 199, 79), // harriot gold
        }
    }

    fn paint_rack_screws(painter: &egui::Painter, rect: egui::Rect) {
        let inset = 6.5_f32;
        let corners = [
            egui::pos2(rect.left() + inset, rect.top() + inset),
            egui::pos2(rect.right() - inset, rect.top() + inset),
            egui::pos2(rect.left() + inset, rect.bottom() - inset),
            egui::pos2(rect.right() - inset, rect.bottom() - inset),
        ];
        for c in corners {
            painter.circle_filled(c, 2.6, egui::Color32::from_rgb(86, 94, 104));
            painter.circle_stroke(c, 2.6, egui::Stroke::new(0.8_f32, egui::Color32::from_rgb(36, 40, 46)));
            painter.line_segment(
                [c + egui::vec2(-1.4, -0.7), c + egui::vec2(1.4, 0.7)],
                egui::Stroke::new(0.8_f32, egui::Color32::from_rgb(28, 32, 38)),
            );
        }
    }

    fn paint_eurorack_jack(
        painter: &egui::Painter,
        pos: egui::Pos2,
        ring_color: egui::Color32,
        is_output: bool,
        active_or_hover: bool,
    ) {
        let r_halo = if active_or_hover { 7.0_f32 } else { 5.8_f32 };
        let r_nut = 4.6_f32;
        let r_bore = 2.4_f32;
        if is_output {
            // Silkscreened colored output collar (like System-100m / Joranalogue out jacks)
            painter.circle_filled(
                pos,
                r_halo,
                egui::Color32::from_rgba_unmultiplied(
                    ring_color.r(),
                    ring_color.g(),
                    ring_color.b(),
                    if active_or_hover { 190 } else { 115 },
                ),
            );
            painter.circle_stroke(
                pos,
                r_halo,
                egui::Stroke::new(1.1_f32, ring_color),
            );
        } else {
            // Crisp signal-type collar ring for input jacks
            painter.circle_stroke(
                pos,
                r_halo,
                egui::Stroke::new(if active_or_hover { 1.8_f32 } else { 1.2_f32 }, ring_color),
            );
        }
        // Brushed silver 3.5 mm metallic jack nut + dark recessed bore
        painter.circle_filled(pos, r_nut, egui::Color32::from_rgb(138, 148, 160));
        painter.circle_stroke(pos, r_nut, egui::Stroke::new(0.9_f32, egui::Color32::from_rgb(42, 48, 56)));
        painter.circle_filled(pos, r_bore, egui::Color32::from_rgb(10, 12, 16));
    }

    fn trace_menu(&mut self, ui: &mut egui::Ui) {
        use crate::signal_trace::{Mode, Trace};
        let lane = format!("Lane {}", self.tracker_lane + 1);
        let module = self.selected_node.map_or_else(|| "Select module".into(), |id| format!("Module #{id}"));
        let label = match self.trace_mode {
            Mode::Off => "Trace".into(),
            Mode::Lane => format!("Trace · {lane}"),
            Mode::Module => format!("Trace · {module}"),
        };
        ui.menu_button(label, |ui| {
            ui.set_max_width(340.);
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut self.trace_mode, Mode::Off, "Off");
                ui.selectable_value(&mut self.trace_mode, Mode::Lane, lane);
                ui.add_enabled_ui(self.selected_node.is_some(), |ui| {
                    ui.selectable_value(&mut self.trace_mode, Mode::Module, module);
                });
            });
            if let Some(root) = self.trace_mode.root(self.tracker_lane, self.selected_node) {
                ui.small("Thick cables follow the selection. White dots mark recent signals and amber rings mark bus clocks.");
                egui::ScrollArea::vertical().max_height(300.).show(ui, |ui| {
                    Trace::new(&self.graph, root).list(ui, &self.graph, &self.cable_monitor);
                });
            } else {
                ui.small("Follow the tracker lane or select a module on the canvas.");
            }
        });
    }

    fn draw_patch_canvas(
        &mut self,
        ui: &mut egui::Ui,
        telemetry: &PatchTelemetry,
        min_height: f32,
        viewport: egui::Rect,
        actions: &mut StudioFrameActions,
    ) {
        let n_nodes = usize::from(self.graph.node_count).min(MAX_PATCH_NODES);
        let mut max_x = 1160.0_f32;
        let mut max_y = min_height.max(520.0);
        for i in 0..n_nodes {
            max_x = max_x.max(self.graph.nodes[i].pos[0] + 430.0);
            max_y = max_y.max(self.graph.nodes[i].pos[1] + 240.0);
        }
        let desired = egui::vec2(ui.available_width().max(max_x), max_y);
        let (canvas_rect, canvas_resp) = ui.allocate_exact_size(desired, egui::Sense::click());
        if canvas_resp.clicked() {
            self.pending_wire = None;
        }

        let painter = ui.painter_at(canvas_rect);
        painter.rect_filled(canvas_rect, 2.0, egui::Color32::from_rgb(13, 16, 20));

        // Top & bottom brushed-aluminum Eurorack skiff rails
        let top_rail = egui::Rect::from_min_size(canvas_rect.min, egui::vec2(canvas_rect.width(), 6.0));
        let bot_rail = egui::Rect::from_min_size(
            egui::pos2(canvas_rect.left(), canvas_rect.bottom() - 6.0),
            egui::vec2(canvas_rect.width(), 6.0),
        );
        for rail in [top_rail, bot_rail] {
            painter.rect_filled(rail, 0.0, egui::Color32::from_rgb(30, 35, 42));
            painter.line_segment(
                [egui::pos2(rail.left(), rail.center().y), egui::pos2(rail.right(), rail.center().y)],
                egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(18, 21, 26)),
            );
        }

        // Subtle lab-instrument mounting grid crosshairs (bounded to visible rect)
        let visible = canvas_rect.intersect(ui.clip_rect());
        let step = 36.0 * (visible.width().max(visible.height()) / (36.0 * 50.0)).ceil().max(1.0);
        if visible.is_positive() {
            let first_x = visible.left() + (canvas_rect.left() - visible.left()).rem_euclid(step);
            let first_y = visible.top() + (canvas_rect.top() - visible.top()).rem_euclid(step);
            let cols = (visible.width() / step).ceil() as usize;
            let rows = (visible.height() / step).ceil() as usize;
            let tick_stroke = egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(26, 32, 40));
            for col in 0..cols {
                for row in 0..rows {
                    let pos = egui::pos2(first_x + col as f32 * step, first_y + row as f32 * step);
                    painter.line_segment([pos + egui::vec2(-2.0, 0.0), pos + egui::vec2(2.0, 0.0)], tick_stroke);
                    painter.line_segment([pos + egui::vec2(0.0, -2.0), pos + egui::vec2(0.0, 2.0)], tick_stroke);
                }
            }
        }

        let mut source_positions: HashMap<(u8, u16, u8), (egui::Pos2, SignalKind)> = HashMap::new();
        let mut dest_positions: HashMap<(u8, u16, u8), (egui::Pos2, SignalKind)> = HashMap::new();

        let src_key = |s: PatchSource| -> (u8, u16, u8) {
            match s {
                PatchSource::LaneAudio(l) => (1, 0, l),
                PatchSource::LanePitch(l) => (2, 0, l),
                PatchSource::LaneGate(l) => (3, 0, l),
                PatchSource::LaneVel(l) => (4, 0, l),
                PatchSource::TransportClock => (5, 0, 0),
                PatchSource::TransportReset => (5, 0, 1),
                PatchSource::TransportRun => (5, 0, 2),
                PatchSource::TransportFill => (5, 0, 3),
                PatchSource::TrackerByteBus => (5, 0, 4),
                PatchSource::ShaderReturn => (5, 0, 9),
                PatchSource::AutomationZ => (5, 0, 5),
                PatchSource::AutomationRoll => (5, 0, 6),
                PatchSource::AutomationFeedback => (5, 0, 7),
                PatchSource::KitAudio => (5, 0, 8),
                PatchSource::NodeOut { node_id, port } => (9, node_id, port),
            }
        };
        let dst_key = |d: PatchDest| -> (u8, u16, u8) {
            match d {
                PatchDest::NodeIn { node_id, port } => (9, node_id, port),
                PatchDest::LaneAudioReturn(l) => (1, 0, l),
                PatchDest::LanePitchMod(l) => (2, 0, l),
                PatchDest::LaneGateOverride(l) => (3, 0, l),
                PatchDest::LaneByteBus(l) => (4, 0, l),
                PatchDest::MasterAuxReturn => (5, 0, 0),
            }
        };

        // --- Left Rail: TRACKER BREAKOUT (Anodized Faceplate) ---
        let left_rail = egui::Rect::from_min_size(
            canvas_rect.min + egui::vec2(8.0, 8.0),
            egui::vec2(176.0, canvas_rect.height() - 16.0),
        );
        painter.rect_filled(left_rail, 2.0, egui::Color32::from_rgb(24, 29, 36));
        painter.rect_stroke(
            left_rail,
            2.0,
            egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(72, 84, 98)),
            egui::StrokeKind::Inside,
        );
        Self::paint_rack_screws(&painter, left_rail);
        painter.line_segment(
            [
                egui::pos2(left_rail.left() + 6.0, left_rail.top() + 21.0),
                egui::pos2(left_rail.right() - 6.0, left_rail.top() + 21.0),
            ],
            egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(56, 68, 82)),
        );
        painter.text(
            left_rail.min + egui::vec2(16.0, 12.0),
            egui::Align2::LEFT_CENTER,
            "TRACKER OUT",
            egui::FontId::monospace(12.0),
            crate::ui_style::ACCENT_CYAN,
        );

        let left_globals: &[(PatchSource, &str, SignalKind)] = &[
            (PatchSource::TransportClock, "CLK (Row)", SignalKind::Gate),
            (PatchSource::TransportReset, "RESET", SignalKind::Gate),
            (PatchSource::TransportFill, "FILL Gate", SignalKind::Gate),
            (
                PatchSource::TrackerByteBus,
                "BYTEBUS 9ch",
                SignalKind::ByteBus,
            ),
            (PatchSource::ShaderReturn, "SHADER RET", SignalKind::ByteBus),
            (PatchSource::AutomationZ, "Auto Z", SignalKind::Cv),
            (PatchSource::AutomationRoll, "Auto Roll", SignalKind::Cv),
            (PatchSource::KitAudio, "OtisKit Mix", SignalKind::Audio),
        ];
        let mut ly = left_rail.top() + 32.0;
        for &(src, label, kind) in left_globals {
            let p = egui::pos2(left_rail.right() - 12.0, ly);
            source_positions.insert(src_key(src), (p, kind));
            self.draw_source_jack(ui, &painter, p, label, kind, src, actions);
            ly += 19.0;
        }
        ly += 6.0;
        for lane in 0..NUM_LANES as u8 {
            painter.text(
                egui::pos2(left_rail.left() + 8.0, ly),
                egui::Align2::LEFT_CENTER,
                format!("L{}", lane + 1),
                egui::FontId::monospace(10.5),
                egui::Color32::from_rgb(150, 165, 185),
            );
            let jacks = [
                (PatchSource::LaneAudio(lane), "A", SignalKind::Audio, 42.0),
                (PatchSource::LanePitch(lane), "V", SignalKind::Cv, 78.0),
                (PatchSource::LaneGate(lane), "G", SignalKind::Gate, 114.0),
                (PatchSource::LaneVel(lane), "Vel", SignalKind::Cv, 154.0),
            ];
            for (src, short, kind, dx) in jacks {
                let p = egui::pos2(left_rail.left() + dx, ly);
                source_positions.insert(src_key(src), (p, kind));
                self.draw_compact_source_jack(ui, &painter, p, short, kind, src, actions);
            }
            ly += 24.0;
        }

        // --- Embedded GPU SHADER FIELD · 60 Hz Sub-Module in lower left rail ---
        let mut gpu_probe_jack: Option<egui::Pos2> = None;
        let gpu_bay = egui::Rect::from_min_max(
            egui::pos2(left_rail.left() + 6.0, ly + 8.0),
            egui::pos2(left_rail.right() - 6.0, left_rail.bottom() - 10.0),
        );
        if gpu_bay.height() >= 150.0 {
            gpu_probe_jack = Some(self.draw_gpu_field_bay(ui, &painter, gpu_bay, actions));
        }

        // --- Right Rail: TRACKER & MASTER RETURNS (Anodized Faceplate) ---
        let right_rail = egui::Rect::from_min_size(
            egui::pos2(canvas_rect.right() - 188.0, canvas_rect.top() + 8.0),
            egui::vec2(180.0, canvas_rect.height() - 16.0),
        );
        painter.rect_filled(right_rail, 2.0, egui::Color32::from_rgb(24, 29, 36));
        painter.rect_stroke(
            right_rail,
            2.0,
            egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(72, 84, 98)),
            egui::StrokeKind::Inside,
        );
        Self::paint_rack_screws(&painter, right_rail);
        painter.line_segment(
            [
                egui::pos2(right_rail.left() + 6.0, right_rail.top() + 21.0),
                egui::pos2(right_rail.right() - 6.0, right_rail.top() + 21.0),
            ],
            egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(56, 68, 82)),
        );
        painter.text(
            right_rail.min + egui::vec2(16.0, 12.0),
            egui::Align2::LEFT_CENTER,
            "MIX & LANE IN",
            egui::FontId::monospace(12.0),
            crate::ui_style::ACCENT_AMBER,
        );

        let mut ry = right_rail.top() + 34.0;
        let master_pos = egui::pos2(right_rail.left() + 12.0, ry);
        dest_positions.insert(
            dst_key(PatchDest::MasterAuxReturn),
            (master_pos, SignalKind::Audio),
        );
        self.draw_dest_jack(
            ui,
            &painter,
            master_pos,
            "Master Aux Stereo",
            SignalKind::Audio,
            PatchDest::MasterAuxReturn,
            actions,
        );
        ry += 28.0;

        for lane in 0..NUM_LANES as u8 {
            let items = [
                (
                    PatchDest::LaneAudioReturn(lane),
                    format!("L{} Audio Ret", lane + 1),
                    SignalKind::Audio,
                ),
                (
                    PatchDest::LanePitchMod(lane),
                    format!("L{} +V/Oct", lane + 1),
                    SignalKind::Cv,
                ),
                (
                    PatchDest::LaneGateOverride(lane),
                    format!("L{} Gate In", lane + 1),
                    SignalKind::Gate,
                ),
                (
                    PatchDest::LaneByteBus(lane),
                    format!("L{} ByteBus", lane + 1),
                    SignalKind::ByteBus,
                ),
            ];
            for (dst, label, kind) in items {
                let p = egui::pos2(right_rail.left() + 12.0, ry);
                dest_positions.insert(dst_key(dst), (p, kind));
                self.draw_dest_jack(ui, &painter, p, &label, kind, dst, actions);
                ry += 17.5;
            }
            ry += 6.0;
        }

        let trace = self.trace_mode.root(self.tracker_lane, self.selected_node)
            .map(|root| crate::signal_trace::Trace::new(&self.graph, root));
        // --- Center Field: Module Rack Cards ---
        let mut to_delete: Option<u16> = None;
        let rate_label = module_rate_label(telemetry.sample_rate_hz);
        for ni in 0..n_nodes {
            let def = self.graph.nodes[ni];
            let in_ports = def.module.input_ports();
            let out_ports = def.module.output_ports();
            let card_rect = Self::node_card_rect(def, canvas_rect.size())
                .translate(canvas_rect.min.to_vec2());
            let card_w = card_rect.width();
            let is_sel = self.selected_node == Some(def.id);

            let bg = if def.bypassed {
                egui::Color32::from_rgb(22, 24, 28)
            } else if is_sel {
                egui::Color32::from_rgb(30, 36, 44)
            } else {
                egui::Color32::from_rgb(25, 30, 37)
            };
            let border = if is_sel {
                crate::ui_style::ACCENT_CYAN
            } else if trace.as_ref().is_some_and(|t| t.includes_node(&self.graph, def.id)) {
                crate::ui_style::ACCENT_AMBER
            } else {
                egui::Color32::from_rgb(76, 88, 104)
            };
            // Subtle rack shadow + sharp anodized Eurorack faceplate
            painter.rect_filled(
                card_rect.translate(egui::vec2(2.0, 3.0)),
                2.0,
                egui::Color32::from_rgba_unmultiplied(0, 0, 0, 95),
            );
            painter.rect_filled(card_rect, 2.0, bg);
            painter.rect_stroke(
                card_rect,
                2.0,
                egui::Stroke::new(if is_sel { 1.6_f32 } else { 1.0_f32 }, border),
                egui::StrokeKind::Inside,
            );
            Self::paint_rack_screws(&painter, card_rect);

            // Draggable Silkscreen Nameplate Header
            let header_rect = egui::Rect::from_min_size(card_rect.min, egui::vec2(card_w, 26.0));
            painter.rect_filled(
                egui::Rect::from_min_size(card_rect.min + egui::vec2(1.0, 1.0), egui::vec2(card_w - 2.0, 24.0)),
                1.0,
                egui::Color32::from_rgb(33, 40, 49),
            );
            painter.line_segment(
                [
                    egui::pos2(card_rect.left() + 4.0, header_rect.bottom()),
                    egui::pos2(card_rect.right() - 4.0, header_rect.bottom()),
                ],
                egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(64, 76, 90)),
            );
            // Tiny hardware power/bypass LED next to title
            let led_col = if def.bypassed {
                crate::ui_style::ACCENT_AMBER
            } else if is_sel {
                crate::ui_style::ACCENT_CYAN
            } else {
                crate::ui_style::ACCENT_EMERALD
            };
            painter.circle_filled(header_rect.min + egui::vec2(15.0, 13.0), 2.5, led_col);
            // Subtle silkscreen vertical divider between IN and OUT columns
            if !in_ports.is_empty() && !out_ports.is_empty() {
                painter.line_segment(
                    [
                        egui::pos2(card_rect.center().x, header_rect.bottom() + 6.0),
                        egui::pos2(card_rect.center().x, card_rect.bottom() - 10.0),
                    ],
                    egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(42, 50, 60)),
                );
            }
            let drag_resp = ui.interact(
                header_rect,
                egui::Id::new(("patch_node_hdr", def.id)),
                egui::Sense::click_and_drag(),
            );
            if drag_resp.clicked() || drag_resp.drag_started() {
                self.selected_node = Some(def.id);
            }
            if drag_resp.dragged() {
                let delta = drag_resp.drag_delta();
                let node = &mut self.graph.nodes[ni];
                let position = [
                    (node.pos[0] + delta.x).clamp(196.0, MAX_PATCH_POSITION),
                    (node.pos[1] + delta.y).clamp(10.0, MAX_PATCH_POSITION),
                ];
                if position != node.pos {
                    node.pos = position;
                    actions.layout_changed = true;
                }
            }

            let word_badge =
                telemetry.node_bus_words[ni].map_or(String::new(), |w| format!(" {w:02X}"));
            painter.text(
                header_rect.min + egui::vec2(22.0, 13.0),
                egui::Align2::LEFT_CENTER,
                format!("{} #{}{}", def.module.badge(), def.id, word_badge),
                egui::FontId::monospace(12.0),
                egui::Color32::from_rgb(235, 242, 252),
            );
            painter.text(
                egui::pos2(header_rect.right() - 28.0, header_rect.center().y),
                egui::Align2::RIGHT_CENTER,
                if def.run_mode == RunMode::Composition { "SEQ" } else { "FREE" },
                egui::FontId::monospace(9.0),
                if def.run_mode == RunMode::Composition { crate::ui_style::ACCENT_CYAN } else { crate::ui_style::TEXT_MUTED },
            );

            // Delete `×` hotspot on right of title bar
            let del_rect = egui::Rect::from_min_size(
                egui::pos2(header_rect.right() - 22.0, header_rect.top() + 3.0),
                egui::vec2(18.0, 18.0),
            );
            let del_resp = ui.interact(
                del_rect,
                egui::Id::new(("patch_node_del", def.id)),
                egui::Sense::click(),
            );
            painter.text(
                del_rect.center(),
                egui::Align2::CENTER_CENTER,
                "×",
                egui::FontId::monospace(13.0),
                if del_resp.hovered() {
                    egui::Color32::LIGHT_RED
                } else {
                    egui::Color32::GRAY
                },
            );
            if del_resp.on_hover_text("Remove module").clicked() {
                to_delete = Some(def.id);
            }

            // Input Jacks (left edge)
            for (pi, &(pname, pkind)) in in_ports.iter().enumerate() {
                let py = card_rect.top() + 38.0 + (pi as f32) * 20.0;
                let jp = egui::pos2(card_rect.left() + 8.0, py);
                let dst = PatchDest::NodeIn {
                    node_id: def.id,
                    port: pi as u8,
                };
                dest_positions.insert(dst_key(dst), (jp, pkind));
                self.draw_dest_jack(ui, &painter, jp, pname, pkind, dst, actions);
            }

            // Output Jacks (right edge)
            for (po, &(pname, pkind)) in out_ports.iter().enumerate() {
                let py = card_rect.top() + 38.0 + (po as f32) * 20.0;
                let jp = egui::pos2(card_rect.right() - 8.0, py);
                let src = PatchSource::NodeOut {
                    node_id: def.id,
                    port: po as u8,
                };
                source_positions.insert(src_key(src), (jp, pkind));
                self.draw_source_jack(ui, &painter, jp, pname, pkind, src, actions);
            }

            // Recessed Hardware OLED Telemetry Window at bottom of module faceplate
            let oled_rect = egui::Rect::from_min_max(
                egui::pos2(card_rect.left() + 8.0, card_rect.bottom() - 24.0),
                egui::pos2(card_rect.right() - 8.0, card_rect.bottom() - 6.0),
            );
            let now_secs = ui.input(|i| i.time);
            if let PatchModule::Probe { name } = def.module {
                painter.rect_filled(oled_rect, 2.0, crate::ui_style::BG_WELL);
                let reading = self.probe_readings.iter().find(|(id, _)| *id == def.id)
                    .map(|(_, reading)| crate::probe_ui::gain_readout(reading));
                let oled = painter.with_clip_rect(oled_rect);
                oled.text(oled_rect.center_top(), egui::Align2::CENTER_TOP, name.as_str(),
                    egui::FontId::monospace(10.5), crate::ui_style::ACCENT_CYAN);
                oled.text(oled_rect.center_bottom(), egui::Align2::CENTER_BOTTOM,
                    reading.as_deref().unwrap_or("— dBFS  ·  — dBTP"),
                    egui::FontId::monospace(9.5), crate::ui_style::TEXT_PRIMARY);
            } else {
                Self::paint_module_oled(
                    &painter,
                    oled_rect,
                    &def,
                    telemetry.node_bus_words[ni],
                    telemetry.swarm_snapshot,
                    now_secs,
                    rate_label.as_deref(),
                );
            }
        }

        if let Some(id) = to_delete {
            actions.graph_changed |= self.remove_node(id);
        }

        // --- Render Cubic Bezier Patch Cables ---
        let n_cables = usize::from(self.graph.cable_count).min(MAX_PATCH_CABLES);
        let activity = self.cable_monitor.view(&self.graph, ui.input(|i| i.time));
        for ci in 0..n_cables {
            let cab = self.graph.cables[ci];
            if let (Some(&(p0, k0)), Some(&(p1, _))) = (
                source_positions.get(&src_key(cab.source)),
                dest_positions.get(&dst_key(cab.dest)),
            ) {
                let col = Self::signal_color(k0);
                match &trace {
                    Some(t) if t.contains(ci) => Self::paint_bezier_cable(&painter, p0, p1, col, 4.0),
                    Some(_) => Self::paint_bezier_cable(&painter, p0, p1, col.gamma_multiply(0.22), 1.0),
                    None => Self::paint_bezier_cable(&painter, p0, p1, col, 2.3),
                }
                if activity.active(ci) && trace.as_ref().is_none_or(|t| t.contains(ci)) {
                    painter.circle_filled(p1, 2.5, egui::Color32::WHITE);
                    if activity.clock(ci) {
                        painter.circle_stroke(p1, 5., egui::Stroke::new(1.6_f32, crate::ui_style::ACCENT_AMBER));
                    }
                }
            }
        }

        // --- Render 60 Hz GPU Visual Field Optical Probe Return Cord (double-line braided) ---
        if let (Some(probe_pos), Some(lane)) = (gpu_probe_jack, self.av_state.shader_route.lane) {
            if let Some(&(dst_pos, _)) = dest_positions.get(&dst_key(PatchDest::LaneByteBus(lane))) {
                Self::paint_av_field_cable(&painter, probe_pos, dst_pos, self.av_state.shader_route.feedback);
            }
        }

        // Pending live wire to cursor
        if let Some(pending) = self.pending_wire {
            if let Some(ptr) = ui.input(|i| i.pointer.hover_pos()) {
                // Scene installs its new layer transform after this closure.
                // Its clip rect already reflects the current pan/zoom, so use
                // that mapping rather than last frame's layer transform.
                let ptr = egui::emath::RectTransform::from_to(viewport, ui.clip_rect()) * ptr;
                match pending {
                    PendingWire::FromSource(s, k) => {
                        if let Some(&(p0, _)) = source_positions.get(&src_key(s)) {
                            Self::paint_bezier_cable(&painter, p0, ptr, Self::signal_color(k), 2.0);
                        }
                    }
                    PendingWire::FromDest(d, k) => {
                        if let Some(&(p1, _)) = dest_positions.get(&dst_key(d)) {
                            Self::paint_bezier_cable(&painter, ptr, p1, Self::signal_color(k), 2.0);
                        }
                    }
                }
            }
        }

        if n_nodes == 0 {
            let scale = self.view_scale.max(0.025);
            let visible = ui.clip_rect().intersect(canvas_rect);
            let text = painter.layout(
                "Choose a starter patch above, or add a module.\nClick two ports to connect them. Drag the background to pan.".into(),
                egui::FontId::proportional(13.0 / scale),
                egui::Color32::from_rgb(170, 185, 205),
                (visible.width() - 40.0 / scale).max(1.0),
            );
            painter.galley(visible.center() - text.size() * 0.5, text, egui::Color32::WHITE);
        }
    }

    fn paint_module_oled(
        painter: &egui::Painter,
        rect: egui::Rect,
        def: &PatchNodeDef,
        bus_word: Option<u8>,
        swarm_snapshot: Option<leviathan_dsp::aquifer_swarm::SwarmSnapshot>,
        time_secs: f64,
        rate_label: Option<&str>,
    ) {
        painter.rect_filled(rect, 2.0, crate::ui_style::BG_WELL);
        painter.rect_stroke(
            rect,
            2.0,
            egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(44, 54, 66)),
            egui::StrokeKind::Inside,
        );
        if def.bypassed {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "BYPASSED",
                egui::FontId::monospace(9.5),
                crate::ui_style::ACCENT_AMBER,
            );
            return;
        }
        match &def.module {
            PatchModule::Seance { mix, slots, .. } => {
                // 4 live slot status badges + wet mix fill bar
                let mut sx = rect.left() + 5.0;
                for slot in slots {
                    let (tag, col) = match slot {
                        SeanceSlotConfig::Off => ("---", egui::Color32::from_rgb(56, 66, 78)),
                        SeanceSlotConfig::Freeze { active, .. } => (
                            "FRZ",
                            if *active { crate::ui_style::ACCENT_CYAN } else { egui::Color32::from_rgb(90, 128, 146) },
                        ),
                        SeanceSlotConfig::Scramble { .. } => ("SCR", crate::ui_style::ACCENT_AMBER),
                        SeanceSlotConfig::Cross { .. } => ("XMD", Self::FIELD_COLOR),
                        SeanceSlotConfig::Wipe { .. } => ("WPE", crate::ui_style::ACCENT_EMERALD),
                        SeanceSlotConfig::Bridge { .. } => ("BRG", egui::Color32::from_rgb(242, 125, 82)),
                    };
                    painter.text(
                        egui::pos2(sx, rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        tag,
                        egui::FontId::monospace(8.5),
                        col,
                    );
                    sx += 26.0;
                }
                let bar = egui::Rect::from_min_max(
                    egui::pos2(sx + 2.0, rect.top() + 5.0),
                    egui::pos2(rect.right() - 5.0, rect.bottom() - 5.0),
                );
                if bar.width() > 8.0 {
                    painter.rect_filled(bar, 1.0, egui::Color32::from_rgb(24, 30, 38));
                    let fw = bar.width() * mix.clamp(0.0, 1.0);
                    painter.rect_filled(
                        egui::Rect::from_min_size(bar.min, egui::vec2(fw, bar.height())),
                        1.0,
                        crate::ui_style::ACCENT_CYAN,
                    );
                }
            }
            PatchModule::BesselMembrane { base_hz, params } => {
                // Miniature OLED drumhead + nodal circle + amber striker dot
                let c = egui::pos2(rect.left() + 12.0, rect.center().y);
                let r = 6.5_f32;
                painter.circle_stroke(c, r, egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(130, 146, 162)));
                painter.circle_stroke(c, r * 0.44, egui::Stroke::new(0.8_f32, crate::ui_style::ACCENT_CYAN));
                let ang = params.strike_azimuth * std::f32::consts::TAU;
                let hit = c + egui::vec2(ang.cos(), ang.sin()) * (params.strike_radius * r);
                painter.circle_filled(hit, 2.0, crate::ui_style::ACCENT_AMBER);
                painter.text(
                    egui::pos2(rect.left() + 24.0, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    format!("{:.0}Hz  r={:.2}  sn={:.0}%", base_hz, params.strike_radius, params.snare_wire * 100.0),
                    egui::FontId::monospace(8.5),
                    crate::ui_style::TEXT_PRIMARY,
                );
            }
            PatchModule::Cathedral { params } => {
                use leviathan_dsp::cartridge::{Cartridge, cathedral::Cathedral};
                painter.text(
                    egui::pos2(rect.left() + 7.0, rect.center().y), egui::Align2::LEFT_CENTER,
                    format!("Base {} · {:.0}% wet", Cathedral::PROGRAM_NAMES[((params.program+0.5) as usize).min(7)], params.mix*100.0),
                    egui::FontId::monospace(9.0), crate::ui_style::ACCENT_CYAN,
                );
            }
            PatchModule::Waveset { params } => {
                painter.text(
                    egui::pos2(rect.left() + 7.0, rect.center().y),
                    egui::Align2::LEFT_CENTER, format!("×{:.0} · B {:.0}%", params.repeats, params.exchange*100.0),
                    egui::FontId::monospace(9.0), crate::ui_style::ACCENT_CYAN,
                );
            }
            PatchModule::Tau { params } => {
                painter.text(
                    egui::pos2(rect.left() + 7.0, rect.center().y),
                    egui::Align2::LEFT_CENTER, format!("{} · wet {:.0}%", if params.hold {"Loop"} else {"Live"}, params.mix*100.0),
                    egui::FontId::monospace(9.0), crate::ui_style::ACCENT_CYAN,
                );
            }
            PatchModule::Aggregate { params } => {
                painter.text(
                    egui::pos2(rect.left() + 7.0, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    format!("B {:.0}% · wet {:.0}%", params.morph * 100.0, params.mix * 100.0),
                    egui::FontId::monospace(9.0), crate::ui_style::ACCENT_CYAN,
                );
            }
            PatchModule::DisorderResonator { base_hz, params } => {
                painter.text(
                    egui::pos2(rect.left() + 7.0, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    format!("{} · {:.0} Hz · D {:.0}%", params.topology.name(), base_hz, params.disorder * 100.0),
                    egui::FontId::monospace(9.0), crate::ui_style::ACCENT_CYAN,
                );
            }
            PatchModule::CodaVowel { params } => {
                let (f1, _, _, ipi) = params.effective_acoustics(params.sac_length_cm, 1.0);
                let v_tag = if params.vowel_morph < 0.35 { "a" } else if params.vowel_morph > 0.65 { "i" } else { "a/i" };
                let deg = params.off_axis.clamp(0.0, 1.0) * 180.0;
                painter.text(
                    egui::pos2(rect.left() + 7.0, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    format!("{:.1}x [{}] · {:.0}Hz · {:.0}° · {:.1}ms", params.time_stretch, v_tag, f1, deg, ipi),
                    egui::FontId::monospace(9.0), crate::ui_style::ACCENT_CYAN,
                );
            }
            PatchModule::BeaterImpulse { base_hz, params } => {
                // Miniature transient exponential decay sparkline + tau readout
                let x0 = rect.left() + 5.0;
                let y_bot = rect.bottom() - 3.0;
                let h = rect.height() - 6.0;
                let mut prev = egui::pos2(x0, y_bot - h);
                for s in 1..=12 {
                    let t = s as f32 / 12.0;
                    let amp = (-t * (2.5 + (1.0 - params.click_window) * 4.0)).exp();
                    let cur = egui::pos2(x0 + t * 38.0, y_bot - amp * h);
                    painter.line_segment([prev, cur], egui::Stroke::new(1.2_f32, crate::ui_style::ACCENT_AMBER));
                    prev = cur;
                }
                let ms = params.click_decay_seconds() * 1000.0;
                painter.text(
                    egui::pos2(rect.left() + 48.0, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    format!("{:.0}Hz  τ={:.1}ms", base_hz, ms),
                    egui::FontId::monospace(8.5),
                    crate::ui_style::ACCENT_CYAN,
                );
            }
            PatchModule::Parametron { params } => crate::parametron_ui::paint_mini(painter, rect, params, bus_word),
            PatchModule::BbShield { .. } => crate::shield_ui::paint_mini(painter, rect, bus_word),
            PatchModule::DualAvOsc { params } => {
                paint_mini_chladni_oled(painter, rect, params, bus_word);
            }
            PatchModule::MurzinAns { params } => {
                paint_mini_ans_oled(painter, rect, params, bus_word);
            }
            PatchModule::K2600Kb3 { drawbars, percussion, .. } => {
                paint_mini_kb3_oled(painter, rect, drawbars, *percussion);
            }
            PatchModule::AquiferSwarm { params } => {
                paint_mini_swarm_oled(painter, rect, params, swarm_snapshot, time_secs);
            }
            PatchModule::Cz5000 { perf, .. } => {
                painter.text(
                    egui::pos2(rect.left() + 7.0, rect.center().y),
                    egui::Align2::LEFT_CENTER, perf.mode.label(),
                    egui::FontId::monospace(9.0), crate::ui_style::ACCENT_CYAN,
                );
            }
            PatchModule::IonFilter { kind, cutoff_hz, .. } => {
                painter.text(
                    egui::pos2(rect.left() + 7.0, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    format!("{} · {:.0} Hz", crate::ion_panel::filter_short_name(*kind), cutoff_hz),
                    egui::FontId::monospace(9.0), crate::ui_style::ACCENT_CYAN,
                );
            }
            PatchModule::Mn3209Chorus { params } => {
                painter.text(
                    egui::pos2(rect.left() + 7.0, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    format!("{:.2} Hz · {:.0}% wet", params.rate_hz, params.mix * 100.0),
                    egui::FontId::monospace(9.0), crate::ui_style::ACCENT_CYAN,
                );
            }
            PatchModule::Esq1Voice { patch, .. } => {
                painter.text(
                    egui::pos2(rect.left() + 7.0, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    format!("8 voices · {}", leviathan_dsp::esq1::WaveId::from_u8(patch.oscs[0].wave).label()),
                    egui::FontId::monospace(9.0),
                    crate::ui_style::ACCENT_CYAN,
                );
            }
            PatchModule::DroidGraph { params } => {
                painter.text(
                    egui::pos2(rect.left() + 7.0, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    params.source.label(),
                    egui::FontId::monospace(9.5),
                    crate::ui_style::ACCENT_CYAN,
                );
            }
            PatchModule::PickupLooper { feedback, beats, gain } => {
                let cx = rect.left() + 14.0;
                let cy = rect.center().y;
                painter.circle_stroke(
                    egui::pos2(cx, cy),
                    6.5,
                    egui::Stroke::new(1.4_f32, crate::ui_style::ACCENT_CYAN),
                );
                painter.circle_filled(
                    egui::pos2(cx, cy),
                    2.0 + feedback * 2.5,
                    crate::ui_style::ACCENT_AMBER,
                );
                painter.text(
                    egui::pos2(rect.left() + 26.0, cy),
                    egui::Align2::LEFT_CENTER,
                    format!("{:.1}b  fb={:.0}%  x{:.2}", beats, feedback * 100.0, gain),
                    egui::FontId::monospace(8.5),
                    crate::ui_style::TEXT_PRIMARY,
                );
            }
            _ => {
                let has_bus = bus_word.is_some()
                    || def.module.input_ports().iter().any(|(_, k)| *k == SignalKind::ByteBus)
                    || def.module.output_ports().iter().any(|(_, k)| *k == SignalKind::ByteBus);
                if has_bus {
                    // 8 live gold ByteBus bit LEDs (b7..b0) + hex readout
                    let word = bus_word.unwrap_or(0);
                    for i in 0..8usize {
                        let bit = 7 - i;
                        let lit = ((word >> bit) & 1) != 0;
                        let cx = rect.left() + 10.0 + i as f32 * 13.5;
                        let cy = rect.center().y;
                        let col = if lit {
                            Self::signal_color(SignalKind::ByteBus)
                        } else {
                            egui::Color32::from_rgb(34, 40, 48)
                        };
                        painter.circle_filled(egui::pos2(cx, cy), 3.2, col);
                        painter.circle_stroke(
                            egui::pos2(cx, cy),
                            3.2,
                            egui::Stroke::new(0.8_f32, egui::Color32::from_rgb(66, 74, 86)),
                        );
                    }
                    painter.text(
                        egui::pos2(rect.right() - 6.0, rect.center().y),
                        egui::Align2::RIGHT_CENTER,
                        format!("0x{word:02X}"),
                        egui::FontId::monospace(9.5),
                        Self::signal_color(SignalKind::ByteBus),
                    );
                } else {
                    if let Some(rate_label) = rate_label {
                        painter.text(
                            egui::pos2(rect.left() + 7.0, rect.center().y),
                            egui::Align2::LEFT_CENTER,
                            rate_label,
                            egui::FontId::monospace(8.5),
                            crate::ui_style::ACCENT_EMERALD,
                        );
                    }
                    painter.text(
                        egui::pos2(rect.right() - 7.0, rect.center().y),
                        egui::Align2::RIGHT_CENTER,
                        def.module.badge(),
                        egui::FontId::monospace(8.5),
                        crate::ui_style::TEXT_MUTED,
                    );
                }
            }
        }
    }

    fn draw_gpu_field_bay(
        &self,
        ui: &mut egui::Ui,
        painter: &egui::Painter,
        bay: egui::Rect,
        actions: &mut StudioFrameActions,
    ) -> egui::Pos2 {
        // Anodized inset sub-panel for 60 Hz GPU Shader Field & Optical Probe
        painter.rect_filled(bay, 2.0, egui::Color32::from_rgb(19, 22, 29));
        painter.rect_stroke(
            bay,
            2.0,
            egui::Stroke::new(1.0_f32, egui::Color32::from_rgba_unmultiplied(198, 120, 255, 130)),
            egui::StrokeKind::Inside,
        );
        painter.text(
            bay.min + egui::vec2(7.0, 10.0),
            egui::Align2::LEFT_CENTER,
            "GPU FIELD · 60Hz",
            egui::FontId::monospace(9.5),
            Self::FIELD_COLOR,
        );
        // Quick Chladni WGSL shader toggle pill inside the GPU FIELD header
        let chld_rect = egui::Rect::from_min_size(
            egui::pos2(bay.right() - 40.0, bay.top() + 3.0),
            egui::vec2(35.0, 13.0),
        );
        let chld_resp = ui.interact(chld_rect, egui::Id::new("patch_gpu_chladni_btn"), egui::Sense::click());
        let chld_on = self.av_state.chladni_shader_active;
        painter.rect_filled(
            chld_rect,
            2.0,
            if chld_on { crate::ui_style::ACCENT_AMBER_BG } else { crate::ui_style::BG_CONTROL },
        );
        painter.rect_stroke(
            chld_rect,
            2.0,
            egui::Stroke::new(
                0.9_f32,
                if chld_on { crate::ui_style::ACCENT_AMBER } else { crate::ui_style::BORDER_SUBTLE },
            ),
            egui::StrokeKind::Inside,
        );
        painter.text(
            chld_rect.center(),
            egui::Align2::CENTER_CENTER,
            "CHLD",
            egui::FontId::monospace(8.2),
            if chld_on { crate::ui_style::ACCENT_AMBER } else { crate::ui_style::TEXT_MUTED },
        );
        if chld_resp
            .on_hover_text("Toggle built-in Chladni A/V standing-wave WGSL feedback shader")
            .clicked()
        {
            actions.toggle_chladni_shader = true;
        }
        painter.line_segment(
            [
                egui::pos2(bay.left() + 4.0, bay.top() + 18.0),
                egui::pos2(bay.right() - 4.0, bay.top() + 18.0),
            ],
            egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(50, 44, 68)),
        );

        // TouchDesigner-style recessed live OLED texture viewport (16:9)
        let tex_w = (bay.width() - 12.0).max(40.0);
        let tex_h = (tex_w * 9.0 / 16.0).min((bay.height() - 86.0).max(48.0));
        let oled = egui::Rect::from_min_size(
            egui::pos2(bay.left() + 6.0, bay.top() + 23.0),
            egui::vec2(tex_w, tex_h),
        );
        painter.rect_filled(oled, 2.0, crate::ui_style::BG_WELL);
        if let Some(tex) = self.av_state.preview_tex {
            painter.image(
                tex,
                oled,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
            if self.av_state.shader_route.lane.is_some() {
                let pts = crate::shader_bus::Probe::points(self.av_state.shader_rotation);
                let word = self.av_state.shader_latched_word.unwrap_or(0);
                for (bit, [px, py]) in pts.into_iter().enumerate() {
                    let pt = egui::pos2(
                        oled.left() + px * oled.width(),
                        oled.top() + py * oled.height(),
                    );
                    let high = ((word >> bit) & 1) != 0;
                    painter.circle_filled(
                        pt,
                        2.2,
                        if high { Self::FIELD_COLOR } else { egui::Color32::from_rgb(20, 24, 30) },
                    );
                    painter.circle_stroke(pt, 2.6, egui::Stroke::new(0.8_f32, Self::FIELD_COLOR));
                }
            }
        } else {
            painter.text(
                oled.center(),
                egui::Align2::CENTER_CENTER,
                "WGSL FIELD",
                egui::FontId::monospace(9.5),
                crate::ui_style::TEXT_DIM,
            );
        }
        painter.rect_stroke(
            oled,
            2.0,
            egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(76, 62, 102)),
            egui::StrokeKind::Inside,
        );
        let oled_resp = ui.interact(oled, egui::Id::new("patch_gpu_oled"), egui::Sense::click());
        if oled_resp.secondary_clicked() { actions.open_visual_studio = true; }
        if oled_resp.on_hover_text("Click for Scene (F6) · right-click for Visual Patch Studio").clicked() {
            actions.open_scene_deck = true;
        }

        // Live Audio Scope + 4-band energy OLED bar directly below viewport
        let scope_rect = egui::Rect::from_min_size(
            egui::pos2(bay.left() + 6.0, oled.bottom() + 5.0),
            egui::vec2(tex_w, 26.0),
        );
        painter.rect_filled(scope_rect, 2.0, crate::ui_style::BG_WELL);
        painter.rect_stroke(
            scope_rect,
            2.0,
            egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(42, 50, 62)),
            egui::StrokeKind::Inside,
        );
        let wave_w = scope_rect.width() - 34.0;
        let cy = scope_rect.center().y;
        let samples = 32usize;
        let mut prev = egui::pos2(scope_rect.left() + 2.0, cy);
        for i in 0..samples {
            let idx = (i * 255) / (samples - 1);
            let s = (f32::from(self.av_state.scope.wave_l[idx]) - 128.0) / 128.0;
            let pt = egui::pos2(
                scope_rect.left() + 2.0 + (i as f32 / (samples - 1) as f32) * wave_w,
                cy - s * (scope_rect.height() * 0.42),
            );
            if i > 0 {
                painter.line_segment([prev, pt], egui::Stroke::new(1.1_f32, crate::ui_style::ACCENT_CYAN));
            }
            prev = pt;
        }
        // 4 spectral energy mini-bars (SUB / LM / HM / AIR)
        let band_cols = [
            egui::Color32::from_rgb(236, 126, 86),
            crate::ui_style::ACCENT_AMBER,
            crate::ui_style::ACCENT_CYAN,
            Self::FIELD_COLOR,
        ];
        for (bi, (&val, col)) in self.av_state.scope.bands.iter().zip(band_cols).enumerate() {
            let bx = scope_rect.right() - 28.0 + bi as f32 * 6.5;
            let bh = (val.clamp(0.0, 1.0) * (scope_rect.height() - 6.0)).max(1.5);
            let brect = egui::Rect::from_min_max(
                egui::pos2(bx, scope_rect.bottom() - 3.0 - bh),
                egui::pos2(bx + 4.5, scope_rect.bottom() - 3.0),
            );
            painter.rect_filled(brect, 1.0, col);
        }

        // Interactive Optical Probe Router + metallic violet output jack
        let ctrl_y = scope_rect.bottom() + 14.0;
        let route_rect = egui::Rect::from_min_size(
            egui::pos2(bay.left() + 6.0, ctrl_y - 9.0),
            egui::vec2(88.0, 18.0),
        );
        let route_resp = ui.interact(route_rect, egui::Id::new("patch_gpu_probe_route"), egui::Sense::click());
        let routed = self.av_state.shader_route.lane;
        painter.rect_filled(
            route_rect,
            2.0,
            if routed.is_some() {
                egui::Color32::from_rgb(58, 34, 82)
            } else {
                crate::ui_style::BG_CONTROL
            },
        );
        painter.rect_stroke(
            route_rect,
            2.0,
            egui::Stroke::new(
                1.0_f32,
                if route_resp.hovered() || routed.is_some() {
                    Self::FIELD_COLOR
                } else {
                    crate::ui_style::BORDER_SUBTLE
                },
            ),
            egui::StrokeKind::Inside,
        );
        let route_lbl = match routed {
            Some(l) => format!("Probe → L{}", l + 1),
            None => "Probe: Off".into(),
        };
        painter.text(
            route_rect.center(),
            egui::Align2::CENTER_CENTER,
            route_lbl,
            egui::FontId::monospace(9.5),
            if routed.is_some() { egui::Color32::WHITE } else { crate::ui_style::TEXT_MUTED },
        );
        if route_resp
            .on_hover_text("Click to cycle the 60 Hz GPU optical probe return through the lanes or turn it off")
            .clicked()
        {
            let next_lane = match routed {
                None => Some(0),
                Some(l) if usize::from(l) + 1 < NUM_LANES => Some(l + 1),
                Some(_) => None,
            };
            let mut next = self.av_state.shader_route;
            next.lane = next_lane;
            actions.shader_route_update = Some(next);
        }

        // Feedback loop pill (FB)
        let fb_rect = egui::Rect::from_min_size(
            egui::pos2(route_rect.right() + 4.0, ctrl_y - 9.0),
            egui::vec2(30.0, 18.0),
        );
        let fb_resp = ui.interact(fb_rect, egui::Id::new("patch_gpu_probe_fb"), egui::Sense::click());
        let fb_on = self.av_state.shader_route.feedback && routed.is_some();
        painter.rect_filled(
            fb_rect,
            2.0,
            if fb_on { crate::ui_style::ACCENT_AMBER_BG } else { crate::ui_style::BG_CONTROL },
        );
        painter.rect_stroke(
            fb_rect,
            2.0,
            egui::Stroke::new(
                1.0_f32,
                if fb_on { crate::ui_style::ACCENT_AMBER } else { crate::ui_style::BORDER_SUBTLE },
            ),
            egui::StrokeKind::Inside,
        );
        painter.text(
            fb_rect.center(),
            egui::Align2::CENTER_CENTER,
            "FB",
            egui::FontId::monospace(9.5),
            if fb_on { crate::ui_style::ACCENT_AMBER } else { crate::ui_style::TEXT_MUTED },
        );
        if fb_resp
            .on_hover_text("Toggle optical probe feedback (Return → Lookup)")
            .clicked()
        {
            let mut next = self.av_state.shader_route;
            next.feedback = !next.feedback;
            actions.shader_route_update = Some(next);
        }

        // Metallic violet 60 Hz Optical Probe jack on right edge of GPU bay
        let jack_pos = egui::pos2(bay.right() - 10.0, ctrl_y);
        Self::paint_eurorack_jack(painter, jack_pos, Self::FIELD_COLOR, true, routed.is_some());
        if let Some(w) = self.av_state.shader_latched_word.filter(|_| routed.is_some()) {
            painter.text(
                egui::pos2(bay.left() + 7.0, bay.bottom() - 8.0),
                egui::Align2::LEFT_CENTER,
                format!("OPTIC 0x{w:02X} · 60Hz S&H"),
                egui::FontId::monospace(9.0),
                Self::FIELD_COLOR,
            );
        }
        jack_pos
    }

    /// Double-line braided frame-rate cord visually distinguishing 60 Hz GPU optical
    /// probe links from 48 kHz sample-rate audio/CV/ByteBus patch cords.
    fn paint_av_field_cable(
        painter: &egui::Painter,
        p0: egui::Pos2,
        p1: egui::Pos2,
        feedback: bool,
    ) {
        let dist = p0.distance(p1);
        let dx = (p1.x - p0.x).abs().max(40.0) * 0.25;
        let sag = (dist * 0.16).clamp(28.0, 90.0);
        let c1 = egui::pos2(p0.x + dx, p0.y + sag);
        let c2 = egui::pos2(p1.x - dx, p1.y + sag);
        let outer_col = if feedback {
            crate::ui_style::ACCENT_AMBER
        } else {
            Self::FIELD_COLOR
        };
        // Outer braided sheath
        painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
            [p0, c1, c2, p1],
            false,
            egui::Color32::TRANSPARENT,
            egui::Stroke::new(4.2_f32, egui::Color32::from_rgba_unmultiplied(outer_col.r(), outer_col.g(), outer_col.b(), 140)),
        ));
        // Dark center channel to create the distinctive double-line frame-rate boundary look
        painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
            [p0, c1, c2, p1],
            false,
            egui::Color32::TRANSPARENT,
            egui::Stroke::new(1.6_f32, egui::Color32::from_rgb(13, 16, 22)),
        ));
        // Inner luminous violet core
        painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
            [p0, c1, c2, p1],
            false,
            egui::Color32::TRANSPARENT,
            egui::Stroke::new(0.9_f32, Self::FIELD_COLOR),
        ));
        for pt in [p0, p1] {
            painter.circle_filled(pt, 3.2, Self::FIELD_COLOR);
            painter.circle_stroke(pt, 4.0, egui::Stroke::new(1.0_f32, outer_col));
        }
    }

    fn paint_bezier_cable(
        painter: &egui::Painter,
        p0: egui::Pos2,
        p1: egui::Pos2,
        color: egui::Color32,
        width: f32,
    ) {
        // Physical Eurorack patch cord gravity drape (catenary-like sag)
        let dist = p0.distance(p1);
        let dx = (p1.x - p0.x).abs().max(28.0) * 0.22;
        let sag = (dist * 0.24).clamp(24.0, 110.0);
        let c1 = egui::pos2(p0.x + dx, p0.y + sag);
        let c2 = egui::pos2(p1.x - dx, p1.y + sag);
        let shadow = egui::Color32::from_rgba_unmultiplied(0, 0, 0, 115);
        let mut pts_shadow = [p0, c1, c2, p1];
        for pt in &mut pts_shadow {
            pt.y += 3.0;
        }
        painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
            pts_shadow,
            false,
            egui::Color32::TRANSPARENT,
            egui::Stroke::new(width + 2.2, shadow),
        ));
        // Dark outer jacket casing so overlapping cords stay cleanly separated
        painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
            [p0, c1, c2, p1],
            false,
            egui::Color32::TRANSPARENT,
            egui::Stroke::new(width + 1.8, egui::Color32::from_rgb(10, 13, 17)),
        ));
        // Vivid color-coded patch cord jacket (last CubicBezier keeps exact p1 endpoint)
        painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
            [p0, c1, c2, p1],
            false,
            egui::Color32::TRANSPARENT,
            egui::Stroke::new(width + 0.4, color),
        ));
        // Plug barrel caps at both jacks
        for pt in [p0, p1] {
            painter.circle_filled(pt, 3.0, color);
            painter.circle_stroke(pt, 3.6, egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(18, 22, 28)));
        }
    }

    fn draw_source_jack(
        &mut self,
        ui: &mut egui::Ui,
        painter: &egui::Painter,
        pos: egui::Pos2,
        label: &str,
        kind: SignalKind,
        src: PatchSource,
        actions: &mut StudioFrameActions,
    ) {
        let col = Self::signal_color(kind);
        let hit = egui::Rect::from_center_size(pos, egui::vec2(18.0, 18.0));
        let resp = ui.interact(
            hit,
            egui::Id::new(("patch_src", format!("{src:?}"))),
            egui::Sense::click(),
        );
        let active = self.pending_wire == Some(PendingWire::FromSource(src, kind));
        Self::paint_eurorack_jack(painter, pos, col, true, active || resp.hovered());
        painter.text(
            pos - egui::vec2(9.0, 0.0),
            egui::Align2::RIGHT_CENTER,
            label,
            egui::FontId::monospace(10.8),
            egui::Color32::from_rgb(228, 236, 246),
        );
        if resp.clicked() {
            match self.pending_wire {
                Some(PendingWire::FromDest(dst, _)) => {
                    actions.graph_changed |= self.complete_wire(src, dst);
                }
                Some(PendingWire::FromSource(prev, _)) if prev == src => {
                    self.pending_wire = None;
                }
                _ => {
                    self.pending_wire = Some(PendingWire::FromSource(src, kind));
                }
            }
        }
        if resp.secondary_clicked() {
            actions.graph_changed |= self.disconnect_source(src);
        }
        let consequence = match self.pending_wire {
            Some(PendingWire::FromDest(dst, _)) => self.connection_hint(dst),
            _ => "",
        };
        resp.on_hover_text(format!(
            "{label} ({kind:?} out) · Click to patch, right-click to clear\n{consequence}"
        ));
    }

    fn draw_compact_source_jack(
        &mut self,
        ui: &mut egui::Ui,
        painter: &egui::Painter,
        pos: egui::Pos2,
        short: &str,
        kind: SignalKind,
        src: PatchSource,
        actions: &mut StudioFrameActions,
    ) {
        let col = Self::signal_color(kind);
        let hit = egui::Rect::from_center_size(pos, egui::vec2(26.0, 16.0));
        let resp = ui.interact(
            hit,
            egui::Id::new(("patch_csrc", format!("{src:?}"))),
            egui::Sense::click(),
        );
        painter.rect_filled(hit, 3.0, egui::Color32::from_rgb(36, 43, 55));
        painter.rect_stroke(
            hit,
            3.0,
            egui::Stroke::new(1.0_f32, col),
            egui::StrokeKind::Inside,
        );
        painter.text(
            pos,
            egui::Align2::CENTER_CENTER,
            short,
            egui::FontId::monospace(10.5),
            col,
        );
        if resp.clicked() {
            match self.pending_wire {
                Some(PendingWire::FromDest(dst, _)) => {
                    actions.graph_changed |= self.complete_wire(src, dst);
                }
                _ => self.pending_wire = Some(PendingWire::FromSource(src, kind)),
            }
        }
        if resp.secondary_clicked() {
            actions.graph_changed |= self.disconnect_source(src);
        }
        let consequence = match self.pending_wire {
            Some(PendingWire::FromDest(dst, _)) => self.connection_hint(dst),
            _ => "Choose an input; incompatible attempts keep this source selected.",
        };
        resp.on_hover_text(format!("{short} ({kind:?} out)\n{consequence}"));
    }

    fn draw_dest_jack(
        &mut self,
        ui: &mut egui::Ui,
        painter: &egui::Painter,
        pos: egui::Pos2,
        label: &str,
        kind: SignalKind,
        dst: PatchDest,
        actions: &mut StudioFrameActions,
    ) {
        let col = Self::signal_color(kind);
        let hit = egui::Rect::from_center_size(pos, egui::vec2(18.0, 18.0));
        let resp = ui.interact(
            hit,
            egui::Id::new(("patch_dst", format!("{dst:?}"))),
            egui::Sense::click(),
        );
        let active = self.pending_wire == Some(PendingWire::FromDest(dst, kind));
        Self::paint_eurorack_jack(painter, pos, col, false, active || resp.hovered());
        painter.text(
            pos + egui::vec2(8.0, 0.0),
            egui::Align2::LEFT_CENTER,
            label,
            egui::FontId::monospace(10.8),
            egui::Color32::from_rgb(228, 236, 246),
        );
        if resp.clicked() {
            match self.pending_wire {
                Some(PendingWire::FromSource(src, _)) => {
                    actions.graph_changed |= self.complete_wire(src, dst);
                }
                Some(PendingWire::FromDest(prev, _)) if prev == dst => {
                    self.pending_wire = None;
                }
                _ => {
                    self.pending_wire = Some(PendingWire::FromDest(dst, kind));
                }
            }
        }
        if resp.secondary_clicked() {
            actions.graph_changed |= self.disconnect_dest(dst);
        }
        resp.on_hover_text(format!(
            "{label} ({kind:?} in) · Click to patch, right-click to clear\n{}",
            self.connection_hint(dst),
        ));
    }

    fn draw_bottom_inspector(
        &mut self,
        ui: &mut egui::Ui,
        bpm: f64,
        telemetry: &PatchTelemetry,
        actions: &mut StudioFrameActions,
    ) {
        let Some(sel_id) = self.selected_node else {
            ui.small("Select any module card on the canvas above to edit its parameters.");
            return;
        };
        let Some(ni) = self.graph.node_index(sel_id) else {
            self.selected_node = None;
            return;
        };

        let mut def = self.graph.nodes[ni];
        let mut voicings = self.graph.voicings;
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            ui.strong(format!("Inspector · {} #{}", def.module.title(), def.id));
            if !matches!(def.module, PatchModule::Probe { .. }) {
                changed |= ui.checkbox(&mut def.bypassed, "Bypass").changed();
            }
            if !matches!(def.module, PatchModule::Probe { .. } | PatchModule::Delay { .. }) {
                egui::ComboBox::from_id_salt(("module_run_mode", def.id))
                    .selected_text(match def.run_mode { RunMode::Free => "Free running", RunMode::Composition => "Follow composition" })
                    .show_ui(ui, |ui| {
                        changed |= ui.selectable_value(&mut def.run_mode, RunMode::Free, "Free running").changed();
                        changed |= ui.selectable_value(&mut def.run_mode, RunMode::Composition, "Follow composition").changed();
                    }).response.on_hover_text("Free running modules continue independently. Composition modules follow transport run/reset and sequenced controls.");
            }
            if let Some(w) = telemetry.node_bus_words[ni] {
                ui.monospace(format!("Live Bus: 0x{w:02X} ({w:08b})"));
            }
        });

        match def.module {
            PatchModule::BbConverter { .. } | PatchModule::BbLookup { .. } => {
                ui.small("Audio input averages left and right into one byte. Audio output is mono on both channels.");
            }
            PatchModule::BbParallelSum { .. } | PatchModule::BbRoulette { .. } => {
                ui.small("Audio input uses (L+R)/2 as a scalar control. Generated audio is mono on both channels.");
            }
            PatchModule::BbFan { .. } => {
                ui.small("Fan audio routing is unavailable; this module is an editor draft and cannot run yet.");
            }
            PatchModule::DacStage { .. } => {
                ui.small("Audio output preserves stereo. The Word output encodes the (L+R)/2 mono average.");
            }
            PatchModule::BesselMembrane { .. } => {
                ui.small("Center pickup is left; rim pickup is right. Separate pickup outputs are mono on both channels. Excite In uses (L+R)/2 as a mono force.");
                ui.small("Modal approximation; acoustic and hardware parity have not been established. Up to four membrane modules, including bypassed modules.");
            }
            PatchModule::Cathedral { .. } => {
                ui.small("Wet diffusion spreads stereo. FX send is wet only. Patch through a processor to FX return and raise return gain slowly. Return cycles add one sample.");
                ui.small("Root is V/oct. Macro CV adds V/10. Strike excites the strings. Freeze holds the tank and blocks new input.");
            }
            PatchModule::Waveset { .. } => {
                ui.small("A sets cycle length. B supplies a second waveset, defaulting to A. Stereo shares one cut. Pitch is V/oct. Morph adds V/10. Hold after recording. Trigger restarts the sequence.");
            }
            PatchModule::Tau { .. } => {
                ui.small("A and B feed independent analyses. B defaults to A. Pitch adds V/oct. Morph adds V/10 to all blends. Hold after recording. Trigger restarts the loop. Resynthesis changes phase.");
            }
            PatchModule::Aggregate { .. } => {
                ui.small("Analyze drives separate L/R envelopes. Grain and Carrier use Material or fall back to Analyze. Resynthesis replaces source phase.");
                ui.small("Hold ≥1 V freezes levels and grain history. Pitch is V/oct. Morph adds V/10. Set bits force B. Trigger strikes bells.");
            }
            PatchModule::DisorderResonator { .. } => {
                ui.small("A seeded 32-site resonant body. Strike starts a new excitation while retaining the existing tail. Up to two bodies per patch.");
                ui.small("Strength is 0–10 V; unpatched strength is full. Coupling, Disorder and position CV add V/10. Reset clears the body; editing controls does not strike it.");
            }
            PatchModule::CodaVowel { .. } => {
                ui.small("8x time-stretched sperm whale Kirchhoff distal air-sac valve resonator, asymmetric 3.104 ms spermaceti IPI waveguide, and Zimmer shaded-horn radiation.");
                ui.small("V/Oct transposes formants and IPI (0 V = C4). Vowel CV opens the air-sac shunt (-10.5 dB HF muffler); Off-Axis CV sweeps 0–180° hydrophone beaming.");
            }
            PatchModule::BbShield { .. } => {
                ui.small("Sixteen gates are four mothers. Transpose them, then add in pairs down to one judge. Reading takes 64 steps: a single line taps once and a double line twice.");
                ui.small("A true judge is always even and sits in the low octave. Hold Flaw to flip one line and hear it jump.");
            }
            PatchModule::Parametron { .. } => {
                ui.small("Eight coils, each pumped at twice its pitch, ring in one of two opposite phases. Together they hold a byte.");
                ui.small("Quench rests the cores, then each takes the majority of its ByteBus bit, neighbours and memory. Unpatched, Quench follows the byte's clock.");
            }
            PatchModule::BeaterImpulse { .. } => {
                ui.small("Drum Out and Click Spike are mono on both channels. Vel / Idx controls both strike velocity and algebra index.");
            }
            PatchModule::Cz5000 { .. } => {
                ui.small("Two native four-voice uPD933 cores with full eight-stage DCO, DCW and DCA programs. Up to two CZ-5000 nodes per patch. V/Oct: 0 V = C4; a falling gate releases the held allocation.");
                ui.small("Poly uses Tone A on both chips. Tone Mix stacks A/B; Split separates them at the split note. Multi uses eight pulse-divided slots with explicit transpose, not stored note phrases.");
                ui.small("Gate height / 10 V supplies velocity. Upper V/Oct overrides held Tone B pitch outside Poly. Chip B Tap is mono on both channels before the B level and stereo spread.");
                ui.small("Audio is stereo with optional A/B spread. Dry PD is the host-resampled stereo signal before chorus. Chorus CV adds V/10 to depth. ByteBus drives DCW and can optionally reset Multi dividers on B7 rising edges.");
                ui.small("Full native tone/envelope model plus authored BBD-inspired chorus; complete CZ-5000 hardware parity has not been established.");
            }
            PatchModule::Mn3209Chorus { .. } => {
                ui.small("Stereo input and output. Depth CV adds V/10 to depth; rate CV uses 1 V/oct. Wet Out contains only the modeled delay path. Up to four standalone chorus nodes per patch.");
                ui.small("Dry left/right stay independent. Wet width 0 averages wet channels to mono; width 1 preserves independent wet channels. Depth 0 or mix 0 is exact dry bypass.");
            }
            PatchModule::Esq1Voice { .. } => {
                ui.small("Eight rotating voices; up to two ESQ-1 nodes per patch. V/Oct: 0 V = C4. A gate opens the voice; its falling edge begins release.");
                ui.small("Ext Audio averages (L+R)/2 before the active voice filter and envelope. For external filtering, hold Gate and disable DCA1–3. Stereo follows patch pan; Raw DOC is mono on both channels. Env2 CV is bipolar ±5 V.");
                ui.small("Procedural waves and an inspired filter model; hardware parity has not been established.");
            }
            PatchModule::DroidGraph { .. } => {
                ui.small("Gate holds the voice; tracker note events retrigger even while Gate stays high. Audio is mono on both channels; Envelope is 0–10 V.");
                ui.small("X/Y/Z/W add CV / 10 V to each knob. Phase and Amp use ±5 V for full bipolar modulation. Pulse Reset to clear the voice.");
            }
            PatchModule::DualAvOsc { .. } => {
                ui.small("Closed-loop 2D Chladni/Hydra optical plate inside the audio loop. Patch Field Bus from Tracker/GPU Probe to perturb modes & warp.");
            }
            PatchModule::MurzinAns { .. } => {
                ui.small("1957 Soviet ANS optical synthesizer (72 pure-sine tracks). Scratch glowing filaments on the mastic glass plate, or patch Field Bus / Lamp In to shutter partials optically.");
            }
            PatchModule::K2600Kb3 { .. } => {
                ui.small("Kurzweil K2600 KB3 79-wheel electromagnetic tonewheel organ. Patch Field Bus from ANS or GPU Probe to pull upper drawbars optically.");
            }
            PatchModule::AquiferSwarm { .. } => {
                ui.small("3D Particle-Physics Pulsar Swarm & Underground Stone Cistern with Binaural Hydrophone Probes and all 25 Null Run non-Western tunings.");
            }
            PatchModule::Delay { .. } => {
                ui.small("Send CV scales the signal entering the line from 0 to 10 V. An empty Send CV jack sends the full signal.");
            }
            PatchModule::PickupLooper { .. } => {
                ui.small("Transport-synced stereo overdub looper (up to 8 s per slot, max 2 per patch). Hold Record gate to layer input (old*(1-fb) + in*fb); pulse Trig to restart from beat 0.");
            }
            PatchModule::CrtSpeaker {
                model: CrtModel::Bedroom13Inch,
            } => {
                ui.small("The 13-inch TV intentionally averages left and right to mono on both channels.");
            }
            PatchModule::CrtSpeaker {
                model: CrtModel::Trinitron20Inch,
            } => {
                ui.small("The 20-inch stereo TV intentionally crossfeeds 22% of each input into the opposite channel.");
            }
            _ => {}
        }
        if let Some(text) = crate::ion_patch_ui::help(&def.module) {
            ui.small(text);
            ui.small("The Ion's own DSP; hardware parity has not been established.");
        }
        match &mut def.module {
            PatchModule::Probe { name } => {
                let id = ui.id().with(("probe_name", def.id));
                let mut text = ui.data_mut(|data| data.get_temp::<String>(id))
                    .unwrap_or_else(|| name.as_str().to_owned());
                let response = ui.add(egui::TextEdit::singleline(&mut text).id(id));
                if response.changed() {
                    if let Some(next) = leviathan_dsp::patchbay::ProbeName::new(&text) {
                        *name = next;
                        changed = true;
                    }
                }
                if response.has_focus() {
                    ui.data_mut(|data| data.insert_temp(id, text));
                } else {
                    ui.data_mut(|data| data.remove::<String>(id));
                }
                let reading = self.probe_readings.iter().find(|(id, _)| *id == def.id)
                    .map(|(_, reading)| reading);
                crate::probe_ui::meter(ui, reading, true);
            }
            PatchModule::Drive { params } => {
                let before = *params;
                crate::drive_ui::draw(ui, params);
                changed |= *params != before;
            }
            PatchModule::Vca { gain_db, exponential } => {
                changed |= ui.add(egui::DragValue::new(gain_db).range(-60.0..=24.0)
                    .speed(0.2).prefix("Gain ").custom_formatter(|v, _| {
                        if v <= -60.0 { "Off".into() } else { format!("{v:.1} dB") }
                    })
                    .custom_parser(|text| {
                        let text = text.trim();
                        if text.eq_ignore_ascii_case("off") { Some(-60.0) }
                        else { text.trim_end_matches("dB").trim().parse().ok() }
                    })).changed();
                changed |= ui.checkbox(exponential, "Exponential CV").changed();
            }
            PatchModule::Mixer { levels, pans } => {
                for (index, (level, pan)) in levels.iter_mut().zip(pans).enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(format!("Input {}", index + 1));
                        changed |= ui.add(egui::DragValue::new(level).range(0.0..=1.0).speed(0.01).prefix("Level ")).changed();
                        changed |= ui.add(egui::DragValue::new(pan).range(-1.0..=1.0).speed(0.01).prefix("Pan ")).changed();
                    });
                }
            }
            PatchModule::Seance {
                size,
                seed,
                mix,
                slots,
                release_ms,
            } => {
                ui.horizontal_wrapped(|ui| {
                    egui::ComboBox::from_id_salt("seance_fft_sz")
                        .selected_text(format!("FFT {}", size.samples()))
                        .show_ui(ui, |ui| {
                            for sz in FftSize::ALL {
                                changed |= ui
                                    .selectable_value(size, sz, format!("{}", sz.samples()))
                                    .changed();
                            }
                        });
                    changed |= ui
                        .add(egui::DragValue::new(seed).range(0..=999).prefix("Seed "))
                        .changed();
                    changed |= Self::parameter_slider(ui, egui::Slider::new(mix, 0.0..=1.0).text("Dry/Wet"))
                        .changed();
                });
                changed |= ui.add(egui::DragValue::new(release_ms).range(5.0..=500.0)
                    .speed(1.0).prefix("Freeze release ").suffix(" ms")).changed();
                let latency = size.latency_samples();
                if telemetry.sample_rate_hz.is_finite() && telemetry.sample_rate_hz > 0.0 {
                    ui.monospace(format!(
                        "Latency: {latency} samples · {:.2} ms at {:.0} Hz",
                        latency as f32 * 1000.0 / telemetry.sample_rate_hz,
                        telemetry.sample_rate_hz,
                    ));
                } else {
                    ui.monospace(format!(
                        "Latency: {latency} samples · audio rate unavailable"
                    ));
                }
                ui.small("Dry/Wet and Bypass retain this delay on both channels. Bypass keeps spectral processing active with the same CPU cost.");
                ui.small("Parallel paths are not automatically aligned. Changing FFT size restarts spectral reconstruction.");
                if slots
                    .iter()
                    .any(|slot| matches!(slot, SeanceSlotConfig::Bridge { .. }))
                {
                    ui.small("Bypass holds ACT at 0x00 with its clock low. ACT clocks describe processed spectral frames, not the later audible output.");
                }
                let mut freeze_count = slots
                    .iter()
                    .filter(|s| matches!(s, SeanceSlotConfig::Freeze { .. }))
                    .count();
                for (si, slot) in slots.iter_mut().enumerate() {
                    let was_freeze = matches!(slot, SeanceSlotConfig::Freeze { .. });
                    ui.horizontal_wrapped(|ui| {
                        ui.monospace(format!("Exp {}:", si + 1));
                        let cur_tag = match slot {
                            SeanceSlotConfig::Off => "Off",
                            SeanceSlotConfig::Freeze { .. } => "Freeze",
                            SeanceSlotConfig::Scramble { .. } => "Scramble",
                            SeanceSlotConfig::Cross { .. } => "Cross (A×B)",
                            SeanceSlotConfig::Wipe { .. } => "Wipe",
                            SeanceSlotConfig::Bridge { .. } => "Bridge (8-Band)",
                        };
                        egui::ComboBox::from_id_salt(("seance_slot", si))
                            .selected_text(cur_tag)
                            .show_ui(ui, |ui| {
                                if ui.selectable_label(matches!(slot, SeanceSlotConfig::Off), "Off").clicked() {
                                    *slot = SeanceSlotConfig::Off; changed = true;
                                }
                                let can_freeze = was_freeze || freeze_count < MAX_FREEZE_SLOTS;
                                if ui.add_enabled(can_freeze, egui::SelectableLabel::new(was_freeze, "Freeze"))
                                    .on_disabled_hover_text("Each Séance row supports at most two independent Freeze slots.")
                                    .clicked() {
                                    *slot = SeanceSlotConfig::Freeze { active: true, drift: 0.12 }; changed = true;
                                }
                                if ui.selectable_label(matches!(slot, SeanceSlotConfig::Scramble { .. }), "Scramble").clicked() {
                                    *slot = SeanceSlotConfig::Scramble { range_semitones: 3.0, hold_frames: 8, phase_diffuse: 0.1 }; changed = true;
                                }
                                if ui.selectable_label(matches!(slot, SeanceSlotConfig::Cross { .. }), "Cross (A×B)").clicked() {
                                    *slot = SeanceSlotConfig::Cross { mode: CrossMode::Multiply, depth: 0.7, smooth: 0.35 }; changed = true;
                                }
                                if ui.selectable_label(matches!(slot, SeanceSlotConfig::Wipe { .. }), "Wipe").clicked() {
                                    *slot = SeanceSlotConfig::Wipe { wipe: 0.0, soft: 0.25 }; changed = true;
                                }
                                if ui.selectable_label(matches!(slot, SeanceSlotConfig::Bridge { .. }), "Bridge (8-Band)").clicked() {
                                    *slot = SeanceSlotConfig::Bridge { thresh_dbfs: -36.0, hyst_db: 6.0, slew_ms: 20.0 }; changed = true;
                                }
                            });
                        match slot {
                            SeanceSlotConfig::Off => {}
                            SeanceSlotConfig::Freeze { active, drift } => {
                                changed |= ui.checkbox(active, "Hold").changed();
                                changed |= Self::parameter_slider(ui, egui::Slider::new(drift, 0.0..=1.0).text("Drift")).changed();
                            }
                            SeanceSlotConfig::Scramble { range_semitones, hold_frames, phase_diffuse } => {
                                changed |= Self::parameter_slider(ui, egui::Slider::new(range_semitones, 0.0..=12.0).text("Range st")).changed();
                                changed |= ui.add(egui::DragValue::new(hold_frames).range(1..=64).prefix("Hold ").suffix(" frames")).changed();
                                changed |= Self::parameter_slider(ui, egui::Slider::new(phase_diffuse, 0.0..=1.0).text("Phase diffuse")).changed();
                            }
                            SeanceSlotConfig::Cross { mode, depth, smooth } => {
                                changed |= ui.selectable_value(mode, CrossMode::Multiply, "Mult").changed();
                                changed |= ui.selectable_value(mode, CrossMode::Morph, "Morph").changed();
                                changed |= Self::parameter_slider(ui, egui::Slider::new(depth, 0.0..=1.0).text("Depth")).changed();
                                changed |= Self::parameter_slider(ui, egui::Slider::new(smooth, 0.0..=1.0).text("Smooth")).changed();
                            }
                            SeanceSlotConfig::Wipe { wipe, soft } => {
                                changed |= Self::parameter_slider(ui, egui::Slider::new(wipe, -1.0..=1.0).text("Wipe")).changed();
                                changed |= Self::parameter_slider(ui, egui::Slider::new(soft, 0.0..=1.0).text("Soft")).changed();
                            }
                            SeanceSlotConfig::Bridge { thresh_dbfs, hyst_db, slew_ms } => {
                                changed |= Self::parameter_slider(ui, egui::Slider::new(thresh_dbfs, -72.0..=0.0).text("Threshold dB")).changed();
                                changed |= Self::parameter_slider(ui, egui::Slider::new(hyst_db, 0.0..=24.0).text("Hysteresis dB")).changed();
                                changed |= Self::parameter_slider(ui, egui::Slider::new(slew_ms, 0.0..=250.0).text("Slew ms")).changed();
                            }
                        }
                    });
                    freeze_count = freeze_count
                        + usize::from(matches!(slot, SeanceSlotConfig::Freeze { .. }))
                        - usize::from(was_freeze);
                }
            }
            PatchModule::BbShield { root, flaw } => {
                changed |= crate::shield_ui::editor(ui, root, flaw, telemetry.node_bus_words[ni]);
                if ui.button("Show the Shield scene").on_hover_text("Replace the Scene shader with the chart in sand.").clicked() {
                    actions.show_shield_scene = true;
                }
            }
            PatchModule::BbSigil { path, reverse } => {
                for (i, pair) in leviathan_dsp::sigil::NAMES.chunks_exact(2).enumerate() {
                    ui.horizontal(|ui| {
                        changed |= ui.radio_value(path, (2*i) as u8, pair[0]).changed();
                        changed |= ui.radio_value(path, (2*i+1) as u8, pair[1]).changed();
                    });
                }
                changed |= ui.checkbox(reverse, "Reverse path").changed();
            }
            PatchModule::BbWatchtower { table, offset } => {
                for (i, label) in ["Air", "Water", "Earth", "Fire"].into_iter().enumerate() {
                    changed |= ui.radio_value(table, i as u8, label).changed();
                }
                changed |= ui.add(egui::Slider::new(offset, 0..=155).text("Cell offset")).changed();
            }
            PatchModule::BbDream { auto } => {
                changed |= ui.checkbox(auto, "Auto · listen 16 / dream 16").changed();
            }
            PatchModule::Kinetic { params } => {
                ui.small("One per patch. Clock overrides tempo. Lower Threshold for more strikes.");
                ui.small("Patch Mix to Master Aux. Select Mesh → Kinetic Sculpture to see the blades.");
                changed |= ui.add(egui::Slider::new(&mut params.drive, 0.0..=1.0).text("Drive")).changed();
                changed |= ui.add(egui::Slider::new(&mut params.coupling, 0.0..=1.0).text("Coupling")).changed();
                changed |= ui.add(egui::Slider::new(&mut params.damping, 0.0..=1.0).text("Damping")).changed();
                changed |= ui.add(egui::Slider::new(&mut params.threshold, 0.0..=1.0).text("Threshold")).changed();
                changed |= ui.add(egui::Slider::new(&mut params.rate, 1..=12).text("Ticks / beat")).changed();
                changed |= ui.add(egui::Slider::new(&mut params.root, 24..=72).text("Root MIDI")).changed();
                changed |= ui.add(egui::Slider::new(&mut params.gain, 0.0..=1.0).text("Mix gain")).changed();
            }
            PatchModule::DoubleHelix { params } => {
                ui.small("Clock overrides tempo. Patch Mix to Master Aux. For visuals select Mesh → Double Helix.");
                changed |= ui.add(egui::Slider::new(&mut params.turns, 1.0..=12.0).text("Winding")).changed();
                changed |= ui.add(egui::Slider::new(&mut params.rotation, 0.0..=1.0).text("Rotation")).changed();
                changed |= ui.add(egui::Slider::new(&mut params.reach, 0.0..=1.0).text("Reach")).changed();
                changed |= ui.add(egui::Slider::new(&mut params.coupling, 0.0..=1.0).text("Coupling")).changed();
                changed |= ui.add(egui::Slider::new(&mut params.stride, 1..=32).text("Stride")).changed();
                changed |= ui.add(egui::Slider::new(&mut params.rate, 1..=16).text("Ticks / beat")).changed();
                changed |= ui.add(egui::Slider::new(&mut params.root, 24..=72).text("Root MIDI")).changed();
                changed |= ui.add(egui::Slider::new(&mut params.gain, 0.0..=1.0).text("Mix gain")).changed();
            }
            PatchModule::BbYarrow { seed, mode, coins } => {
                changed |= ui.add(egui::DragValue::new(seed).prefix("Seed ")).changed();
                changed |= ui.checkbox(coins, "Three coins (off = yarrow)").changed();
                for (i, label) in ["Oracle", "Mutation", "Passage"].iter().enumerate() {
                    changed |= ui.selectable_value(mode, i as u8, *label).changed();
                }
            }
            PatchModule::BbKamea {
                order,
                scan,
                columns,
                offset,
                morph,
                gain,
            } => {
                changed |= ui
                    .add(egui::Slider::new(order, 3..=9).text("Order"))
                    .changed();
                changed |= ui.checkbox(columns, "Columns").changed();
                for (v, label) in [
                    (scan, "Scan"),
                    (offset, "Partial shift"),
                    (morph, "Morph (unpatched)"),
                    (gain, "Gain"),
                ] {
                    changed |=
                        Self::parameter_slider(ui, egui::Slider::new(v, 0.0..=1.0).text(label))
                            .changed();
                }
            }
            PatchModule::BbNamagiri {
                params,
                source,
                rate_hz,
            } => {
                ui.horizontal_wrapped(|ui| {
                    changed |= Self::parameter_slider(ui, egui::Slider::new(&mut params.radius, 0.0..=0.97).text("Radius |q|"))
                        .changed();
                    changed |= Self::parameter_slider(ui, egui::Slider::new(&mut params.angle_turns, 0.0..=1.0)
                                .text("Angle (turns)"),
                        )
                        .changed();
                    changed |= ui
                        .add(
                            egui::DragValue::new(&mut params.depth)
                                .range(1..=32)
                                .prefix("Depth "),
                        )
                        .changed();
                });
                ui.horizontal_wrapped(|ui| {
                    changed |= ui
                        .add(
                            egui::DragValue::new(&mut params.root_midi)
                                .range(0..=127)
                                .prefix("Root MIDI "),
                        )
                        .changed();
                    changed |= ui
                        .add(
                            egui::DragValue::new(&mut params.span_semi)
                                .range(1..=96)
                                .prefix("Span st "),
                        )
                        .changed();
                    changed |= Self::parameter_slider(ui, egui::Slider::new(&mut params.thresh, 0.0..=1.0).text("Thresh"))
                        .changed();
                    changed |= Self::clock_controls(ui, source, rate_hz);
                });
            }
            PatchModule::BbLookup {
                family,
                shape,
                phase,
                seed,
                jump_bit,
            } => {
                ui.horizontal_wrapped(|ui| {
                    egui::ComboBox::from_id_salt("lkup_fam")
                        .selected_text(family.label())
                        .show_ui(ui, |ui| {
                            for f in LookupFamily::ALL {
                                changed |= ui.selectable_value(family, f, f.label()).changed();
                            }
                        });
                    changed |= Self::parameter_slider(ui, egui::Slider::new(shape, 0.0..=63.99).text("Shape"))
                        .changed();
                    changed |= Self::parameter_slider(ui, egui::Slider::new(phase, -1.0..=1.0).text("Phase diffuse"))
                        .changed();
                    changed |= ui.add(egui::DragValue::new(seed).prefix("Seed ")).changed();
                    if *jump_bit != 0 && ui.button("Use Jump bit 0").clicked() {
                        *jump_bit = 0;
                        changed = true;
                    }
                });
            }
            PatchModule::BbLookup2 {
                family,
                shape,
                b_word,
            } => {
                ui.horizontal_wrapped(|ui| {
                    for (f, name) in [
                        (Lookup2Family::Logic, "Logic"),
                        (Lookup2Family::Arithmetic, "Arithmetic"),
                        (Lookup2Family::Fold, "2D Fold"),
                        (Lookup2Family::Walsh, "Walsh(A^B)"),
                    ] {
                        changed |= ui.selectable_value(family, f, name).changed();
                    }
                    changed |= Self::parameter_slider(ui, egui::Slider::new(shape, 0.0..=63.99).text("Shape"))
                        .changed();
                    changed |= ui
                        .add(egui::DragValue::new(b_word).prefix("B Word "))
                        .changed();
                });
            }
            PatchModule::BbRegister {
                seed,
                source,
                rate_hz,
            } => {
                ui.horizontal_wrapped(|ui| {
                    changed |= ui.add(egui::DragValue::new(seed).prefix("Seed ")).changed();
                    changed |= Self::clock_controls(ui, source, rate_hz);
                });
            }
            PatchModule::BbConverter { params } => {
                ui.horizontal_wrapped(|ui| {
                    changed |= ui.checkbox(&mut params.range_10v, "±10V Range").changed();
                    changed |= ui
                        .checkbox(&mut params.clocked_adc, "Clocked S&H")
                        .changed();
                    changed |= Self::parameter_slider(ui, egui::Slider::new(&mut params.adc_gain, -4.0..=4.0).text("ADC Gain"))
                        .changed();
                    changed |= Self::parameter_slider(ui, egui::Slider::new(&mut params.dac_gain, -4.0..=4.0).text("DAC Gain"))
                        .changed();
                });
            }
            PatchModule::BbAdapter {
                params,
                source,
                rate_hz,
            } => {
                ui.horizontal_wrapped(|ui| {
                    for (label, target) in [
                        ("In", &mut params.input_fmt),
                        ("Out", &mut params.output_fmt),
                    ] {
                        egui::ComboBox::from_id_salt(("adapt_fmt", label))
                            .selected_text(format!("{label}: {target:?}"))
                            .show_ui(ui, |ui| {
                                for fmt in [
                                    ByteFormat::OffsetRaw,
                                    ByteFormat::SignedLinear,
                                    ByteFormat::CzEncoded,
                                    ByteFormat::YmEncoded,
                                ] {
                                    changed |= ui
                                        .selectable_value(target, fmt, format!("{fmt:?}"))
                                        .changed();
                                }
                            });
                    }
                    changed |= ui
                        .add(egui::DragValue::new(&mut params.keep_mask).prefix("KEEP "))
                        .changed();
                    changed |= ui
                        .add(egui::DragValue::new(&mut params.xor_mask).prefix("XOR "))
                        .changed();
                    changed |= Self::clock_controls(ui, source, rate_hz);
                });
            }
            PatchModule::BbSwitch {
                mode,
                sel_bit,
                b_word,
                c_word,
            } => {
                ui.horizontal_wrapped(|ui| {
                    for m in [SwitchMode::Select, SwitchMode::Bits, SwitchMode::Mix] {
                        changed |= ui.selectable_value(mode, m, format!("{m:?}")).changed();
                    }
                    changed |= ui
                        .add(egui::DragValue::new(sel_bit).range(0..=7).prefix("Bit "))
                        .changed();
                    changed |= ui.add(egui::DragValue::new(b_word).prefix("B ")).changed();
                    changed |= ui.add(egui::DragValue::new(c_word).prefix("C ")).changed();
                });
            }
            PatchModule::BbCounter {
                mode,
                inc,
                modulus,
                seed,
                source,
                rate_hz,
            } => {
                ui.horizontal_wrapped(|ui| {
                    for m in [
                        CounterRunMode::Loop,
                        CounterRunMode::OneShot,
                        CounterRunMode::Pendulum,
                    ] {
                        changed |= ui.selectable_value(mode, m, format!("{m:?}")).changed();
                    }
                    changed |= ui
                        .add(egui::DragValue::new(inc).range(1..=255).prefix("Inc "))
                        .changed();
                    changed |= ui
                        .add(egui::DragValue::new(modulus).range(2..=256).prefix("Mod "))
                        .changed();
                    changed |= ui.add(egui::DragValue::new(seed).prefix("Seed ")).changed();
                    changed |= Self::clock_controls(ui, source, rate_hz);
                });
            }
            PatchModule::BbCounter2 {
                n,
                d,
                seed,
                source,
                rate_hz,
            } => {
                ui.horizontal_wrapped(|ui| {
                    changed |= ui
                        .add(egui::DragValue::new(n).range(1..=16).prefix("N "))
                        .changed();
                    changed |= ui
                        .add(egui::DragValue::new(d).range(1..=64).prefix("D "))
                        .changed();
                    changed |= ui.add(egui::DragValue::new(seed).prefix("Seed ")).changed();
                    changed |= Self::clock_controls(ui, source, rate_hz);
                });
            }
            PatchModule::BbPipeline {
                delay,
                spread,
                loop_on,
                source,
                rate_hz,
            } => {
                ui.horizontal_wrapped(|ui| {
                    changed |= ui
                        .add(egui::DragValue::new(delay).range(1..=64).prefix("Delay "))
                        .changed();
                    changed |= ui
                        .add(egui::DragValue::new(spread).range(0..=8).prefix("Spread "))
                        .changed();
                    changed |= ui.checkbox(loop_on, "Loop").changed();
                    changed |= Self::clock_controls(ui, source, rate_hz);
                });
            }
            PatchModule::BbFan {
                length,
                count_down,
                seed,
                hold_unselected,
                glitch,
                source,
                rate_hz,
            } => {
                ui.horizontal_wrapped(|ui| {
                    changed |= ui
                        .add(egui::DragValue::new(length).range(1..=32).prefix("Len "))
                        .changed();
                    changed |= ui.checkbox(count_down, "Down").changed();
                    changed |= ui.checkbox(hold_unselected, "Hold").changed();
                    changed |= ui.checkbox(glitch, "32:1 Glitch").changed();
                    changed |= ui
                        .add(egui::DragValue::new(seed).range(0..=31).prefix("Seed "))
                        .changed();
                    changed |= Self::clock_controls(ui, source, rate_hz);
                });
            }
            PatchModule::BbLattice {
                steps,
                jump_mode,
                dir_h_down,
                dir_v_down,
                slew_a_s,
                slew_b_s,
                seed,
                source,
                rate_hz,
            } => {
                ui.horizontal_wrapped(|ui| {
                    changed |= ui
                        .selectable_value(jump_mode, LatticeJumpMode::Follow, "Follow Jump")
                        .changed();
                    changed |= ui
                        .selectable_value(jump_mode, LatticeJumpMode::Load, "Load Jump")
                        .changed();
                    changed |= ui.checkbox(dir_h_down, "H Down").changed();
                    changed |= ui.checkbox(dir_v_down, "V Down").changed();
                    changed |= ui
                        .add(
                            egui::DragValue::new(slew_a_s)
                                .range(0.001..=0.5)
                                .speed(0.002)
                                .prefix("SlewA "),
                        )
                        .changed();
                    changed |= ui
                        .add(
                            egui::DragValue::new(slew_b_s)
                                .range(0.001..=0.5)
                                .speed(0.002)
                                .prefix("SlewB "),
                        )
                        .changed();
                    changed |= ui.add(egui::DragValue::new(seed).prefix("Seed ")).changed();
                    changed |= Self::clock_controls(ui, source, rate_hz);
                });
                ui.horizontal_wrapped(|ui| {
                    for (idx, val) in steps.iter_mut().enumerate() {
                        changed |= ui
                            .add(
                                egui::DragValue::new(val)
                                    .range(-2.0..=2.0)
                                    .speed(0.02)
                                    .prefix(format!("S{:X}:", idx)),
                            )
                            .changed();
                    }
                });
            }
            PatchModule::BbParallelSum {
                mask,
                xnor_sense,
                threshold_v,
                weights,
                hot,
                seed,
                source,
                rate_hz,
            } => {
                ui.horizontal_wrapped(|ui| {
                    changed |= ui.add(egui::DragValue::new(mask).prefix("Mask ")).changed();
                    changed |= ui.checkbox(xnor_sense, "XNOR").changed();
                    changed |= ui.checkbox(hot, "HOT (6V)").changed();
                    changed |= ui
                        .add(
                            egui::DragValue::new(threshold_v)
                                .range(-5.0..=5.0)
                                .speed(0.05)
                                .prefix("Thr "),
                        )
                        .changed();
                    changed |= ui.add(egui::DragValue::new(seed).prefix("Seed ")).changed();
                    changed |= Self::clock_controls(ui, source, rate_hz);
                });
                ui.horizontal_wrapped(|ui| {
                    for (k, w) in weights.iter_mut().enumerate() {
                        changed |= ui
                            .add(
                                egui::DragValue::new(w)
                                    .range(-1.0..=1.0)
                                    .speed(0.02)
                                    .prefix(format!("W{k}:")),
                            )
                            .changed();
                    }
                });
            }
            PatchModule::BbWheel {
                loop_length,
                offset,
                stride,
                seed,
                source,
                rate_hz,
            } => {
                ui.horizontal_wrapped(|ui| {
                    changed |= ui
                        .add(
                            egui::DragValue::new(loop_length)
                                .range(0..=24)
                                .prefix("Loop (0=Off) "),
                        )
                        .changed();
                    changed |= ui
                        .add(egui::DragValue::new(offset).range(0..=23).prefix("Offset "))
                        .changed();
                    changed |= ui
                        .add(egui::DragValue::new(stride).range(1..=3).prefix("Stride "))
                        .changed();
                    changed |= ui.add(egui::DragValue::new(seed).prefix("Seed ")).changed();
                    changed |= Self::clock_controls(ui, source, rate_hz);
                });
            }
            PatchModule::BbRoulette {
                f_max_hz,
                filter_kohm,
                cap_scale,
            } => {
                ui.horizontal_wrapped(|ui| {
                    changed |= Self::parameter_slider(ui, egui::Slider::new(f_max_hz, 1.0..=20_000.0)
                                .logarithmic(true)
                                .text("Range Hz"),
                        )
                        .changed();
                    changed |= Self::parameter_slider(ui, egui::Slider::new(filter_kohm, 0.0..=100.0).text("Filter kΩ"))
                        .changed();
                    for (lbl, sc) in [("×0.1", 0.1), ("×1", 1.0), ("×10", 10.0)] {
                        if ui
                            .selectable_label((*cap_scale - sc).abs() < 0.01, lbl)
                            .clicked()
                        {
                            *cap_scale = sc;
                            changed = true;
                        }
                    }
                });
            }
            PatchModule::K2000Vast {
                preset,
                mono,
                portamento_keys_s,
                gain,
            } => {
                ui.horizontal_wrapped(|ui| {
                    egui::ComboBox::from_id_salt("k2000_preset")
                        .selected_text(format!("{preset:?}"))
                        .show_ui(ui, |ui| {
                            for p in K2000Preset::ALL {
                                changed |=
                                    ui.selectable_value(preset, p, format!("{p:?}")).changed();
                            }
                        });
                    changed |= ui.checkbox(mono, "Mono").changed();
                    if *mono {
                        changed |= Self::parameter_slider(ui, egui::Slider::new(portamento_keys_s, 1.0..=3000.0)
                                    .logarithmic(true)
                                    .text("Porta keys/s"),
                            )
                            .changed();
                    }
                    changed |= Self::parameter_slider(ui, egui::Slider::new(gain, 0.0..=2.0).text("Gain"))
                        .changed();
                });
            }
            PatchModule::Es5505Chip {
                bank,
                clock_scale,
                cutoff,
                loop_on,
                gain,
            } => {
                ui.horizontal_wrapped(|ui| {
                    changed |= ui
                        .add(egui::DragValue::new(bank).range(0..=3).prefix("Bank "))
                        .changed();
                    changed |= Self::parameter_slider(ui, egui::Slider::new(clock_scale, 0.25..=2.0).text("Chip Clock"))
                        .changed();
                    changed |= Self::parameter_slider(ui, egui::Slider::new(cutoff, 0.02..=1.0).text("K1/K2 Cutoff"))
                        .changed();
                    changed |= ui.checkbox(loop_on, "Loop").changed();
                    changed |= Self::parameter_slider(ui, egui::Slider::new(gain, 0.0..=3.0).text("Gain"))
                        .changed();
                });
            }
            PatchModule::PvxVoice {
                wave_mix,
                cutoff,
                resonance,
                drive,
                bandpass,
                decay,
            } => {
                ui.horizontal_wrapped(|ui| {
                    changed |= Self::parameter_slider(ui, egui::Slider::new(wave_mix, 0.0..=1.0).text("Wave"))
                        .changed();
                    changed |= Self::parameter_slider(ui, egui::Slider::new(cutoff, 0.0..=1.0).text("Cutoff"))
                        .changed();
                    changed |= Self::parameter_slider(ui, egui::Slider::new(resonance, 0.0..=1.0).text("Reso"))
                        .changed();
                    changed |= Self::parameter_slider(ui, egui::Slider::new(drive, 0.0..=1.0).text("Drive"))
                        .changed();
                    changed |= ui.checkbox(bandpass, "Bandpass").changed();
                    changed |= Self::parameter_slider(ui, egui::Slider::new(decay, 0.02..=1.0).text("Decay"))
                        .changed();
                });
            }
            PatchModule::GenesisPcmDac { mode } => {
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .selectable_label(matches!(mode, PcmMode::Bypass), "Bypass")
                        .clicked()
                    {
                        *mode = PcmMode::Bypass;
                        changed = true;
                    }
                    if ui
                        .selectable_label(matches!(mode, PcmMode::Linear9), "Linear 9-bit")
                        .clicked()
                    {
                        *mode = PcmMode::Linear9;
                        changed = true;
                    }
                    if ui
                        .selectable_label(matches!(mode, PcmMode::Ladder9), "NMOS Ladder 9-bit")
                        .clicked()
                    {
                        *mode = PcmMode::Ladder9;
                        changed = true;
                    }
                    if ui
                        .selectable_label(matches!(mode, PcmMode::Pcm8 { .. }), "8-bit Driver PCM")
                        .clicked()
                    {
                        *mode = PcmMode::Pcm8 {
                            rate_hz: 13_300.0,
                            jitter: 0.18,
                            ladder: true,
                            prefilter: true,
                        };
                        changed = true;
                    }
                    if let PcmMode::Pcm8 {
                        rate_hz,
                        jitter,
                        ladder,
                        prefilter,
                    } = mode
                    {
                        changed |= Self::parameter_slider(ui, egui::Slider::new(rate_hz, 2000.0..=32000.0).text("Hz"))
                            .changed();
                        changed |= Self::parameter_slider(ui, egui::Slider::new(jitter, 0.0..=1.0).text("Jitter"))
                            .changed();
                        changed |= ui.checkbox(ladder, "Ladder").changed();
                        changed |= ui.checkbox(prefilter, "Prefilter").changed();
                    }
                });
            }
            PatchModule::GenesisBoard { model } => {
                ui.horizontal_wrapped(|ui| {
                    for (m, lbl) in [
                        (BoardModel::Raw, "Raw Bypass"),
                        (BoardModel::Model1Va2, "Model 1 VA2 (High-Gain)"),
                        (BoardModel::Model1Va6, "Model 1 VA6"),
                        (BoardModel::Model2Va1, "Model 2 VA1"),
                    ] {
                        changed |= ui.selectable_value(model, m, lbl).changed();
                    }
                });
            }
            PatchModule::CrtSpeaker { model } => {
                ui.horizontal_wrapped(|ui| {
                    for (m, lbl) in [
                        (CrtModel::Off, "Off (Bypass)"),
                        (CrtModel::Bedroom13Inch, "13\" TV · L+R to mono (1996)"),
                        (CrtModel::Trinitron20Inch, "20\" Stereo CRT · 22% crossfeed"),
                    ] {
                        changed |= ui.selectable_value(model, m, lbl).changed();
                    }
                });
            }
            PatchModule::DacStage {
                profile,
                clock_hold,
                drive,
            } => {
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .selectable_label(matches!(profile, ConverterProfile::Bypass), "Bypass")
                        .clicked()
                    {
                        *profile = ConverterProfile::Bypass;
                        changed = true;
                    }
                    if ui
                        .selectable_label(
                            matches!(profile, ConverterProfile::Ym3012Fp),
                            "YM3012 10.3 FP",
                        )
                        .clicked()
                    {
                        *profile = ConverterProfile::Ym3012Fp;
                        changed = true;
                    }
                    if ui
                        .selectable_label(
                            matches!(
                                profile,
                                ConverterProfile::CzProvisional {
                                    range: CzRange::Instantaneous,
                                    ..
                                }
                            ),
                            "CZ Instant",
                        )
                        .clicked()
                    {
                        *profile = ConverterProfile::CzProvisional {
                            range: CzRange::Instantaneous,
                            track: 0.2,
                        };
                        changed = true;
                    }
                    if ui
                        .selectable_label(
                            matches!(
                                profile,
                                ConverterProfile::CzProvisional {
                                    range: CzRange::Syllabic,
                                    ..
                                }
                            ),
                            "CZ Syllabic",
                        )
                        .clicked()
                    {
                        *profile = ConverterProfile::CzProvisional {
                            range: CzRange::Syllabic,
                            track: 0.25,
                        };
                        changed = true;
                    }
                    if ui
                        .selectable_label(
                            matches!(profile, ConverterProfile::LinearSigned { .. }),
                            "Linear Bits",
                        )
                        .clicked()
                    {
                        *profile = ConverterProfile::LinearSigned { bits: 12 };
                        changed = true;
                    }
                    if let ConverterProfile::LinearSigned { bits } = profile {
                        changed |= ui
                            .add(egui::DragValue::new(bits).range(4..=16).prefix("Bits "))
                            .changed();
                    }
                    changed |= Self::parameter_slider(ui, egui::Slider::new(clock_hold, 0.0..=1.0).text("Clock Hold"))
                        .changed();
                    changed |= Self::parameter_slider(ui, egui::Slider::new(drive, 0.2..=4.0).text("Drive"))
                        .changed();
                });
            }
            PatchModule::OtisCapture {
                slot,
                beats,
                source,
                gain,
                arm_latch,
            } => {
                ui.horizontal_wrapped(|ui| {
                    let mut one_based = *slot + 1;
                    if ui
                        .add(
                            egui::DragValue::new(&mut one_based)
                                .range(1..=8)
                                .prefix("Kit Slot "),
                        )
                        .changed()
                    {
                        *slot = one_based - 1;
                        changed = true;
                    }
                    for &b in &[0.5_f32, 1.0, 2.0, 4.0, 8.0, 16.0] {
                        if ui
                            .selectable_label((*beats - b).abs() < 0.01, format!("{b}b"))
                            .clicked()
                        {
                            *beats = b;
                            changed = true;
                        }
                    }
                    for (src_m, lbl) in [
                        (OtisCaptureSource::ExternalIn, "In"),
                        (OtisCaptureSource::KitOut, "Kit"),
                        (OtisCaptureSource::InPlusKit, "In + Kit"),
                    ] {
                        changed |= ui.selectable_value(source, src_m, lbl).changed();
                    }
                    changed |= Self::parameter_slider(ui, egui::Slider::new(gain, 0.0..=2.0).text("Gain"))
                        .changed();
                    ui.add_enabled(false, egui::Button::new("Arm Loop Capture (not connected)"));
                    let _ = arm_latch;
                    if telemetry.otis_capture_recording {
                        ui.monospace(format!(
                            "REC Slot {} · {:.0}%",
                            telemetry.otis_capture_slot + 1,
                            telemetry.otis_capture_progress * 100.0
                        ));
                    }
                });
            }
            PatchModule::BesselMembrane { base_hz, params } => {
                changed |= Self::parameter_slider(ui, egui::Slider::new(base_hz, 22.0..=1800.0)
                    .logarithmic(true).clamping(egui::SliderClamping::Edits).text("Base Hz")).changed();
                let mut stored = StoredMembrane::from(*params);
                let mut unused_depth = 0.0;
                if draw_membrane_editor(ui, &mut stored, &mut unused_depth, false) {
                    *params = stored.into();
                    changed = true;
                }
            }
            PatchModule::Cathedral { params } => {
                changed |= crate::cartridge_ui::editor(ui, params, telemetry.node_bus_words[ni], &mut voicings);
            }
            PatchModule::Waveset { params } => {
                changed |= crate::transform_ui::waveset(ui, params);
            }
            PatchModule::Tau { params } => {
                changed |= crate::transform_ui::tau(ui, params);
            }
            PatchModule::Aggregate { params } => {
                let levels = telemetry.aggregate_levels.iter().flatten()
                    .find(|(id, _)| *id == def.id).map(|(_, levels)| levels);
                changed |= crate::aggregate_ui::editor(ui, params, levels);
            }
            PatchModule::DisorderResonator { base_hz, params } => {
                let energy = telemetry.disorder_snapshots.iter().flatten()
                    .find(|snapshot| snapshot.node_id == def.id).map(|snapshot| &snapshot.energy);
                changed |= crate::disorder_ui::editor(ui, base_hz, params, energy);
            }
            PatchModule::Plugin => self.plugins.inspector(ui, def.id),
            PatchModule::Parametron { params } => changed |= crate::parametron_ui::editor(ui, params, Self::parameter_slider),
            PatchModule::Gendyn { params } => {
                ui.small("Unpatched gate drones. Hold freezes the shape. Reset restarts the seeded walk.");
                ui.small("ByteBus low nibble steers amplitude, high nibble steers time. Laws switch at 50% depth.");
                let spec = leviathan_dsp::MachineKind::Gendyn.spec();
                for (i, (value, knob)) in params.iter_mut().zip(spec.params).enumerate() {
                    let mut slider = egui::Slider::new(value, 0.0..=1.0).text(knob.name);
                    if matches!(i, 3 | 4) {
                        slider = slider.custom_formatter(|v, _| {
                            ["Uniform", "Triangle", "Sparse", "Binary"][((v * 4.0) as usize).min(3)].to_owned()
                        });
                    }
                    changed |= Self::parameter_slider(ui, slider).changed();
                }
            }
            PatchModule::CodaVowel { params } => {
                changed |= crate::coda_vowel_ui::editor(ui, params);
            }
            PatchModule::BeaterImpulse { base_hz, params } => {
                changed |= Self::parameter_slider(ui, egui::Slider::new(base_hz, 24.0..=3200.0)
                    .logarithmic(true).clamping(egui::SliderClamping::Edits).text("Base Hz")).changed();
                let mut stored = StoredBeater::from(*params);
                let mut unused_depth = 0.0;
                if draw_beater_editor(ui, &mut stored, &mut unused_depth, false) {
                    *params = stored.into();
                    changed = true;
                }
            }
            PatchModule::Cz5000 { tone_a, tone_b, perf } => {
                changed |= crate::cz5000_ui::performance_editor(ui, perf);
                ui.push_id("cz5000-tone-a", |ui| {
                    ui.collapsing("Tone A · full envelope program", |ui| {
                        changed |= crate::cz5000_ui::tone_editor(ui, tone_a);
                    });
                });
                ui.push_id("cz5000-tone-b", |ui| {
                    ui.collapsing("Tone B · full envelope program", |ui| {
                        changed |= crate::cz5000_ui::tone_editor(ui, tone_b);
                    });
                });
            }
            PatchModule::Mn3209Chorus { params } => {
                changed |= crate::cz5000_ui::chorus_editor(ui, params);
            }
            module @ (PatchModule::Esq1Osc { .. }
            | PatchModule::Esq1Filter { .. }
            | PatchModule::Esq1Envelope { .. }
            | PatchModule::Esq1Dca { .. }
            | PatchModule::Esq1Lfo { .. }) => {
                changed |= crate::esq1_ui::component_editor(ui, module);
            }
            module @ (PatchModule::IonFilter { .. }
            | PatchModule::IonOsc { .. }
            | PatchModule::IonDrive { .. }
            | PatchModule::IonEnvelope { .. }
            | PatchModule::IonLfo { .. }) => {
                changed |= crate::ion_patch_ui::editor(ui, def.id, module);
            }
            PatchModule::Esq1Voice { patch, wave_scan_mode, bytebus_modes, performance } => {
                changed |= ui.checkbox(wave_scan_mode, "Sync / Wave input scans OSC1 waves").changed();
                changed |= ui.checkbox(bytebus_modes, "ByteBus B6 controls Sync; B7 controls AM").changed();
                ui.small("With wave scan off, the input offsets OSC2 pitch. ByteBus always feeds the XCtrl modulation source.");
                changed |= crate::esq1_ui::performance_editor(ui, performance);
                changed |= crate::esq1_ui::patch_editor(ui, patch);
            }
            PatchModule::DroidGraph { params } => {
                ui.horizontal_wrapped(|ui| {
                    egui::ComboBox::from_id_salt(("droid_source", def.id))
                        .selected_text(params.source.label())
                        .show_ui(ui, |ui| {
                            for source in droid_graph::Source::ALL {
                                changed |= ui.selectable_value(&mut params.source, source, source.label()).changed();
                            }
                        });
                    egui::ComboBox::from_id_salt(("droid_shaper", def.id))
                        .selected_text(format!("Shaper: {}", params.shaper.label()))
                        .show_ui(ui, |ui| {
                            for shaper in droid_graph::Shaper::ALL {
                                changed |= ui.selectable_value(&mut params.shaper, shaper, shaper.label()).changed();
                            }
                        });
                    egui::ComboBox::from_id_salt(("droid_filter", def.id))
                        .selected_text(format!("Filter: {}", params.filter.label()))
                        .show_ui(ui, |ui| {
                            for filter in droid_graph::Filter::ALL {
                                changed |= ui.selectable_value(&mut params.filter, filter, filter.label()).changed();
                            }
                        });
                });
                let xyzw_help = match params.source {
                    droid_graph::Source::Resonator => [
                        "Resonator excitation strength and filter cutoff. Filter bypass retains 12 Hz DC removal.",
                        "Shaper drive: sine fold amount, ring depth, or saturation.",
                        "Coupling between resonators; also sets the ring shaper's modulation ratio.",
                        "Resonator decay (higher holds longer) and filter resonance.",
                    ],
                    droid_graph::Source::CoupledPhase => [
                        "Phase interaction strength and filter cutoff. Filter bypass retains 12 Hz DC removal.",
                        "Shaper drive: sine fold amount, ring depth, or saturation.",
                        "Secondary oscillator ratio; also sets the ring shaper's modulation ratio.",
                        "Phase modulation depth and filter resonance.",
                    ],
                    droid_graph::Source::Neural => [
                        "Spectrum coordinate X and filter cutoff. Filter bypass retains 12 Hz DC removal.",
                        "Spectrum coordinate Y and shaper drive.",
                        "Spectrum coordinate Z and the ring shaper's modulation ratio.",
                        "Spectrum coordinate W and filter resonance.",
                    ],
                    droid_graph::Source::Recurrent => [
                        "Recurrent input X and filter cutoff. Filter bypass retains 12 Hz DC removal.",
                        "Recurrent input Y and shaper drive.",
                        "Recurrent input Z and the ring shaper's modulation ratio.",
                        "Recurrent input W and filter resonance.",
                    ],
                    droid_graph::Source::Granular => [
                        "Lookback: newest complete grain at zero, oldest at one. Also filter cutoff.",
                        "Grain duration: 12–180 ms with a squared mapping, shortened to fit history. Also shaper drive.",
                        "Grain pitch offset: -12 to +12 semitones around the played note (C4 is original speed); playback is bounded to 1/8–4×. Also ring-modulator ratio.",
                        "Up to ±18% lookback jitter and two overlapping sine-squared grains; higher means more overlap. Also filter resonance.",
                    ],
                    droid_graph::Source::Imprint => [
                        "Lookback: newest complete 128-sample analysis window at zero, oldest at one. Also filter cutoff.",
                        "Eight-harmonic tilt: exponent -0.75 to +0.75. Also shaper drive.",
                        "Imprint phase offset: -45 to +45 degrees. Also ring-modulator ratio.",
                        "Spectrum persistence: each 256-sample ramp moves 100% to 10% toward the new analysis. Also filter resonance.",
                    ],
                };
                for ((value, label), help) in params.xyzw.iter_mut().zip(["X", "Y", "Z", "W"]).zip(xyzw_help) {
                    changed |= Self::parameter_slider(ui, egui::Slider::new(value, 0.0..=1.0)
                        .clamping(egui::SliderClamping::Edits).text(label))
                        .on_hover_text(help).changed();
                }
                if matches!(params.source, droid_graph::Source::Neural | droid_graph::Source::Recurrent) {
                    changed |= Self::parameter_slider(ui, egui::Slider::new(&mut params.neural_mix, 0.0..=1.0)
                        .clamping(egui::SliderClamping::Edits).text("Neural mix")).changed();
                }
                if params.source == droid_graph::Source::Recurrent {
                    changed |= Self::parameter_slider(ui, egui::Slider::new(&mut params.depth, 0.0..=1.0)
                        .clamping(egui::SliderClamping::Edits).text("Recurrent depth")).changed();
                }
                if matches!(params.source, droid_graph::Source::Granular | droid_graph::Source::Imprint) {
                    egui::ComboBox::from_id_salt(("droid_read_bank", def.id))
                        .selected_text(format!("Read bank {}", params.memory_bank + 1))
                        .show_ui(ui, |ui| {
                            for bank in 0..leviathan_dsp::droid_memory_bank::BANKS as u8 {
                                changed |= ui.selectable_value(&mut params.memory_bank, bank, format!("Bank {}", bank + 1)).changed();
                            }
                        });
                    if params.source == droid_graph::Source::Granular {
                        changed |= ui.checkbox(&mut params.reverse, "Reverse grains").changed();
                    }
                    ui.small("Capture a source in Droid memory first. Empty banks are silent; live audio lasts for this session.");
                }
                changed |= Self::parameter_slider(ui, egui::Slider::new(&mut params.level, 0.0..=1.0)
                    .clamping(egui::SliderClamping::Edits).text("Level")).changed();
                changed |= Self::parameter_slider(ui, egui::Slider::new(&mut params.attack, 0.001..=0.301)
                    .logarithmic(true).clamping(egui::SliderClamping::Edits).text("Attack (s)")).changed();
                changed |= Self::parameter_slider(ui, egui::Slider::new(&mut params.release, 0.005..=2.005)
                    .logarithmic(true).clamping(egui::SliderClamping::Edits).text("Release (s)")).changed();
            }
            PatchModule::DualAvOsc { params } => {
                let time = ui.input(|i| i.time);
                if draw_dual_av_osc_editor(ui, params, telemetry.node_bus_words[ni], time) {
                    changed = true;
                }
            }
            PatchModule::MurzinAns { params } => {
                let time = ui.input(|i| i.time);
                if draw_ans_editor(ui, def.id, params, telemetry.node_bus_words[ni], time) {
                    changed = true;
                }
            }
            PatchModule::K2600Kb3 {
                drawbars,
                percussion,
                percussion_high,
                percussion_fast,
                keyclick,
                gain,
            } => {
                if draw_kb3_editor(
                    ui,
                    drawbars,
                    percussion,
                    percussion_high,
                    percussion_fast,
                    keyclick,
                    gain,
                ) {
                    changed = true;
                }
            }
            PatchModule::AquiferSwarm { params } => {
                let time = ui.input(|i| i.time);
                if draw_aquifer_swarm_editor(
                    ui,
                    params,
                    telemetry.swarm_snapshot,
                    telemetry.node_bus_words[ni],
                    time,
                ) {
                    changed = true;
                }
            }
            PatchModule::Delay { params } => {
                changed |= Self::draw_delay_editor(ui, params, bpm);
            }
            PatchModule::PickupLooper {
                feedback,
                beats,
                gain,
            } => {
                changed |= Self::parameter_slider(
                    ui,
                    egui::Slider::new(feedback, 0.0..=1.0)
                        .clamping(egui::SliderClamping::Edits)
                        .text("Overdub feedback"),
                )
                .changed();
                changed |= Self::parameter_slider(
                    ui,
                    egui::Slider::new(beats, 1.0..=16.0)
                        .step_by(0.5)
                        .clamping(egui::SliderClamping::Edits)
                        .text("Loop length (beats)"),
                )
                .changed();
                changed |= Self::parameter_slider(
                    ui,
                    egui::Slider::new(gain, 0.0..=2.0)
                        .clamping(egui::SliderClamping::Edits)
                        .text("Output gain"),
                )
                .changed();
            }
        }

        if changed {
            let mut next = self.graph;
            next.nodes[ni] = def;
            next.voicings = voicings;
            if next.compile() {
                self.graph = next;
                actions.graph_changed = true;
            } else {
                self.status_msg = format!("Invalid edit: {:?}", next.compile_error);
            }
        }
    }

    fn draw_delay_editor(ui: &mut egui::Ui, params: &mut DelayParams, bpm: f64) -> bool {
        const DIVISIONS: [(&str, f32); 14] = [
            ("1/32", 0.125),
            ("1/16T", 1.0 / 6.0),
            ("1/16", 0.25),
            ("1/16D", 0.375),
            ("1/8T", 1.0 / 3.0),
            ("1/8", 0.5),
            ("1/8D", 0.75),
            ("1/4T", 2.0 / 3.0),
            ("1/4", 1.0),
            ("1/4D", 1.5),
            ("1/2T", 4.0 / 3.0),
            ("1/2", 2.0),
            ("1/2D", 3.0),
            ("1 bar", 4.0),
        ];
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            changed |= ui.selectable_value(&mut params.time_mode, DelayTimeMode::Beats, "Beats").changed();
            changed |= ui.selectable_value(&mut params.time_mode, DelayTimeMode::Ms, "Milliseconds").changed();
        });
        match params.time_mode {
            DelayTimeMode::Beats => {
                let division = DIVISIONS.iter().find(|(_, beats)| *beats == params.beats);
                ui.horizontal_wrapped(|ui| {
                    egui::ComboBox::from_id_salt("delay_division")
                        .selected_text(division.map_or("Custom", |(label, _)| *label))
                        .show_ui(ui, |ui| {
                            for (label, beats) in DIVISIONS {
                                changed |= ui.selectable_value(&mut params.beats, beats, label).changed();
                            }
                        });
                    changed |= ui.add(egui::DragValue::new(&mut params.beats)
                        .range(MIN_DELAY_BEATS..=16.0)
                        .speed(0.005)
                        .max_decimals(7)
                        .suffix(" beats"))
                        .on_hover_text("Custom time in quarter-note beats")
                        .changed();
                });
            }
            DelayTimeMode::Ms => {
                changed |= Self::parameter_slider(ui, egui::Slider::new(&mut params.ms, 1.0..=4000.0)
                    .text("Time (ms)").logarithmic(true)).changed();
            }
        }
        let seconds = params.requested_seconds(bpm);
        ui.monospace(format!("{:.2} ms", 1000.0 * seconds.min(MAX_DELAY_SECONDS)));
        if seconds > MAX_DELAY_SECONDS {
            ui.small("Clamped to 4 seconds.");
        }
        for (value, range, label, logarithmic) in [
            (&mut params.feedback, 0.0..=0.98, "Feedback", false),
            (&mut params.tone, 0.0..=1.0, "Tone", false),
            (&mut params.low_cut_hz, 20.0..=2000.0, "Low cut (Hz)", true),
            (&mut params.mix, 0.0..=1.0, "Mix", false),
        ] {
            changed |= Self::parameter_slider(ui, egui::Slider::new(value, range)
                .text(label).logarithmic(logarithmic)).changed();
        }
        changed | ui.checkbox(&mut params.ping_pong, "Ping-pong").changed()
    }

    // Reserve a whole control before laying out its nested horizontal slider.
    // Without this, Slider discovers its label/value width after the wrapping
    // row has placed it and can force the entire split panel to grow.
    fn parameter_slider(ui: &mut egui::Ui, slider: egui::Slider<'_>) -> egui::Response {
        let width = ui.max_rect().width().min(280.0).max(1.0);
        ui.allocate_ui_with_layout(
            egui::vec2(width, ui.spacing().interact_size.y),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.spacing_mut().slider_width = (width - 175.0).clamp(40.0, 105.0);
                ui.add(slider)
            },
        ).inner
    }

    fn clock_controls(ui: &mut egui::Ui, source: &mut ClockSource, rate_hz: &mut f32) -> bool {
        let mut ch = false;
        egui::ComboBox::from_id_salt("bb_clk_src")
            .selected_text(format!("{source:?}"))
            .show_ui(ui, |ui| {
                for s in [
                    ClockSource::Auto,
                    ClockSource::ClockJack,
                    ClockSource::BusClk,
                    ClockSource::Internal,
                    ClockSource::EngineRate,
                ] {
                    ch |= ui.selectable_value(source, s, format!("{s:?}")).changed();
                }
            });
        if matches!(*source, ClockSource::Auto | ClockSource::Internal) {
            ch |= Self::parameter_slider(ui, egui::Slider::new(rate_hz, 0.125..=2048.0)
                        .logarithmic(true)
                        .text("Hz"),
                )
                .changed();
        }
        ch
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn esq1_components_preserve_registers_and_reject_invalid_modulation_sources() {
        let mut studio = PatchStudioUi::default();
        let mut modules = crate::esq1_ui::components();
        if let PatchModule::Esq1Osc { patch, sources } = &mut modules[0] {
            patch.oscs[2].wave = 31;
            *sources = [15, 7];
        }
        if let PatchModule::Esq1Envelope { env, .. } = &mut modules[2] {
            env.l2 = -50;
        }
        for module in modules {
            assert!(studio.add_module(module));
        }
        let settings = studio.snapshot();
        assert!(settings.is_valid());
        let mut saved = serde_json::to_value(&settings).unwrap();
        let restored = serde_json::from_value::<PatchSettings>(saved.clone()).unwrap();
        assert!(restored.is_valid());
        for (node, expected) in restored.to_graph().nodes.iter().zip(modules) {
            assert_eq!(node.module, expected);
        }
        saved["nodes"][0]["module"]["sources"][0] = 16.into();
        assert!(!serde_json::from_value::<PatchSettings>(saved).unwrap().is_valid());
    }

    #[test]
    fn ion_modules_save_and_reload_and_an_unknown_filter_is_refused() {
        let mut studio = PatchStudioUi::default();
        for (_, mut module) in crate::ion_patch_ui::new_modules() {
            if let PatchModule::IonFilter { kind, .. } = &mut module {
                *kind = leviathan_dsp::ion::IonFilterType::VocalFormant2;
            }
            assert!(studio.add_module(module));
        }
        let settings = studio.snapshot();
        assert!(settings.is_valid());
        let json = serde_json::to_vec(&settings).unwrap();
        let restored = serde_json::from_slice::<PatchSettings>(&json).unwrap().to_graph();
        assert_eq!(restored.nodes[..5].iter().map(|node| node.module).collect::<Vec<_>>(),
            studio.graph.nodes[..5].iter().map(|node| node.module).collect::<Vec<_>>());
        let mut invalid: serde_json::Value = serde_json::from_slice(&json).unwrap();
        invalid["nodes"][0]["module"]["kind"] = 99.into();
        assert!(!serde_json::from_value::<PatchSettings>(invalid).unwrap().is_valid());
    }

    #[test]
    fn gendyn_settings_save_exactly_and_validate_all_macros() {
        let mut studio = PatchStudioUi::default();
        let params = [0.125, 0.25, 0.375, 0.5, 0.625, 0.75, 0.875, 1.0];
        let module = PatchModule::Gendyn { params };
        assert!(studio.add_module(module));
        let mut json = serde_json::to_value(studio.snapshot()).unwrap();
        let stored = serde_json::from_value::<PatchSettings>(json.clone()).unwrap();
        assert!(stored.is_valid());
        assert_eq!(stored.to_graph().nodes[0].module, module);
        json["nodes"][0]["module"]["params"][7] = 2.into();
        assert!(!serde_json::from_value::<PatchSettings>(json).unwrap().is_valid());
    }

    #[test]
    fn parametron_settings_save_exactly_and_reject_bad_values() {
        let mut studio = PatchStudioUi::default();
        let module = PatchModule::Parametron { params: leviathan_dsp::parametron::Params {
            base_hz: 55.5, drive: 0.25, ring: 80.0, spread: 0.5, pairs: false, vote: -0.5, memory: 0.125,
            rest_ms: 9.0, bite: 0.75, tilt: 0.375, width: 0.625, gain: 0.875,
        } };
        assert!(studio.add_module(module));
        let mut json = serde_json::to_value(studio.snapshot()).unwrap();
        let stored = serde_json::from_value::<PatchSettings>(json.clone()).unwrap();
        assert!(stored.is_valid());
        assert_eq!(stored.to_graph().nodes[0].module, module);
        json["nodes"][0]["module"]["params"]["vote"] = 2.into();
        assert!(!serde_json::from_value::<PatchSettings>(json).unwrap().is_valid());
    }

    #[test]
    fn disorder_project_preserves_controls_and_rejects_invalid_settings() {
        use leviathan_dsp::disorder_resonator::{DisorderParams, Topology};
        for topology in Topology::ALL {
            let module = PatchModule::DisorderResonator {
                base_hz: 329.627_56,
                params: DisorderParams {
                    topology, seed: u32::MAX, coupling: 0.125, disorder: 0.875,
                    decay_s: 0.375, excite_position: 0.75, excite_width: 0.25,
                    pickup_position: 0.625, pickup_spread: 0.5,
                    input_gain: 1.75, strike_level: 0.375,
                },
            };
            let mut studio = PatchStudioUi::default();
            assert!(studio.add_module(module));
            let settings = studio.snapshot();
            assert!(settings.is_valid());
            let json = serde_json::to_vec(&settings).unwrap();
            let restored: PatchSettings = serde_json::from_slice(&json).unwrap();
            assert_eq!(restored, settings);
            assert_eq!(restored.to_graph().nodes[0].module, module);
            for (field, value) in [("decay_s", -1.0), ("coupling", 1.01), ("pickup_spread", -0.01)] {
                let mut invalid: serde_json::Value = serde_json::from_slice(&json).unwrap();
                invalid["nodes"][0]["module"]["params"][field] = value.into();
                assert!(!serde_json::from_value::<PatchSettings>(invalid).unwrap().is_valid());
            }
            let mut invalid: serde_json::Value = serde_json::from_slice(&json).unwrap();
            invalid["nodes"][0]["module"]["base_hz"] = 0.into();
            assert!(!serde_json::from_value::<PatchSettings>(invalid).unwrap().is_valid());
        }
        let stored: StoredModule = serde_json::from_str(r#"{"type":"disorder_resonator"}"#).unwrap();
        assert_eq!(PatchModule::from(stored), PatchModule::DisorderResonator {
            base_hz: crate::disorder_ui::default_base_hz(), params: DisorderParams::default(),
        });
        let coda_stored: StoredModule = serde_json::from_str(r#"{"type":"coda_vowel"}"#).unwrap();
        assert_eq!(PatchModule::from(coda_stored), PatchModule::CodaVowel {
            params: leviathan_dsp::coda_vowel::CodaVowelParams::default(),
        });
    }

    #[test]
    fn disorder_capacity_rejection_preserves_playable_preset() {
        let mut studio = PatchStudioUi::default();
        assert!(studio.load_preset(PatchGraph::preset_disorder_resonator(), 1));
        let module = studio.graph.nodes[0].module;
        assert!(studio.add_module(module));
        studio.graph.nodes[1].bypassed = true;
        let before = studio.snapshot();
        assert!(!studio.add_module(module));
        assert_eq!(studio.snapshot().nodes, before.nodes);
        assert_eq!(studio.snapshot().cables, before.cables);
        assert!(studio.snapshot().is_valid());
    }

    #[test]
    fn oracle_controls_round_trip() {
        for module in [
            PatchModule::BbShield { root: 72, flaw: 43 },
            PatchModule::BbSigil { path: 7, reverse: true },
            PatchModule::BbWatchtower { table: 3, offset: 155 },
            PatchModule::BbDream { auto: false },
            PatchModule::BbYarrow {
                seed: 2026,
                mode: 2,
                coins: true,
            },
            PatchModule::BbKamea {
                order: 9,
                scan: 0.2,
                columns: true,
                offset: 0.15,
                morph: 0.8,
                gain: 0.4,
            },
        ] {
            let json = serde_json::to_string(&StoredModule::from(module)).unwrap();
            let stored: StoredModule = serde_json::from_str(&json).unwrap();
            assert_eq!(PatchModule::from(stored), module);
        }
    }

    #[test]
    fn shield_settings_out_of_range_are_refused() {
        let mut studio = PatchStudioUi::default();
        assert!(studio.add_module(PatchModule::BbShield { root: 24, flaw: 0 }));
        let good = serde_json::to_value(studio.snapshot()).unwrap();
        assert!(serde_json::from_value::<PatchSettings>(good.clone()).unwrap().is_valid());
        for (key, value) in [("flaw", 44), ("root", 23), ("root", 73)] {
            let mut bad = good.clone();
            bad["nodes"][0]["module"][key] = value.into();
            assert!(!serde_json::from_value::<PatchSettings>(bad).unwrap().is_valid(), "{key} {value}");
        }
    }

    #[test]
    fn cz5000_nodes_round_trip_full_tones_all_modes_and_chorus() {
        use leviathan_dsp::{cz5000::{Cz5000PerfRegs, Cz5000PlayMode}, cz_env::{CzPreset, CzTonePatch}, mn3209_chorus::ChorusPreset};
        let mut tone_b = CzTonePatch::preset(CzPreset::StepArpWaveSeq);
        tone_b.raw_hw_codes = true;
        tone_b.line[1].env[0].rate[6] = 126;
        for mode in Cz5000PlayMode::ALL {
            let module = PatchModule::Cz5000 {
                tone_a: CzTonePatch::preset(CzPreset::ElectricPiano8Stage), tone_b,
                perf: Cz5000PerfRegs {
                    mode, split_note: 67, chip_a_octave: -1, chip_b_octave: 1,
                    tone_a_level: 0.625, tone_b_level: 0.75, tone_b_detune_cents: -7.5,
                    chip_pan_spread: 0.375, vel_to_dcw: 0.25, vel_to_dca: 0.5,
                    track_loop_lens: [1, 2, 3, 4, 5, 7, 11, 16],
                    track_transpose: [-24, -12, -7, 0, 3, 7, 12, 24], track_enabled: 0xad,
                    bytebus_dcw_depth: 0.5, bytebus_reset_dividers: true,
                    chorus: ChorusPreset::WarmStringEnsemble.params(),
                },
            };
            let mut studio = PatchStudioUi::default();
            assert!(studio.add_module(module));
            let settings = studio.snapshot();
            assert!(settings.is_valid());
            let json = serde_json::to_vec(&settings).unwrap();
            let restored: PatchSettings = serde_json::from_slice(&json).unwrap();
            assert_eq!(restored, settings);
            assert_eq!(restored.to_graph().nodes[0].module, module);
            let mut invalid: serde_json::Value = serde_json::from_slice(&json).unwrap();
            invalid["nodes"][0]["module"]["tone_b"]["line"][1]["env"][0]["rate"][6] = 128.into();
            assert!(!serde_json::from_value::<PatchSettings>(invalid).unwrap().is_valid());
            let mut invalid: serde_json::Value = serde_json::from_slice(&json).unwrap();
            invalid["nodes"][0]["module"]["perf"]["track_loop_lens"][7] = 0.into();
            assert!(!serde_json::from_value::<PatchSettings>(invalid).unwrap().is_valid());
        }
        let stored: StoredModule = serde_json::from_str(r#"{"type":"cz5000"}"#).unwrap();
        assert_eq!(PatchModule::from(stored), PatchModule::Cz5000 {
            tone_a: Default::default(), tone_b: Default::default(), perf: Default::default(),
        });
        for preset in ChorusPreset::ALL {
            let module = PatchModule::Mn3209Chorus { params: preset.params() };
            let restored: StoredModule = serde_json::from_slice(
                &serde_json::to_vec(&StoredModule::from(module)).unwrap(),
            ).unwrap();
            assert_eq!(PatchModule::from(restored), module);
        }
        let stored: StoredModule = serde_json::from_str(r#"{"type":"mn3209_chorus"}"#).unwrap();
        assert_eq!(PatchModule::from(stored), PatchModule::Mn3209Chorus { params: Default::default() });
    }

    #[test]
    fn cz5000_and_bbd_capacity_rejections_preserve_the_existing_patch() {
        for (module, limit) in [
            (PatchModule::Cz5000 { tone_a: Default::default(), tone_b: Default::default(), perf: Default::default() }, 2),
            (PatchModule::Mn3209Chorus { params: crate::cz5000_ui::audible_chorus() }, 4),
        ] {
            let mut studio = PatchStudioUi::default();
            for _ in 0..limit { assert!(studio.add_module(module)); }
            let before = studio.snapshot();
            assert!(!studio.add_module(module));
            assert_eq!(studio.snapshot().nodes, before.nodes);
            assert_eq!(studio.snapshot().cables, before.cables);
            assert!(studio.snapshot().is_valid());
        }
    }

    #[test]
    fn esq1_nodes_round_trip_complete_patches_and_reject_invalid_settings() {
        for preset in leviathan_dsp::esq1::Esq1Preset::ALL {
            let module = PatchModule::Esq1Voice {
                patch: preset.patch(), wave_scan_mode: true,
                bytebus_modes: true, performance: [0.25, 0.5, 0.75],
            };
            let mut studio = PatchStudioUi::default();
            assert!(studio.add_module(module));
            let settings = studio.snapshot();
            assert!(settings.is_valid());
            let json = serde_json::to_vec(&settings).unwrap();
            let loaded: PatchSettings = serde_json::from_slice(&json).unwrap();
            assert_eq!(loaded, settings);
            assert_eq!(loaded.to_graph().nodes[0].module, module);
            let mut invalid: serde_json::Value = serde_json::from_slice(&json).unwrap();
            invalid["nodes"][0]["module"]["patch"]["oscs"][1]["wave"] = 32.into();
            let invalid: PatchSettings = serde_json::from_value(invalid).unwrap();
            assert!(!invalid.is_valid());
        }
        let stored: StoredModule = serde_json::from_str(r#"{"type":"esq1_voice"}"#).unwrap();
        assert_eq!(PatchModule::from(stored), PatchModule::Esq1Voice {
            patch: Default::default(), wave_scan_mode: false,
            bytebus_modes: false, performance: [0.0; 3],
        });
    }

    #[test]
    fn esq1_ui_rejects_a_third_node_without_invalidating_existing_patch() {
        let mut studio = PatchStudioUi::default();
        let module = PatchModule::Esq1Voice {
            patch: Default::default(), wave_scan_mode: false,
            bytebus_modes: false, performance: [0.0; 3],
        };
        assert!(studio.add_module(module));
        assert!(studio.add_module(module));
        assert!(!studio.add_module(module));
        assert_eq!(studio.graph.node_count, 2);
        assert!(studio.snapshot().is_valid());
    }

    #[test]
    fn droid_graph_json_preserves_every_source_shaper_filter_and_parameter() {
        for source in droid_graph::Source::ALL {
            for shaper in droid_graph::Shaper::ALL {
                for filter in droid_graph::Filter::ALL {
                    let params = droid_graph::Params {
                        source, shaper, filter,
                        xyzw: [0.125, 0.25, 0.5, 0.875],
                        neural_mix: 0.625,
                        depth: 0.375,
                        attack: 0.125,
                        release: 1.25,
                        level: 0.75,
                        memory_bank: 5,
                        reverse: true,
                    };
                    let mut graph = PatchGraph::default();
                    graph.node_count = 1;
                    graph.nodes[0].id = 1;
                    graph.nodes[0].module = PatchModule::DroidGraph { params };
                    let settings = PatchSettings::from_graph(&graph, PatchLayoutMode::RightSplit);
                    assert!(settings.is_valid());
                    let json = serde_json::to_string(&settings).unwrap();
                    let restored: PatchSettings = serde_json::from_str(&json).unwrap();
                    assert_eq!(restored, settings);
                    assert_eq!(restored.to_graph().nodes[0].module, graph.nodes[0].module);
                }
            }
        }
    }

    #[test]
    fn droid_graph_json_defaults_missing_fields_and_rejects_unknown_or_invalid_values() {
        for json in [r#"{"type":"droid_graph"}"#, r#"{"type":"droid_graph","params":{}}"#] {
            let stored: StoredModule = serde_json::from_str(json).unwrap();
            assert_eq!(PatchModule::from(stored), PatchModule::DroidGraph { params: Default::default() });
        }
        let stored: StoredModule = serde_json::from_str(
            r#"{"type":"droid_graph","params":{"source":"recurrent"}}"#,
        ).unwrap();
        assert_eq!(PatchModule::from(stored), PatchModule::DroidGraph {
            params: droid_graph::Params { source: droid_graph::Source::Recurrent, ..Default::default() },
        });
        assert!(serde_json::from_str::<StoredModule>(
            r#"{"type":"droid_graph","params":{"source":"unknown"}}"#,
        ).is_err());
        let mut studio = PatchStudioUi::default();
        assert!(studio.add_module(PatchModule::DroidGraph { params: Default::default() }));
        let mut settings = studio.snapshot();
        let StoredModule::DroidGraph { params } = &mut settings.nodes[0].module else { panic!("Droid node"); };
        params.release = 3.0;
        assert!(!settings.is_valid());
    }

    #[test]
    fn removed_module_ids_are_not_reused_after_save_reload_or_undo() {
        let mut studio = PatchStudioUi::default();
        let module = PatchGraph::preset_aquifer_pulsar_swarm().nodes[0].module;
        assert!(studio.add_module(module));
        let first = studio.graph.nodes[0].id;
        let before_remove = studio.edit_state();
        assert!(studio.remove_node(first));
        studio.history.observe(&before_remove, &studio.edit_state(), "Remove module".into(), false);
        studio.step_history(HistoryAction::Undo);
        assert_eq!(studio.graph.nodes[0].id, first);
        studio.step_history(HistoryAction::Redo);
        assert_eq!(studio.graph.node_count, 0);
        let saved = studio.snapshot();
        let encoded = serde_json::to_string(&saved).unwrap();
        let restored: PatchSettings = serde_json::from_str(&encoded).unwrap();
        assert!(restored.is_valid());
        studio.restore(&restored);
        assert!(studio.add_module(module));
        assert!(studio.graph.nodes[0].id > first);
    }

    #[test]
    fn starter_patch_replacement_allocates_new_identities_and_exhaustion_is_explicit() {
        let mut studio = PatchStudioUi::default();
        let preset = PatchGraph::preset_aquifer_pulsar_swarm();
        assert!(studio.load_preset(preset, 1));
        let last = studio.graph.nodes[..usize::from(studio.graph.node_count)].iter().map(|node| node.id).max().unwrap();
        assert!(studio.load_preset(preset, 1));
        assert!(studio.graph.nodes[..usize::from(studio.graph.node_count)].iter().all(|node| node.id > last));
        assert!(studio.graph.compile_error.is_none());
        let before = studio.graph;
        studio.next_node_id = u16::MAX as u32 + 1;
        assert!(!studio.add_module(preset.nodes[0].module));
        assert!(!studio.load_preset(preset, 1));
        assert_eq!(studio.graph, before);
        assert!(studio.status_msg.contains("IDs"));
        let mut invalid = studio.snapshot();
        invalid.next_node_id += 1;
        assert!(!invalid.is_valid());
    }

    #[test]
    fn run_mode_roundtrips_and_legacy_nodes_default_to_free_running() {
        let mut graph = PatchGraph::preset_aquifer_pulsar_swarm();
        graph.nodes[0].run_mode = RunMode::Composition;
        let saved = PatchSettings::from_graph(&graph, PatchLayoutMode::RightSplit);
        let mut document = serde_json::to_value(&saved).unwrap();
        let decoded: PatchSettings = serde_json::from_value(document.clone()).unwrap();
        assert_eq!(decoded.to_graph().nodes[0].run_mode, RunMode::Composition);
        document.as_object_mut().unwrap().remove("next_node_id");
        for node in document["nodes"].as_array_mut().unwrap() { node.as_object_mut().unwrap().remove("run_mode"); }
        let legacy: PatchSettings = serde_json::from_value(document).unwrap();
        assert!(legacy.is_valid());
        assert_eq!(legacy.to_graph().nodes[0].run_mode, RunMode::Free);
        let mut studio = PatchStudioUi::default();
        studio.restore(&legacy);
        assert_eq!(studio.next_node_id, next_id_after_graph(&graph));
    }

    #[test]
    fn imported_orphan_targets_reserve_their_identity() {
        let mut studio = PatchStudioUi::default();
        let mut pattern = leviathan_core::Pattern::default();
        pattern.controls.lanes[2].target = leviathan_core::control::ControlTarget::Patch { node: 99, parameter: 0x105 };
        studio.reserve_control_targets(&[pattern]);
        let module = PatchGraph::preset_aquifer_pulsar_swarm().nodes[0].module;
        assert!(studio.add_module(module));
        assert_eq!(studio.graph.nodes[0].id, 100);
        assert_eq!(studio.snapshot().next_node_id, 101);
    }

    fn studio_frame(
        ctx: &egui::Context,
        studio: &mut PatchStudioUi,
        size: egui::Vec2,
        events: Vec<egui::Event>,
    ) -> (egui::FullOutput, StudioFrameActions, f32) {
        studio_frame_with_telemetry(ctx, studio, size, events, &PatchTelemetry::default())
    }

    fn studio_frame_with_telemetry(
        ctx: &egui::Context,
        studio: &mut PatchStudioUi,
        size: egui::Vec2,
        events: Vec<egui::Event>,
        telemetry: &PatchTelemetry,
    ) -> (egui::FullOutput, StudioFrameActions, f32) {
        let mut actions = StudioFrameActions::default();
        let mut tracker_width = 0.0;
        let output = ctx.run(egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            events,
            ..Default::default()
        }, |ctx| {
            if studio.layout != PatchLayoutMode::RightWindow {
                studio.read_shortcut(ctx);
                studio.read_history_shortcut(ctx);
            }
            actions = studio.show(ctx, false, 120.0, telemetry,
                &mut crate::bytebus_studio::StudioUi::default());
            tracker_width = ctx.available_rect().width();
            egui::CentralPanel::default().show(ctx, |ui| { ui.label("Tracker"); });
        });
        (output, actions, tracker_width)
    }

    fn pointer(pos: egui::Pos2, pressed: bool) -> Vec<egui::Event> {
        vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton {
            pos, button: egui::PointerButton::Primary, pressed,
            modifiers: egui::Modifiers::NONE,
        }]
    }

    fn label_rect(output: &egui::FullOutput, label: &str) -> egui::Rect {
        find_label_rect(output, label).unwrap_or_else(|| panic!("missing label {label}"))
    }

    fn find_label_rect(output: &egui::FullOutput, label: &str) -> Option<egui::Rect> {
        output.shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text == label => {
                Some(egui::Rect::from_min_size(text.pos, text.galley.size()))
            }
            _ => None,
        })
    }

    #[test]
    fn module_rate_label_formats_valid_rates() {
        for (rate, expected) in [
            (48_000.0, "48 kHz RT"),
            (44_100.0, "44.1 kHz RT"),
            (96_000.0, "96 kHz RT"),
            (88_200.0, "88.2 kHz RT"),
            (8_000.0, "8 kHz RT"),
            (22_050.0, "22.05 kHz RT"),
            (11_025.0, "11.025 kHz RT"),
            (176_400.0, "176.4 kHz RT"),
            (192_000.0, "192 kHz RT"),
            (100.0, "0.1 kHz RT"),
        ] {
            assert_eq!(module_rate_label(rate).as_deref(), Some(expected));
        }
        for rate in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert_eq!(module_rate_label(rate), None);
        }
    }

    #[test]
    fn delay_card_footer_uses_telemetry_rate() {
        let ctx = egui::Context::default();
        let mut studio = PatchStudioUi {
            layout: PatchLayoutMode::RightSplit,
            ..Default::default()
        };
        studio.graph.node_count = 1;
        studio.graph.nodes[0].id = 1;
        studio.graph.nodes[0].pos = [230.0, 48.0];
        studio.graph.nodes[0].module = PatchModule::Delay { params: DelayParams::default() };
        let size = egui::vec2(1280.0, 840.0);
        studio_frame(&ctx, &mut studio, size, Vec::new());

        let mut telemetry = PatchTelemetry::default();
        for (rate, expected) in [
            (None, None),
            (Some(44_100.0), Some("44.1 kHz RT")),
            (Some(48_000.0), Some("48 kHz RT")),
        ] {
            if let Some(rate) = rate {
                telemetry.sample_rate_hz = rate;
            }
            let (output, _, _) =
                studio_frame_with_telemetry(&ctx, &mut studio, size, Vec::new(), &telemetry);
            label_rect(&output, "DELAY");
            let rate_labels: Vec<_> = output.shapes.iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.job.text.ends_with(" kHz RT") => {
                        Some(text.galley.job.text.as_str())
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(rate_labels.as_slice(), expected.as_slice());
        }
    }

    #[test]
    fn gain_fx_menu_adds_delay_with_defaults() {
        let ctx = egui::Context::default();
        let mut studio = PatchStudioUi {
            layout: PatchLayoutMode::RightSplit,
            ..Default::default()
        };
        let size = egui::vec2(1280.0, 840.0);
        let open_menu = |studio: &mut PatchStudioUi, label: &str| {
            let output = studio_frame(&ctx, studio, size, Vec::new()).0;
            let button = label_rect(&output, label).center();
            for down in [true, false] {
                studio_frame(&ctx, studio, size, pointer(button, down));
            }
            studio_frame(&ctx, studio, size, Vec::new()).0
        };
        let looper = "Pickup Looper (Synced Overdub)";
        studio_frame(&ctx, &mut studio, size, Vec::new());
        let output = open_menu(&mut studio, "+ Genesis / DAC Stage");
        label_rect(&output, "Genesis Host PCM DAC (8/9-Bit)");
        assert!(find_label_rect(&output, "Delay").is_none());
        assert!(find_label_rect(&output, looper).is_none());
        studio_frame(
            &ctx, &mut studio, size, tap_key(egui::Key::Escape, egui::Modifiers::NONE),
        );

        let output = open_menu(&mut studio, "+ Gain / FX");
        let delay = label_rect(&output, "Delay");
        assert!(label_rect(&output, "Drive").top() < delay.top());
        assert!(delay.top() < label_rect(&output, looper).top());
        studio_frame(&ctx, &mut studio, size, pointer(delay.center(), true));
        let (_, actions, _) = studio_frame(&ctx, &mut studio, size, pointer(delay.center(), false));
        assert!(actions.graph_changed);
        assert_eq!(studio.graph.node_count, 1);
        let PatchModule::Delay { params } = &studio.graph.nodes[0].module else {
            panic!("Gain / FX did not add a Delay node");
        };
        assert_eq!(*params, DelayParams::default());
    }

    #[test]
    fn rejected_wires_keep_the_endpoint_and_replacement_differs_from_summing() {
        let mut studio = PatchStudioUi::default();
        let source = PatchSource::LaneAudio(0);
        let pending = PendingWire::FromSource(source, SignalKind::Audio);
        studio.pending_wire = Some(pending);
        let before = studio.snapshot();
        assert!(!studio.complete_wire(source, PatchDest::LaneGateOverride(1)));
        assert_eq!(studio.pending_wire, Some(pending));
        assert_eq!(studio.snapshot(), before);
        assert!(studio.status_msg.starts_with("Connection rejected:"));
        assert!(studio.complete_wire(source, PatchDest::MasterAuxReturn));
        assert!(studio.pending_wire.is_none());
        assert!(studio.connection_hint(PatchDest::MasterAuxReturn).contains("summed"));
        assert!(studio.connect(PatchSource::LaneAudio(1), PatchDest::MasterAuxReturn));
        assert_eq!(studio.graph.cable_count, 2);

        let dest = PatchDest::LaneGateOverride(3);
        assert!(studio.connect(PatchSource::LaneGate(0), dest));
        assert!(studio.connection_hint(dest).starts_with("Replaces"));
        assert!(studio.connect(PatchSource::LaneGate(1), dest));
        assert_eq!(studio.graph.cable_count, 3);
        assert_eq!(studio.graph.cables[2].source, PatchSource::LaneGate(1));
        studio.pending_wire = Some(PendingWire::FromDest(dest, SignalKind::Gate));
        assert!(!studio.complete_wire(PatchSource::LaneAudio(2), dest));
        assert_eq!(studio.pending_wire, Some(PendingWire::FromDest(dest, SignalKind::Gate)));
        assert_eq!(studio.graph.cables[2].source, PatchSource::LaneGate(1));
        assert!(!studio.complete_wire(PatchSource::LaneGate(1), dest));
        assert!(studio.pending_wire.is_none(), "an existing cable completes the gesture without duplicating it");
    }

    #[test]
    fn selecting_modules_preserves_split_width_and_tracker_budget() {
        for width in [800.0, 1024.0, 1280.0, 1920.0] {
            let ctx = egui::Context::default();
            let mut studio = PatchStudioUi { layout: PatchLayoutMode::RightSplit, ..Default::default() };
            let size = egui::vec2(width, 840.0);
            let mut baseline = 0.0;
            for _ in 0..3 {
                baseline = studio_frame(&ctx, &mut studio, size, Vec::new()).2;
            }
            for graph in [
                PatchGraph::preset_seance_spectral_feedback(),
                PatchGraph::preset_namagiri_k2000_phrase(),
                PatchGraph::preset_genesis_1996_crt(),
                PatchGraph::preset_nlc_cmos_polyrhythm(),
                PatchGraph::preset_beater_bessel_sympathetic_rig(),
            ] {
                studio.graph = graph;
                for index in 0..usize::from(graph.node_count) {
                    studio.selected_node = Some(graph.nodes[index].id);
                    for _ in 0..3 {
                        let (_, actions, tracker_width) = studio_frame(&ctx, &mut studio, size, Vec::new());
                        assert!(!actions.graph_changed, "render changed node {}", graph.nodes[index].id);
                        assert!((baseline - tracker_width).abs() < 1.0,
                            "width={width}, module={:?}, before={baseline}, after={tracker_width}", graph.nodes[index].module);
                        if width >= 1024.0 {
                            assert!(tracker_width >= 609.0, "tracker width {tracker_width}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn canvas_navigation_is_view_only_and_fit_contains_the_patch() {
        let ctx = egui::Context::default();
        let mut studio = PatchStudioUi {
            layout: PatchLayoutMode::RightSplit,
            graph: PatchGraph::preset_seance_spectral_feedback(),
            selected_node: Some(1),
            ..Default::default()
        };
        let saved = studio.snapshot();
        let size = egui::vec2(1280.0, 840.0);
        for action in [CanvasAction::Fit, CanvasAction::Zoom(1.25), CanvasAction::ActualSize, CanvasAction::Focus, CanvasAction::Fit] {
            studio.canvas_action = action;
            let (_, actions, _) = studio_frame(&ctx, &mut studio, size, Vec::new());
            assert!(!actions.graph_changed);
            assert_eq!(studio.snapshot(), saved);
            assert!(studio.scene_rect.is_finite() && studio.scene_rect.is_positive());
        }
        let bounds = egui::Rect::from_min_size(egui::Pos2::ZERO, studio.canvas_extent());
        assert!(studio.scene_rect.contains_rect(bounds));
    }

    #[test]
    fn zoomed_canvas_keeps_port_hits_wire_preview_and_node_drag_aligned() {
        let ctx = egui::Context::default();
        let mut studio = PatchStudioUi { layout: PatchLayoutMode::RightSplit, ..Default::default() };
        studio.graph.node_count = 1;
        studio.graph.nodes[0].id = 1;
        studio.graph.nodes[0].pos = [260.0, 100.0];
        studio.graph.nodes[0].module = PatchModule::Seance {
            size: FftSize::S2048, seed: 0, mix: 1.0,
            release_ms: leviathan_dsp::patchbay::SEANCE_RELEASE_MS,
            slots: [SeanceSlotConfig::Off; 4],
        };
        let size = egui::vec2(1280.0, 840.0);
        let mut output = studio_frame(&ctx, &mut studio, size, Vec::new()).0;
        for _ in 0..3 { output = studio_frame(&ctx, &mut studio, size, Vec::new()).0; }
        assert!(studio.view_scale < 0.7);

        // Connect a tracker source to the module using the rendered positions.
        let source = label_rect(&output, "A").center();
        for down in [true, false] { studio_frame(&ctx, &mut studio, size, pointer(source, down)); }
        assert_eq!(studio.pending_wire, Some(PendingWire::FromSource(PatchSource::LaneAudio(0), SignalKind::Audio)));
        let incompatible = label_rect(&output, "Mask");
        let incompatible = egui::pos2(incompatible.left() - 8.0 * studio.view_scale, incompatible.center().y);
        for down in [true, false] { studio_frame(&ctx, &mut studio, size, pointer(incompatible, down)); }
        assert_eq!(studio.graph.cable_count, 0);
        assert_eq!(studio.pending_wire, Some(PendingWire::FromSource(PatchSource::LaneAudio(0), SignalKind::Audio)));
        assert!(studio.status_msg.starts_with("Connection rejected:"));
        let output = studio_frame(&ctx, &mut studio, size, Vec::new()).0;
        let label = label_rect(&output, "In A");
        let dest = egui::pos2(label.left() - 8.0 * studio.view_scale, label.center().y);
        let (preview, _, _) = studio_frame(&ctx, &mut studio, size, vec![egui::Event::PointerMoved(dest)]);
        let end = preview.shapes.iter().rev().find_map(|shape| match &shape.shape {
            egui::Shape::CubicBezier(curve) => Some(curve.points[3]),
            _ => None,
        }).expect("pending cable preview");
        assert!((end - dest).length() < 0.5, "wire ended at {end:?}, cursor {dest:?}");
        for down in [true, false] { studio_frame(&ctx, &mut studio, size, pointer(dest, down)); }
        assert_eq!(studio.graph.cable_count, 1);
        assert_eq!(studio.graph.cables[0].dest, PatchDest::NodeIn { node_id: 1, port: 0 });

        let output = studio_frame(&ctx, &mut studio, size, Vec::new()).0;
        let header = label_rect(&output, "SEANCE #1").center();
        let old_position = studio.graph.nodes[0].pos;
        let old_view = studio.scene_rect;
        let zoom = studio.view_scale;
        studio_frame(&ctx, &mut studio, size, pointer(header, true));
        let moved = header + egui::vec2(36.0, 12.0);
        let (_, actions, _) = studio_frame(&ctx, &mut studio, size, vec![egui::Event::PointerMoved(moved)]);
        assert!(actions.layout_changed);
        assert!(!actions.graph_changed, "moving a module must not reinstall its audio graph");
        studio_frame(&ctx, &mut studio, size, pointer(moved, false));
        assert!((studio.graph.nodes[0].pos[0] - old_position[0] - 36.0 / zoom).abs() < 1.0);
        assert!((studio.graph.nodes[0].pos[1] - old_position[1] - 12.0 / zoom).abs() < 1.0);
        assert_eq!(studio.scene_rect, old_view, "node drag must not also pan the view");
        let moved_graph = studio.graph;
        assert!(studio.history.undo_label().unwrap().starts_with("Move "));
        let (_, undo_actions, _) = studio_frame(&ctx, &mut studio, size,
            tap_key(egui::Key::Z, egui::Modifiers::COMMAND));
        assert!(!undo_actions.graph_changed, "layout undo must not reinstall the DSP graph");
        assert!(undo_actions.layout_changed);
        assert_eq!(studio.graph.nodes[0].pos, old_position);
        assert_eq!(studio.graph.cable_count, 1, "one undo ends at the start of the drag");
        assert_eq!(studio.history.undo_label(), Some("Connect cable"));
        studio_frame(&ctx, &mut studio, size,
            tap_key(egui::Key::Z, egui::Modifiers::COMMAND | egui::Modifiers::SHIFT));
        assert_eq!(studio.graph, moved_graph);
        for _ in 0..2 {
            studio_frame(&ctx, &mut studio, size, tap_key(egui::Key::Z, egui::Modifiers::COMMAND));
        }
        assert_eq!(studio.graph.cable_count, 0);
        for _ in 0..2 {
            studio_frame(&ctx, &mut studio, size, tap_key(egui::Key::Y, egui::Modifiers::CTRL));
        }
        assert_eq!(studio.graph, moved_graph);
        let output = studio_frame(&ctx, &mut studio, size, Vec::new()).0;
        let remove = label_rect(&output, "×").center();
        studio_frame(&ctx, &mut studio, size, vec![egui::Event::PointerMoved(remove)]);
        for down in [true, false] { studio_frame(&ctx, &mut studio, size, pointer(remove, down)); }
        assert_eq!(studio.graph.node_count, 0);
        assert_eq!(studio.graph.cable_count, 0);
        studio_frame(&ctx, &mut studio, size, tap_key(egui::Key::Z, egui::Modifiers::COMMAND));
        assert_eq!(studio.graph, moved_graph, "removing a node restores its attached cables too");
    }

    #[test]
    fn patch_history_groups_numeric_text_and_parameter_drag() {
        let ctx = egui::Context::default();
        let mut studio = PatchStudioUi { layout: PatchLayoutMode::RightSplit, ..Default::default() };
        let size = egui::vec2(1280.0, 840.0);
        editing_history::set_scope(&ctx, HistoryScope::Patch);
        let aux_pos = |studio: &mut PatchStudioUi| {
            let output = studio_frame(&ctx, studio, size, Vec::new()).0;
            output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text().starts_with("Aux ") => Some(text.visual_bounding_rect().center()),
                _ => None,
            }).expect("Aux gain control")
        };
        for _ in 0..3 { studio_frame(&ctx, &mut studio, size, Vec::new()); }
        let original = studio.graph.aux_gain;
        let pos = aux_pos(&mut studio);
        studio_frame(&ctx, &mut studio, size, vec![egui::Event::PointerMoved(pos)]);
        for down in [true, false] { studio_frame(&ctx, &mut studio, size, pointer(pos, down)); }
        studio_frame(&ctx, &mut studio, size, tap_key(egui::Key::A, egui::Modifiers::COMMAND));
        for text in ["0", ".", "6"] {
            studio_frame(&ctx, &mut studio, size, vec![egui::Event::Text(text.into())]);
        }
        studio_frame(&ctx, &mut studio, size, tap_key(egui::Key::Enter, egui::Modifiers::NONE));
        assert!((studio.graph.aux_gain - 0.6).abs() < 1e-6);
        studio_frame(&ctx, &mut studio, size, tap_key(egui::Key::Z, egui::Modifiers::COMMAND));
        assert_eq!(studio.graph.aux_gain, original);
        assert!(studio.history.undo_label().is_none(), "all typed digits are one edit");
        let pos = aux_pos(&mut studio);
        studio_frame(&ctx, &mut studio, size, vec![egui::Event::PointerMoved(pos)]);
        studio_frame(&ctx, &mut studio, size, pointer(pos, true));
        for x in [12.0, 24.0, 36.0] {
            studio_frame(&ctx, &mut studio, size, vec![egui::Event::PointerMoved(pos + egui::vec2(x, 0.0))]);
        }
        studio_frame(&ctx, &mut studio, size, pointer(pos + egui::vec2(36.0, 0.0), false));
        assert_ne!(studio.graph.aux_gain, original);
        studio_frame(&ctx, &mut studio, size, tap_key(egui::Key::Z, egui::Modifiers::COMMAND));
        assert_eq!(studio.graph.aux_gain, original);
        assert!(studio.history.undo_label().is_none(), "all drag frames are one edit");
    }

    #[test]
    fn voicing_memory_is_project_scoped_and_validated() {
        assert_eq!(palette_modules().iter().filter(|(_, _, module)|
            matches!(module, PatchModule::Cathedral { .. })).count(), 1);
        let mut studio = PatchStudioUi::default();
        studio.graph.voicings[15] = [-9.5, 0.12, 7.18, 23.];
        assert!(studio.load_preset(PatchGraph::preset_cathedral(), 1));
        assert_eq!(studio.graph.voicings[15][0], -9.5);
        let PatchModule::Cathedral { params } = &mut studio.graph.nodes[0].module else { panic!() };
        params.settings.voicing = 16.;
        let saved = studio.snapshot();
        let mut decoded: PatchSettings = serde_json::from_slice(&serde_json::to_vec(&saved).unwrap()).unwrap();
        assert!(decoded.is_valid());
        assert_eq!(decoded, saved);
        assert_eq!(decoded.to_graph().voicings, studio.graph.voicings);
        decoded.voicings[15][0] = -13.;
        assert!(!decoded.is_valid());
        let project = crate::project::decode(include_bytes!("../../../examples/voicing-memory.leviathan.json")).unwrap();
        assert_eq!(project.patterns[0].controls.lanes.iter().filter(|l| l.enabled).count(), 1);
    }

    #[test]
    fn cathedral_saves_tuning_feedback_and_rejects_invalid_courses() {
        for mut graph in [PatchGraph::preset_cathedral(), PatchGraph::preset_cathedral_waveset()] {
            let PatchModule::Cathedral { params } = &mut graph.nodes[0].module else { panic!() };
            params.program = 5.0;
            params.settings.chord[2] = 7.18;
            params.settings.sync = true;
            let mut studio = PatchStudioUi::default();
            assert!(studio.load_preset(graph, 1));
            let settings = studio.snapshot();
            let mut json = serde_json::to_value(&settings).unwrap();
            let loaded: PatchSettings = serde_json::from_value(json.clone()).unwrap();
            assert_eq!(loaded, settings);
            assert!(loaded.is_valid());
            json["nodes"][0]["module"]["params"]["settings"]["chord"][2] = 50.into();
            assert!(!serde_json::from_value::<PatchSettings>(json).unwrap().is_valid());
        }
        crate::project::decode(include_bytes!("../../../examples/cathedral.leviathan.json")).unwrap();
    }

    #[test]
    fn transform_presets_and_examples_roundtrip_and_reject_bad_values() {
        for graph in [PatchGraph::preset_waveset(), PatchGraph::preset_tau()] {
            let mut studio = PatchStudioUi::default();
            assert!(studio.load_preset(graph, 1));
            let settings = studio.snapshot();
            let mut json = serde_json::to_value(&settings).unwrap();
            let loaded: PatchSettings = serde_json::from_value(json.clone()).unwrap();
            assert_eq!(loaded, settings);
            assert!(loaded.is_valid());
            json["nodes"][0]["module"]["params"]["mix"] = 2.into();
            assert!(!serde_json::from_value::<PatchSettings>(json).unwrap().is_valid());
        }
        crate::project::decode(include_bytes!("../../../examples/waveset-tau.leviathan.json")).unwrap();
    }

    #[test]
    fn aggregate_roundtrip_validates_both_maps_and_example() {
        let mut studio = PatchStudioUi::default();
        assert!(studio.load_preset(PatchGraph::preset_aggregate(), 1));
        let settings = studio.snapshot();
        let saved = serde_json::to_value(&settings).unwrap();
        let restored: PatchSettings = serde_json::from_value(saved.clone()).unwrap();
        assert_eq!(restored, settings);
        assert!(restored.is_valid());
        let mut legacy = saved.clone();
        legacy["nodes"][0]["module"]["params"].as_object_mut().unwrap().remove("moving");
        assert_eq!(serde_json::from_value::<PatchSettings>(legacy).unwrap(), settings);
        let mut tracking = saved.clone();
        tracking["nodes"][0]["module"]["params"]["moving"] = true.into();
        let loaded: PatchSettings = serde_json::from_value(tracking).unwrap();
        let PatchModule::Aggregate { params } = loaded.to_graph().nodes[0].module else { panic!() };
        assert!(params.moving);
        assert_eq!(serde_json::to_value(&loaded).unwrap()["nodes"][0]["module"]["params"]["moving"], true);
        for map in ["a", "b"] {
            let mut invalid = saved.clone();
            invalid["nodes"][0]["module"]["params"][map][31] = 7.into();
            assert!(!serde_json::from_value::<PatchSettings>(invalid).unwrap().is_valid());
        }
        crate::project::decode(include_bytes!("../../../examples/aggregate-demo.leviathan.json")).unwrap();
    }

    #[test]
    fn patch_history_restores_ans_strokes_clear_and_presets() {
        use leviathan_dsp::murzin_ans::{AnsParams, AnsPreset, AnsStroke, MAX_ANS_STROKES};
        let ctx = egui::Context::default();
        let mut params = AnsParams::default();
        params.clear_plate();
        for n in 0..MAX_ANS_STROKES {
            params.push_stroke(AnsStroke::new(n as u8 * 5, 90, n as u8 * 5 + 3, 110, 3, 180));
        }
        let mut studio = PatchStudioUi { layout: PatchLayoutMode::RightSplit,
            selected_node: Some(1), inspector_height: 1000.0, ..Default::default() };
        studio.graph.node_count = 1;
        studio.graph.nodes[0] = PatchNodeDef { id: 1, pos: [240.0, 30.0], bypassed: false, run_mode: RunMode::Free,
            module: PatchModule::MurzinAns { params } };
        assert!(studio.graph.compile());
        let original = studio.graph;
        let size = egui::vec2(1280.0, 1500.0);
        let mut output = studio_frame(&ctx, &mut studio, size, Vec::new()).0;
        for _ in 0..3 { output = studio_frame(&ctx, &mut studio, size, Vec::new()).0; }
        let hud = output.shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text.starts_with("ANS ") =>
                Some(egui::Rect::from_min_size(text.pos, text.galley.size())),
            _ => None,
        }).expect("ANS plate is visible");
        let start = hud.left_bottom() + egui::vec2(25.0, 30.0);
        studio_frame(&ctx, &mut studio, size, pointer(start, true));
        let end = start + egui::vec2(90.0, 15.0);
        studio_frame(&ctx, &mut studio, size, vec![egui::Event::PointerMoved(start + egui::vec2(35.0, 5.0))]);
        studio_frame(&ctx, &mut studio, size, vec![egui::Event::PointerMoved(end)]);
        studio_frame(&ctx, &mut studio, size, pointer(end, false));
        assert_ne!(studio.graph, original);
        assert_eq!(studio.history.undo_label(), Some("Scratch ANS stroke"));
        studio_frame(&ctx, &mut studio, size, tap_key(egui::Key::Z, egui::Modifiers::COMMAND));
        assert_eq!(studio.graph, original, "undo also restores a stroke displaced at capacity");
        let click = |studio: &mut PatchStudioUi, label: &str| {
            let output = studio_frame(&ctx, studio, size, Vec::new()).0;
            let pos = label_rect(&output, label).center();
            studio_frame(&ctx, studio, size, vec![egui::Event::PointerMoved(pos)]);
            for down in [true, false] { studio_frame(&ctx, studio, size, pointer(pos, down)); }
        };
        click(&mut studio, "Clear");
        assert_eq!(studio.history.undo_label(), Some("Clear ANS plate"));
        studio_frame(&ctx, &mut studio, size, tap_key(egui::Key::Z, egui::Modifiers::COMMAND));
        assert_eq!(studio.graph, original);
        click(&mut studio, AnsPreset::SolarisOcean.label());
        assert_eq!(studio.graph.nodes[0].module, PatchModule::MurzinAns { params: AnsPreset::SolarisOcean.params() });
        studio_frame(&ctx, &mut studio, size, tap_key(egui::Key::Z, egui::Modifiers::COMMAND));
        assert_eq!(studio.graph, original);
        studio_frame(&ctx, &mut studio, size, tap_key(egui::Key::Y, egui::Modifiers::CTRL));
        assert_eq!(studio.graph.nodes[0].module, PatchModule::MurzinAns { params: AnsPreset::SolarisOcean.params() });
    }

    #[test]
    fn detached_view_accepts_transport_and_layout_shortcuts() {
        let key = |key, modifiers| egui::Event::Key {
            key, physical_key: None, pressed: true, repeat: false, modifiers,
        };
        for modifiers in [egui::Modifiers::NONE, egui::Modifiers::SHIFT] {
            let ctx = egui::Context::default();
            let mut studio = PatchStudioUi { layout: PatchLayoutMode::RightWindow, ..Default::default() };
            let size = egui::vec2(1280.0, 840.0);
            studio_frame(&ctx, &mut studio, size, Vec::new());
            let (_, transport, _) = studio_frame(&ctx, &mut studio, size, vec![key(egui::Key::Space, modifiers)]);
            if modifiers.shift { assert!(transport.play_from_cursor); } else { assert!(transport.toggle_play); }
            studio_frame(&ctx, &mut studio, size, vec![key(egui::Key::F8, modifiers)]);
            assert_eq!(studio.layout, PatchLayoutMode::Off);
        }
    }

    fn tap_key(key: egui::Key, modifiers: egui::Modifiers) -> Vec<egui::Event> {
        [true, false].into_iter().map(|pressed| egui::Event::Key {
            key, physical_key: None, pressed, repeat: false, modifiers,
        }).collect()
    }

    fn open_starter_menu(ctx: &egui::Context, studio: &mut PatchStudioUi, size: egui::Vec2) {
        let mut output = studio_frame(ctx, studio, size, Vec::new()).0;
        for _ in 0..3 { output = studio_frame(ctx, studio, size, Vec::new()).0; }
        let button = label_rect(&output, "Starter Patches").center();
        for down in [true, false] { studio_frame(ctx, studio, size, pointer(button, down)); }
        let output = studio_frame(ctx, studio, size, Vec::new()).0;
        label_rect(&output, "1 · OTIS × Séance Spectral Byte Feedback");
    }

    #[test]
    fn palette_menu_captures_layout_and_detached_transport_shortcuts_until_closed() {
        let size = egui::vec2(1280.0, 840.0);
        for layout in [PatchLayoutMode::RightSplit, PatchLayoutMode::RightWindow] {
            for modifiers in [egui::Modifiers::NONE, egui::Modifiers::SHIFT] {
                let ctx = egui::Context::default();
                let mut studio = PatchStudioUi { layout, ..Default::default() };
                open_starter_menu(&ctx, &mut studio, size);
                // These two generic focus queries miss egui 0.31 menu bars.
                assert!(!ctx.wants_keyboard_input());
                assert!(!ctx.memory(|m| m.any_popup_open()));
                for key in [egui::Key::F8, egui::Key::Space] {
                    let (output, actions, _) = studio_frame(&ctx, &mut studio, size, tap_key(key, modifiers));
                    assert_eq!(studio.layout, layout, "{key:?} escaped the palette menu");
                    assert!(!actions.toggle_play && !actions.play_from_cursor);
                    assert!(!actions.graph_changed);
                    label_rect(&output, "1 · OTIS × Séance Spectral Byte Feedback");
                }
                studio_frame(&ctx, &mut studio, size, tap_key(egui::Key::Escape, egui::Modifiers::NONE));
                if layout == PatchLayoutMode::RightWindow {
                    let (_, actions, _) = studio_frame(&ctx, &mut studio, size, tap_key(egui::Key::Space, modifiers));
                    assert_eq!(actions.toggle_play, !modifiers.shift);
                    assert_eq!(actions.play_from_cursor, modifiers.shift);
                }
                studio_frame(&ctx, &mut studio, size, tap_key(egui::Key::F8, modifiers));
                assert_eq!(studio.layout, if layout == PatchLayoutMode::RightWindow {
                    PatchLayoutMode::Off
                } else {
                    PatchLayoutMode::RightWindow
                });
            }
        }
    }

    #[test]
    fn hidden_or_stale_palette_does_not_reopen_or_capture_shortcuts() {
        let ctx = egui::Context::default();
        let size = egui::vec2(1280.0, 840.0);
        let mut studio = PatchStudioUi { layout: PatchLayoutMode::RightSplit, ..Default::default() };
        open_starter_menu(&ctx, &mut studio, size);
        studio.layout = PatchLayoutMode::Off;
        studio_frame(&ctx, &mut studio, size, Vec::new());
        studio.layout = PatchLayoutMode::RightSplit;
        studio_frame(&ctx, &mut studio, size, tap_key(egui::Key::F8, egui::Modifiers::NONE));
        assert_eq!(studio.layout, PatchLayoutMode::RightWindow);

        studio.layout = PatchLayoutMode::RightSplit;
        open_starter_menu(&ctx, &mut studio, size);
        // A modal can omit the entire workspace for several frames.
        for _ in 0..3 {
            let _ = ctx.run(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                ..Default::default()
            }, |ctx| { egui::CentralPanel::default().show(ctx, |ui| { ui.label("Modal workspace"); }); });
        }
        let output = studio_frame(&ctx, &mut studio, size, Vec::new()).0;
        assert!(!output.shapes.iter().any(|shape| matches!(&shape.shape,
            egui::Shape::Text(text) if text.galley.job.text == "1 · OTIS × Séance Spectral Byte Feedback")));
        studio_frame(&ctx, &mut studio, size, tap_key(egui::Key::F8, egui::Modifiers::NONE));
        assert_eq!(studio.layout, PatchLayoutMode::RightWindow);
    }

    #[test]
    fn patch_settings_roundtrip_all_flagship_presets_losslessly() {
        for (preset, mode) in [
            (
                PatchGraph::preset_seance_spectral_feedback(),
                PatchLayoutMode::RightWindow,
            ),
            (
                PatchGraph::preset_namagiri_k2000_phrase(),
                PatchLayoutMode::RightSplit,
            ),
            (
                PatchGraph::preset_genesis_1996_crt(),
                PatchLayoutMode::RightWindow,
            ),
            (
                PatchGraph::preset_nlc_cmos_polyrhythm(),
                PatchLayoutMode::RightSplit,
            ),
            (
                PatchGraph::preset_beater_bessel_sympathetic_rig(),
                PatchLayoutMode::RightWindow,
            ),
        ] {
            let saved = PatchSettings::from_graph(&preset, mode);
            assert!(!saved.is_default());
            assert!(saved.is_valid());
            assert!(saved.enabled && !saved.nodes.is_empty());
            let json = serde_json::to_string(&saved).unwrap();
            let restored: PatchSettings = serde_json::from_str(&json).unwrap();
            assert_eq!(saved, restored);
            let rebuilt = restored.to_graph();
            assert_eq!(rebuilt.nodes[..usize::from(rebuilt.node_count)], preset.nodes[..usize::from(preset.node_count)]);
            assert_eq!(rebuilt.cables[..usize::from(rebuilt.cable_count)], preset.cables[..usize::from(preset.cable_count)]);
            assert_eq!(rebuilt.node_count, preset.node_count);
            assert_eq!(rebuilt.cable_count, preset.cable_count);
            assert!(!rebuilt.has_combinational_cycle);
        }
    }

    #[test]
    fn percussion_stored_parameters_reject_invalid_values_without_sanitizing() {
        let graph = PatchGraph::preset_beater_bessel_sympathetic_rig();
        let original = PatchSettings::from_graph(&graph, PatchLayoutMode::RightSplit);
        for invalid in [f32::NAN, f32::INFINITY, 1800.1, 21.9] {
            let mut settings = original.clone();
            let StoredModule::BesselMembrane { base_hz, .. } = &mut settings.nodes[2].module else { panic!("membrane preset") };
            *base_hz = invalid;
            assert!(!settings.is_valid());
            assert!(settings.to_graph().compile_error.is_some());
        }
        let mut settings = original.clone();
        let StoredModule::BeaterImpulse { params, .. } = &mut settings.nodes[0].module else { panic!("beater preset") };
        params.feedback = -0.1;
        assert!(!settings.is_valid());
        let mut settings = original;
        let StoredModule::BesselMembrane { params, .. } = &mut settings.nodes[2].module else { panic!("membrane preset") };
        params.shell_reflect = f32::NAN;
        assert!(!settings.is_valid());
    }

    #[test]
    fn percussion_inspector_preserves_valid_pitch_extremes_and_discloses_pickup_stereo() {
        for width in [800.0, 1280.0] {
            for module in [
                PatchModule::BesselMembrane { base_hz: 22.0, params: Default::default() },
                PatchModule::BesselMembrane { base_hz: 1800.0, params: Default::default() },
                PatchModule::BeaterImpulse { base_hz: 24.0, params: Default::default() },
                PatchModule::BeaterImpulse { base_hz: 3200.0, params: Default::default() },
            ] {
                let ctx = egui::Context::default();
                let mut studio = PatchStudioUi { layout: PatchLayoutMode::RightSplit, ..Default::default() };
                studio.graph.node_count = 1;
                studio.graph.nodes[0].id = 1;
                studio.graph.nodes[0].module = module;
                studio.selected_node = Some(1);
                assert!(studio.graph.compile());
                for _ in 0..3 {
                    let (output, actions, _) = studio_frame(&ctx, &mut studio, egui::vec2(width, 840.0), Vec::new());
                    assert!(!actions.graph_changed);
                    assert_eq!(studio.graph.nodes[0].module, module);
                    assert!(studio.snapshot().is_valid());
                    if matches!(module, PatchModule::BesselMembrane { .. }) {
                        assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
                            egui::Shape::Text(text) if text.galley.job.text.contains("Center pickup is left; rim pickup is right"))));
                    }
                }
            }
        }
    }

    #[test]
    fn invalid_saved_graph_is_rejected() {
        let mut s = PatchSettings::from_graph(
            &PatchGraph::preset_genesis_1996_crt(),
            PatchLayoutMode::RightSplit,
        );
        s.nodes[1].id = s.nodes[0].id;
        assert!(!s.is_valid());
    }

    #[test]
    fn saved_settings_reject_unknown_enums_and_extreme_parameters() {
        let mut graph = PatchGraph::default();
        graph.node_count = 1;
        graph.nodes[0].id = 1;
        let mut settings = PatchSettings::from_graph(&graph, PatchLayoutMode::Off);
        assert!(settings.is_valid());
        settings.nodes[0].module = StoredModule::BbRegister {
            seed: 0,
            source: u8::MAX,
            rate_hz: 8.0,
        };
        assert!(!settings.is_valid());
        settings.nodes[0].module = StoredModule::BbRegister {
            seed: 0,
            source: 0,
            rate_hz: f32::MAX,
        };
        assert!(!settings.is_valid());
        settings.nodes[0].module = StoredModule::K2000Vast {
            preset: u8::MAX,
            mono: false,
            portamento_keys_s: 40.0,
            gain: 1.0,
        };
        assert!(!settings.is_valid());
    }

    #[test]
    fn restore_disarms_unsupported_graph_and_clears_status_on_valid_load() {
        let mut graph = PatchGraph::default();
        graph.node_count = 1;
        graph.nodes[0].id = 7;
        graph.nodes[0].module = PatchModule::OtisCapture {
            slot: 0,
            beats: 4.0,
            source: OtisCaptureSource::ExternalIn,
            gain: 1.0,
            arm_latch: 0,
        };
        let settings = PatchSettings::from_graph(&graph, PatchLayoutMode::RightSplit);
        assert!(settings.is_valid());
        let mut studio = PatchStudioUi::default();
        studio.restore(&settings);
        assert!(!studio.graph.enabled);
        assert!(!studio.snapshot().enabled);
        assert!(studio.status_msg.contains("Otis Capture"));
        assert_eq!(studio.graph.node_count, 1);
        let valid = PatchSettings::from_graph(
            &PatchGraph::preset_genesis_1996_crt(),
            PatchLayoutMode::RightSplit,
        );
        studio.restore(&valid);
        assert!(studio.graph.enabled);
        assert!(studio.status_msg.is_empty());
    }

    #[test]
    fn inspector_bypass_click_updates_graph_and_saved_settings() {
        fn frame(
            ctx: &egui::Context,
            studio: &mut PatchStudioUi,
            events: Vec<egui::Event>,
        ) -> (egui::FullOutput, StudioFrameActions) {
            let mut actions = StudioFrameActions::default();
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1000.0, 600.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        studio.draw_bottom_inspector(ui, 120.0, &PatchTelemetry::default(), &mut actions)
                    });
                },
            );
            (output, actions)
        }
        let ctx = egui::Context::default();
        let mut studio = PatchStudioUi::default();
        studio.graph.node_count = 1;
        studio.graph.nodes[0].id = 1;
        studio.selected_node = Some(1);
        let (first, _) = frame(&ctx, &mut studio, Vec::new());
        let pos = first
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::epaint::Shape::Text(text) if text.galley.job.text == "Bypass" => {
                    Some(text.pos + text.galley.size() * 0.5)
                }
                _ => None,
            })
            .expect("Bypass checkbox label");
        for pressed in [true, false] {
            let (_, actions) = frame(
                &ctx,
                &mut studio,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
            if !pressed {
                assert!(actions.graph_changed);
            }
        }
        assert!(studio.graph.nodes[0].bypassed);
        assert!(studio.snapshot().nodes[0].bypassed);
    }

    #[test]
    fn disorder_inspector_topology_click_persists_in_a_narrow_panel() {
        use crate::disorder_ui::StoredTopology;
        use leviathan_dsp::disorder_resonator::Topology;
        use leviathan_dsp::patchbay::DisorderSnapshot;

        fn frame(
            ctx: &egui::Context,
            studio: &mut PatchStudioUi,
            telemetry: &PatchTelemetry,
            events: Vec<egui::Event>,
        ) -> (egui::FullOutput, StudioFrameActions) {
            let mut actions = StudioFrameActions::default();
            let output = ctx.run(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO, egui::vec2(420.0, 1200.0),
                )),
                events,
                ..Default::default()
            }, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    studio.draw_bottom_inspector(ui, 120.0, telemetry, &mut actions);
                });
            });
            (output, actions)
        }

        let ctx = egui::Context::default();
        let mut studio = PatchStudioUi::default();
        assert!(studio.load_preset(PatchGraph::preset_disorder_resonator(), 1));
        let node_id = studio.selected_node.unwrap();
        let PatchModule::DisorderResonator { base_hz, mut params } = studio.graph.nodes[0].module else {
            panic!("the preset must select its resonator");
        };
        assert_eq!(params.topology, Topology::Grid);

        // Deliberately put another body's telemetry first: the inspector must
        // select the live energy by persistent node ID, not by pool position.
        let mut energy = [0.0; 32];
        energy[7] = 0.25;
        energy[23] = 0.5;
        let telemetry = PatchTelemetry {
            disorder_snapshots: [
                Some(DisorderSnapshot { node_id: node_id + 1, energy: [1.0; 32] }),
                Some(DisorderSnapshot { node_id, energy }),
            ],
            ..Default::default()
        };
        let (first, actions) = frame(&ctx, &mut studio, &telemetry, Vec::new());
        assert!(!actions.graph_changed, "drawing the inspector must not change the body");
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420.0, 1200.0));
        for label in [
            "Grid 4x8", "Centre Hz", "Coupling", "Disorder",
            "Pickup separation", "State energy 0.750000",
        ] {
            assert!(screen.contains_rect(label_rect(&first, label)),
                "{label} must fit inside the 420-point inspector");
        }

        let combo = label_rect(&first, "Grid 4x8").center();
        for pressed in [true, false] {
            let (_, actions) = frame(&ctx, &mut studio, &telemetry, pointer(combo, pressed));
            assert!(!actions.graph_changed, "opening the topology menu must not edit the graph");
        }
        // Allow the popup's measured layout to settle before locating its item.
        let (menu, _) = frame(&ctx, &mut studio, &telemetry, Vec::new());
        let ring = label_rect(&menu, "Ring").center();
        frame(&ctx, &mut studio, &telemetry, pointer(ring, true));
        let (_, actions) = frame(&ctx, &mut studio, &telemetry, pointer(ring, false));
        assert!(actions.graph_changed, "clicking Ring must schedule the edited audio graph");
        params.topology = Topology::Ring;
        let expected = PatchModule::DisorderResonator { base_hz, params };
        assert_eq!(studio.graph.nodes[0].module, expected,
            "the topology interaction must preserve the other authored controls");

        let saved: PatchSettings = serde_json::from_slice(
            &serde_json::to_vec(&studio.snapshot()).unwrap(),
        ).unwrap();
        assert!(saved.is_valid());
        let StoredModule::DisorderResonator { params, .. } = &saved.nodes[0].module else {
            panic!("the edited body must persist as a Disorder node");
        };
        assert_eq!(params.topology, StoredTopology::Ring);
        assert_eq!(saved.to_graph().nodes[0].module, expected);
        let (selected, actions) = frame(&ctx, &mut studio, &telemetry, Vec::new());
        assert!(!actions.graph_changed);
        assert!(screen.contains_rect(label_rect(&selected, "Ring")));
        assert!(find_label_rect(&selected, "Grid 4x8").is_none(), "the menu must close after selection");
    }

    #[test]
    fn seance_inspector_shows_actual_rate_latency_and_bypass_cost() {
        let ctx = egui::Context::default();
        let mut studio = PatchStudioUi::default();
        studio.graph.node_count = 1;
        studio.graph.nodes[0].id = 1;
        studio.selected_node = Some(1);
        for (size, rate, expected) in [
            (
                FftSize::S2048,
                44_100.0,
                "Latency: 2111 samples · 47.87 ms at 44100 Hz",
            ),
            (
                FftSize::S2048,
                96_000.0,
                "Latency: 2111 samples · 21.99 ms at 96000 Hz",
            ),
            (
                FftSize::S4096,
                96_000.0,
                "Latency: 4159 samples · 43.32 ms at 96000 Hz",
            ),
            (
                FftSize::S512,
                0.0,
                "Latency: 575 samples · audio rate unavailable",
            ),
        ] {
            studio.graph.nodes[0].module = PatchModule::Seance {
                size,
                seed: 0,
                mix: 1.0,
                release_ms: leviathan_dsp::patchbay::SEANCE_RELEASE_MS,
                slots: [SeanceSlotConfig::Off; 4],
            };
            let telemetry = PatchTelemetry {
                sample_rate_hz: rate,
                ..PatchTelemetry::default()
            };
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1000.0, 600.0),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        studio.draw_bottom_inspector(
                            ui,
                            120.0,
                            &telemetry,
                            &mut StudioFrameActions::default(),
                        );
                    });
                },
            );
            let labels: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::epaint::Shape::Text(text) => Some(text.galley.job.text.as_str()),
                    _ => None,
                })
                .collect();
            assert!(
                labels.contains(&expected),
                "missing latency label: {expected}; labels={labels:?}"
            );
            assert!(labels.iter().any(|label| label.contains("same CPU cost")));
            assert!(labels
                .iter()
                .any(|label| label.contains("Parallel paths are not automatically aligned")));
        }
    }

    #[test]
    fn distant_saved_node_keeps_grid_work_within_the_visible_viewport() {
        let ctx = egui::Context::default();
        let mut studio = PatchStudioUi::default();
        studio.layout = PatchLayoutMode::RightSplit;
        studio.graph.node_count = 1;
        studio.graph.nodes[0].id = 1;
        studio.graph.nodes[0].pos = [20_000.0, 20_000.0];
        assert!(studio.graph.compile());
        let mut bytebus = crate::bytebus_studio::StudioUi::default();
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1440.0, 900.0),
                )),
                ..Default::default()
            },
            |ctx| {
                let _ = studio.show(ctx, false, 120.0, &PatchTelemetry::default(), &mut bytebus);
            },
        );
        // The two additional lanes add visible pin rows on both rails.
        assert!(
            output.shapes.len() < 5200,
            "{} drawn shapes",
            output.shapes.len()
        );
    }

    #[test]
    fn headless_dual_screen_and_split_views_render_without_panicking() {
        let ctx = egui::Context::default();
        let mut studio = PatchStudioUi::default();
        studio.graph = PatchGraph::preset_seance_spectral_feedback();
        studio.selected_node = Some(1);
        let mut bb_studio = crate::bytebus_studio::StudioUi::default();
        let tel = PatchTelemetry::default();

        for layout in [PatchLayoutMode::RightSplit, PatchLayoutMode::RightWindow] {
            studio.layout = layout;
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1440.0, 900.0),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    let _ = studio.show(ctx, true, 132.0, &tel, &mut bb_studio);
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.label("Left Screen Tracker");
                    });
                },
            );
        }
    }

    #[test]
    fn stored_source_roundtrips_shader_return() {
        let source = PatchSource::ShaderReturn;
        let stored: StoredSource = source.into();
        assert_eq!(stored, StoredSource::ShaderReturn);
        let json = serde_json::to_string(&stored).unwrap();
        assert!(json.contains("shader_return"));
        let deserialized: StoredSource = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized, StoredSource::ShaderReturn);
        let back: PatchSource = deserialized.into();
        assert_eq!(back, PatchSource::ShaderReturn);
    }
}
