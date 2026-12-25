// SPDX-License-Identifier: BSD-3-Clause
//! Host-owned deterministic patch graph execution. No allocation in DSP.
use super::*;
use crate::beater_impulse::{BeaterAlgebra, BeaterVoice};
use crate::bessel_membrane::MembraneVoice;
use crate::dual_av_osc::{DualAvOsc, DualAvOscInputs};
use crate::murzin_ans::{AnsInputs, MurzinAnsVoice};
use crate::aquifer_swarm::{AquiferInputs, AquiferSwarmVoice};
use crate::esq1::{Esq1PolySynth, MODE_AM, MODE_SYNC};
use crate::cz5000::Cz5000Synth;
use crate::mn3209_chorus::Mn3209Chorus;
use crate::coda_vowel::CodaVowel;
use crate::disorder_resonator::DisorderResonator;
use crate::bytebus_lab::{
    byte_from_bipolar, byte_to_bipolar, byte_to_volts, eval_lookup, eval_lookup2, eval_switch,
    AdapterNode, BusSignal, ConverterNode, Counter2Node, CounterNode, FanNode, LatticeNode,
    NamagiriNode, ParallelSumNode, PipelineNode, RegisterNode, RouletteNode, SchmittGate,
    WheelNode,
};
use crate::crt_speaker::CrtSpeaker;
use crate::dac::{encode_ym3012_word, DacStage};
use crate::genesis_board::GenesisBoard;
use crate::genesis_dac::PcmDac;
use crate::k2000::multichannel::MultiChannelPool;
use crate::k2000::{encode_portamento_rate, K2000Controllers, K2000Program, ProgramCommon};
use crate::k2600_kb3::{Kb3Controls, Kb3Program, Kb3Tonewheels};
use crate::loop_buffer::LoopBuffer;
use crate::patch_delay::DelayState;
use crate::sampler::{ExtendedMemory, SampleBank};
use crate::seance::{
    exp2_f32, floor_f32, flush_denorm, ExpanderSpec, SeanceCoreParams, SeanceRow, MAX_ROW_EXPANDERS,
};
use crate::{pvx, v_oct_to_hz};
use leviathan_core::CvFrame;
use leviathan_core::control::RunMode;

/// Overrides produced by the previous graph frame, applied before the next lane pass.
#[derive(Clone, Copy, Debug, Default)]
pub struct PreVoiceOverrides {
    pub pitch_add_voct: [f32; NUM_LANES],
    pub gate_override: [Option<bool>; NUM_LANES],
    /// Note onset events from the owning gate rail, delayed with its level.
    pub retrigger_mask: u8,
    pub lane_bytebus: [Option<u8>; NUM_LANES],
}

/// Host trait borrowed by `CaptureSamples` during `SynthRack::render_mix` (zero bytes in `SynthRack`).
pub trait PatchHost {
    fn pre_voice(&self) -> PreVoiceOverrides;
    fn process_frame(
        &self,
        cv: &CvFrame,
        bpm: f64,
        sample_rate: f32,
        lane_audio: &mut [[f32; 2]; NUM_LANES],
        kit_audio: [f32; 2],
        sample_bank: &SampleBank,
        extended_sampler: Option<&dyn ExtendedMemory>,
    ) -> [f32; 2];
    /// Override in hosts that own scalar patch nodes. Kept separate so hosts
    /// implementing only audio routing retain their original contract.
    fn process_frame_with_morph(
        &self, cv: &CvFrame, bpm: f64, sample_rate: f32,
        lane_audio: &mut [[f32; 2]; NUM_LANES], kit_audio: [f32; 2],
        sample_bank: &SampleBank, extended_sampler: Option<&dyn ExtendedMemory>,
        _morph: leviathan_core::morph_compiled::MorphInput<'_>,
    ) -> [f32; 2] {
        self.process_frame(cv, bpm, sample_rate, lane_audio, kit_audio, sample_bank, extended_sampler)
    }

    /// Told before each frame: lanes that are not muted, and lanes whose held
    /// gate starts a new note although `CvFrame` does not say so.
    fn set_lane_state(&self, _audible: u8, _retrigger: u8) {}

    fn process_frame_with_memory(
        &self, cv: &CvFrame, bpm: f64, sample_rate: f32,
        lane_audio: &mut [[f32; 2]; NUM_LANES], kit_audio: [f32; 2],
        sample_bank: &SampleBank, extended_sampler: Option<&dyn ExtendedMemory>,
        morph: leviathan_core::morph_compiled::MorphInput<'_>,
        _memory: Option<&dyn crate::droid_memory_bank::Host>,
    ) -> [f32; 2] {
        self.process_frame_with_morph(cv, bpm, sample_rate, lane_audio, kit_audio, sample_bank, extended_sampler, morph)
    }

    /// Hosts that also own painted spectral-canvas images override this to
    /// pass them into the Séance `Canvas` expander. Other hosts inherit the
    /// memory-only path and simply run without a canvas.
    fn process_frame_with_canvas(
        &self, cv: &CvFrame, bpm: f64, sample_rate: f32,
        lane_audio: &mut [[f32; 2]; NUM_LANES], kit_audio: [f32; 2],
        sample_bank: &SampleBank, extended_sampler: Option<&dyn ExtendedMemory>,
        morph: leviathan_core::morph_compiled::MorphInput<'_>,
        memory: Option<&dyn crate::droid_memory_bank::Host>,
        _canvas: Option<&dyn crate::spectral_canvas::SpectralCanvasHost>,
    ) -> [f32; 2] {
        self.process_frame_with_memory(cv, bpm, sample_rate, lane_audio, kit_audio, sample_bank, extended_sampler, morph, memory)
    }

    /// Hosts that run patches reading `PatchSource::ShaderReturn` override
    /// this to take the held return word. Other hosts ignore it.
    fn process_frame_with_return(
        &self, cv: &CvFrame, bpm: f64, sample_rate: f32,
        lane_audio: &mut [[f32; 2]; NUM_LANES], kit_audio: [f32; 2],
        sample_bank: &SampleBank, extended_sampler: Option<&dyn ExtendedMemory>,
        morph: leviathan_core::morph_compiled::MorphInput<'_>,
        memory: Option<&dyn crate::droid_memory_bank::Host>,
        canvas: Option<&dyn crate::spectral_canvas::SpectralCanvasHost>,
        _shader_return: Option<BusSignal>,
    ) -> [f32; 2] {
        self.process_frame_with_canvas(cv, bpm, sample_rate, lane_audio, kit_audio, sample_bank, extended_sampler, morph, memory, canvas)
    }

}

#[derive(Clone, Copy, Debug, Default)]
struct PortValues {
    audio: [[f32; 2]; 7],
    cv: [f32; 10],
    gate: [bool; 10],
    bus: [Option<BusSignal>; 10],
}

const INPUT_PORTS: usize = 10;

#[derive(Clone, Copy, Default)]
struct InputRange {
    start: u8,
    len: u8,
    kind: Option<SignalKind>,
}

/// Cable indices are local to one installed graph. Accumulate until the
/// host has space to publish, including events shorter than a UI frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CableActivity {
    pub read: u64,
    pub active: u64,
    pub clock: u64,
}

const _: () = assert!(MAX_PATCH_CABLES <= u64::BITS as usize);

#[derive(Default)]
struct CableMeter(core::cell::Cell<CableActivity>);

impl CableMeter {
    #[inline]
    fn observe(&self, index: usize, active: bool, clock: bool) {
        let bit = 1_u64 << index;
        let mut window = self.0.get();
        window.read |= bit;
        if active { window.active |= bit; }
        if clock { window.clock |= bit; }
        self.0.set(window);
    }

    #[inline]
    fn audio(&self, index: usize, pair: [f32; 2], gain: f32) {
        self.observe(index, pair[0].abs().max(pair[1].abs()) * gain >= 0.0001, false);
    }

    #[inline]
    fn bus(&self, index: usize, bus: Option<BusSignal>) {
        self.observe(index, bus.is_some(), bus.is_some_and(|b| b.clocked && b.clk));
    }
}

#[derive(Clone, Copy)]
struct InputConnection {
    cable: u8,
    gate: bool,
    source: PatchSource,
    node_index: Option<u8>,
    delayed: bool,
}

impl Default for InputConnection {
    fn default() -> Self {
        Self { cable: 0, gate: false, source: PatchSource::LaneAudio(0), node_index: None, delayed: false }
    }
}

impl InputConnection {
    fn resolve(graph: &PatchGraph, cable: usize) -> Self {
        let source = graph.cables[cable].source;
        let node_index = match source {
            PatchSource::NodeOut { node_id, .. } => graph.node_index(node_id).map(|index| index as u8),
            _ => None,
        };
        let gate = graph.dest_kind(graph.cables[cable].dest) == Some(SignalKind::Gate);
        Self { cable: cable as u8, gate, source, node_index, delayed: graph.delayed_cables[cable] }
    }
}

/// Port ranges keep each input's original cable order. Only validated graph
/// installation builds this plan; the sample loop reads resolved connections.
struct InputRouting {
    ports: [[InputRange; INPUT_PORTS]; MAX_PATCH_NODES],
    connections: [InputConnection; MAX_PATCH_CABLES],
    retrigger_lanes: [u8; MAX_PATCH_NODES],
}

impl Default for InputRouting {
    fn default() -> Self {
        Self {
            ports: [[InputRange::default(); INPUT_PORTS]; MAX_PATCH_NODES],
            connections: [InputConnection::default(); MAX_PATCH_CABLES],
            retrigger_lanes: [0; MAX_PATCH_NODES],
        }
    }
}

/// One frame at a `Plugin` node's V/Oct, Gate and Vel jacks.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PluginNote {
    pub pitch_v: f32,
    pub gate: bool,
    pub velocity_v: f32,
    pub retrigger: bool,
}

fn trigger_port(module: PatchModule) -> Option<u8> {
    match module {
        PatchModule::K2000Vast { .. } | PatchModule::PvxVoice { .. }
        | PatchModule::BesselMembrane { .. } | PatchModule::K2600Kb3 { .. }
        | PatchModule::DroidGraph { .. } | PatchModule::Esq1Voice { .. }
        | PatchModule::DisorderResonator { .. } | PatchModule::Parametron { .. }
        | PatchModule::CodaVowel { .. } => Some(1),
        PatchModule::BeaterImpulse { .. } | PatchModule::Cz5000 { .. } => Some(0),
        PatchModule::Cathedral { .. } => Some(8),
        PatchModule::PickupLooper { .. } => Some(2),
        PatchModule::Plugin => Some(3),
        _ => None,
    }
}

impl InputRouting {
    fn compile(graph: &PatchGraph) -> Self {
        let mut routing = Self::default();
        let mut count = 0;
        for (node_index, node) in graph.nodes[..usize::from(graph.node_count)].iter().enumerate() {
            let ports = node.module.input_ports();
            debug_assert!(ports.len() <= INPUT_PORTS);
            for (port, &(_, kind)) in ports.iter().take(INPUT_PORTS).enumerate() {
                let start = count;
                for (cable_index, cable) in graph.cables[..usize::from(graph.cable_count)].iter().enumerate() {
                    if cable.dest != (PatchDest::NodeIn { node_id: node.id, port: port as u8 }) {
                        continue;
                    }
                    routing.connections[count] = InputConnection::resolve(graph, cable_index);
                    count += 1;
                    if Some(port as u8) == trigger_port(node.module) {
                        if let PatchSource::LaneGate(lane) = cable.source {
                            routing.retrigger_lanes[node_index] |= 1 << lane;
                        }
                    }
                }
                routing.ports[node_index][port] = InputRange {
                    start: start as u8, len: (count - start) as u8, kind: Some(kind),
                };
            }
        }
        routing
    }
}

enum InputConnections<'a> {
    Compiled(core::slice::Iter<'a, InputConnection>),
    /// Regression oracle: the previous renderer searched every cable per input.
    #[cfg(test)]
    Scanned { graph: &'a PatchGraph, node_id: u16, port: u8, next: usize },
}

impl Iterator for InputConnections<'_> {
    type Item = InputConnection;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Compiled(connections) => connections.next().copied(),
            #[cfg(test)]
            Self::Scanned { graph, node_id, port, next } => {
                while *next < usize::from(graph.cable_count) {
                    let index = *next;
                    *next += 1;
                    if graph.cables[index].dest == (PatchDest::NodeIn { node_id: *node_id, port: *port }) {
                        return Some(InputConnection::resolve(graph, index));
                    }
                }
                None
            }
        }
    }
}

struct Kb3SlotState {
    organ: Kb3Tonewheels,
    note: Option<u8>,
    last_ctl: Kb3Controls,
    rotary_phase: f32,
}
impl Kb3SlotState {
    fn new(rate: f32) -> Self {
        let organ = Kb3Tonewheels::new(Kb3Program::default(), rate)
            .expect("default Kb3Program valid");
        Self {
            organ,
            note: None,
            last_ctl: Kb3Controls::default(),
            rotary_phase: 0.0,
        }
    }
    fn reset(&mut self, rate: f32) {
        *self = Self::new(rate);
    }
}

struct K2000SlotState {
    pool: MultiChannelPool<24>,
    program: K2000Program,
    note: Option<u8>,
}
impl K2000SlotState {
    fn init(slot: &mut core::mem::MaybeUninit<Self>, rate: f32) -> &mut Self {
        init_fields!(slot, Self {
            pool => |slot| MultiChannelPool::init(slot, rate),
            program: K2000Program::default(),
            note: None,
        })
    }
    fn reset(&mut self) {
        self.pool.reset();
        self.program = K2000Program::default();
        self.note = None;
    }
    fn configure(&mut self, program: K2000Program) {
        self.pool.reset();
        self.note = None;
        self.program = program;
        let _ = self.pool.select_program(0, &program);
    }
}

// A node has one module kind. Share the largest oscillator slot rather
// than reserving a second FIR history on every node. Kind changes and
// resets already reconstruct NodeRuntime before the next sample.
enum OscillatorState {
    Av(DualAvOsc),
    Gendyn(crate::gendyn::Voice, SchmittGate),
    Parametron(crate::parametron::Parametrons, SchmittGate),
}

struct NodeRuntime {
    drive: crate::drive::Drive,
    seance_freeze_seen: bool,
    seance_signal_age: usize,
    // Held output permits a click-limiting pause fade without advancing DSP state.
    run_gain: f32,
    held_output: PortValues,
    control_excitation: u16,
    reg: RegisterNode,
    conv: ConverterNode,
    adapt: AdapterNode,
    cnt: CounterNode,
    cnt2: Counter2Node,
    pipe: PipelineNode,
    fan: FanNode,
    lat: LatticeNode,
    psum: ParallelSumNode,
    wheel: WheelNode,
    roul: RouletteNode,
    shield: crate::shield::Shield,
    sigil: crate::sigil::Reader,
    tower: crate::watchtower::Watchtower,
    dream: crate::dream::Dream,
    helix: crate::helix::Engine,
    yarrow: crate::oracle::Yarrow,
    kamea: crate::oracle::Kamea,
    nama: NamagiriNode,
    pvx: pvx::Voice,
    pvx_prev_gate: bool,
    pvx_rng: u32,
    gendac: PcmDac,
    genbrd: GenesisBoard,
    dac_l: DacStage,
    dac_r: DacStage,
    jump_steps: u8,
    jump_gate: SchmittGate,
    beater: BeaterVoice,
    beater_trig: SchmittGate,
    membrane_trig: SchmittGate,
    oscillator: OscillatorState,
    droid: crate::droid_graph::Instrument,
    droid_prev_gate: bool,
    droid_reset: SchmittGate,
    disorder_trig: SchmittGate,
    disorder_reset: SchmittGate,
    esq: crate::esq1::components::Components,
    ion: crate::ion_patch::IonNode,
    coda_trig: SchmittGate,
    coda_reset: SchmittGate,
}

impl Default for NodeRuntime {
    fn default() -> Self {
        Self {
            drive: Default::default(),
            seance_freeze_seen: false,
            seance_signal_age: 0,
            run_gain: 1.0,
            held_output: PortValues::default(),
            control_excitation: 0,
            reg: RegisterNode::default(),
            conv: ConverterNode::default(),
            adapt: AdapterNode::default(),
            cnt: CounterNode::default(),
            cnt2: Counter2Node::default(),
            pipe: PipelineNode::default(),
            fan: FanNode::default(),
            lat: LatticeNode::default(),
            psum: ParallelSumNode::default(),
            wheel: WheelNode::default(),
            roul: RouletteNode::default(),
            shield: Default::default(),
            sigil: Default::default(),
            tower: Default::default(),
            dream: Default::default(),
            helix: Default::default(),
            yarrow: Default::default(),
            kamea: Default::default(),
            nama: NamagiriNode::default(),
            pvx: pvx::Voice::default(),
            pvx_prev_gate: false,
            pvx_rng: 0x1234_5678,
            gendac: PcmDac::default(),
            genbrd: GenesisBoard::default(),
            dac_l: DacStage::default(),
            dac_r: DacStage::default(),
            jump_steps: 0,
            jump_gate: SchmittGate::default(),
            beater: BeaterVoice::default(),
            beater_trig: SchmittGate::default(),
            membrane_trig: SchmittGate::default(),
            oscillator: OscillatorState::Av(DualAvOsc::default()),
            droid: crate::droid_graph::Instrument::default(),
            droid_prev_gate: false,
            droid_reset: SchmittGate::default(),
            disorder_trig: SchmittGate::default(),
            disorder_reset: SchmittGate::default(),
            esq: Default::default(),
            ion: Default::default(),
            coda_trig: SchmittGate::default(),
            coda_reset: SchmittGate::default(),
        }
    }
}

/// Runtime validation is stricter than the saved editor model. Unsupported
/// nodes remain editable but an enabled graph containing one is rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuntimeError {
    Graph,
    UnsupportedModule(u16),
    UnsupportedConnection(u16),
    UnsupportedParameter(u16),
    InvalidProgram(u16),
    Storage,
    UnavailableFill,
}

fn program_for(preset: K2000Preset, mono: bool, glide: f32) -> K2000Program {
    let mut p = preset.build();
    p.common.flags &= !(ProgramCommon::FLAG_MONOPHONIC
        | ProgramCommon::FLAG_LEGATO
        | ProgramCommon::FLAG_PORTAMENTO
        | ProgramCommon::FLAG_ATTACK_PORTAMENTO);
    if mono {
        p.common.flags |= ProgramCommon::FLAG_MONOPHONIC | ProgramCommon::FLAG_LEGATO;
        if glide > 0.0 {
            p.common.flags |= ProgramCommon::FLAG_PORTAMENTO;
            p.common.portamento_rate = encode_portamento_rate(glide);
        }
    }
    p
}

/// Validate the runnable subset before changing any active state.
pub fn validate_runtime(graph: &PatchGraph) -> Result<(), RuntimeError> {
    let mut g = *graph;
    if !g.compile() {
        return Err(RuntimeError::Graph);
    }
    if g.is_empty() {
        return Ok(());
    }
    if g.cables[..usize::from(g.cable_count)]
        .iter()
        .any(|c| c.source == PatchSource::TransportFill)
    {
        return Err(RuntimeError::UnavailableFill);
    }
    for node in &g.nodes[..usize::from(g.node_count)] {
        match node.module {
            PatchModule::OtisCapture { .. }
            | PatchModule::Es5505Chip { .. }
            | PatchModule::BbFan { .. } => return Err(RuntimeError::UnsupportedModule(node.id)),
            PatchModule::BbLookup { jump_bit, .. } if jump_bit != 0 => {
                // The current graph schema exposes a scalar gate at JUMP.
                // Gate cables carry bit zero only; bus-bit selection requires
                // a separate ByteBus port/publication contract.
                return Err(RuntimeError::UnsupportedParameter(node.id));
            }
            PatchModule::K2000Vast {
                preset,
                mono,
                portamento_keys_s,
                ..
            } => {
                let p = program_for(preset, mono, portamento_keys_s);
                // A zero-capacity pool validates exactly the host's program contract.
                let mut check = MultiChannelPool::<0>::new(48_000.0);
                if check.select_program(0, &p).is_err() {
                    return Err(RuntimeError::InvalidProgram(node.id));
                }
            }
            _ => {}
        }
        if matches!(
            node.module,
            PatchModule::K2000Vast { .. } | PatchModule::PvxVoice { .. }
        ) && g.cables[..usize::from(g.cable_count)].iter().any(|c| {
            c.dest
                == (PatchDest::NodeIn {
                    node_id: node.id,
                    port: 3,
                })
        }) {
            // Current reviewed instrument API is keymap-only; PVX audio input
            // is mono. Do not silently downmix or invent an insert behavior.
            return Err(RuntimeError::UnsupportedConnection(node.id));
        }
    }
    Ok(())
}

#[derive(Clone, Debug, Default)]
struct PickupSlotState {
    buffer: LoopBuffer,
    length_beats: f32,
    prev_rec: bool,
    prev_trig: bool,
    needs_clear: bool,
}

impl PickupSlotState {
    fn mark_reset(&mut self) {
        self.buffer = LoopBuffer::default();
        self.length_beats = 0.0;
        self.prev_rec = false;
        self.prev_trig = false;
        self.needs_clear = true;
    }
}

/// All small state is preallocated. Large stereo spectral rows are supplied
/// by the host as separate storage, allocated during stream/export setup.
pub struct PatchState {
    helix_index: Option<usize>,
    shield_index: Option<usize>,
    graph: PatchGraph,
    input_routing: InputRouting,
    meters: CableMeter,
    sum_lane_returns: [bool; NUM_LANES],
    #[cfg(test)]
    scan_inputs_for_test: bool,
    nodes: [NodeRuntime; MAX_PATCH_NODES],
    prev_out: [PortValues; MAX_PATCH_NODES],
    cur_out: [PortValues; MAX_PATCH_NODES],
    last_pre_voice: PreVoiceOverrides,
    pub telemetry: PatchTelemetry,
    rate: f32,
    tracker_word: u8,
    /// The held shader-return word for `PatchSource::ShaderReturn`; `None` when unrouted.
    shader_return: Option<BusSignal>,
    /// By node index: what each `Plugin` node received this frame, and what the
    /// host's plugin answered. `None` means no plugin ran.
    plugin_cv: [f32; MAX_PATCH_NODES],
    plugin_notes: [PluginNote; MAX_PATCH_NODES],
    plugin_sends: [Option<[f32; 2]>; MAX_PATCH_NODES],
    plugin_returns: [Option<[f32; 2]>; MAX_PATCH_NODES],
    seance_owner: [Option<u16>; MAX_SEANCE_SLOTS],
    k2000_owner: [Option<u16>; MAX_K2000_SLOTS],
    crt_owner: [Option<u16>; MAX_CRT_SLOTS],
    membrane_owner: [Option<u16>; MAX_MEMBRANE_SLOTS],
    ans_owner: [Option<u16>; MAX_ANS_SLOTS],
    kb3_owner: [Option<u16>; MAX_KB3_SLOTS],
    swarm_owner: [Option<u16>; MAX_SWARM_SLOTS],
    pickup_owner: [Option<u16>; MAX_PICKUP_SLOTS],
    delay_owner: [Option<u16>; MAX_DELAY_SLOTS],
    esq1_owner: [Option<u16>; MAX_ESQ1_SLOTS],
    cz5000_owner: [Option<u16>; MAX_CZ5000_SLOTS],
    chorus_owner: [Option<u16>; MAX_CHORUS_SLOTS],
    disorder_owner: [Option<u16>; MAX_DISORDER_SLOTS],
    ion_filter_owner: [Option<u16>; MAX_ION_FILTER_SLOTS],
    kinetic_owner: [Option<u16>; 1],
    kinetic: crate::kinetic::Engine,
    cathedral_owner: [Option<u16>; 1],
    waveset_owner: [Option<u16>; 1],
    tau_owner: [Option<u16>; 1],
    aggregate_owner: [Option<u16>; MAX_AGGREGATE_SLOTS],
    coda_vowel_owner: [Option<u16>; MAX_CODA_VOWEL_SLOTS],
    k2000_pool: [K2000SlotState; MAX_K2000_SLOTS],
    crt_pool: [CrtSpeaker; MAX_CRT_SLOTS],
    membrane_pool: [MembraneVoice; MAX_MEMBRANE_SLOTS],
    ans_pool: [MurzinAnsVoice; MAX_ANS_SLOTS],
    kb3_pool: [Kb3SlotState; MAX_KB3_SLOTS],
    swarm_pool: [AquiferSwarmVoice; MAX_SWARM_SLOTS],
    pickup_pool: [PickupSlotState; MAX_PICKUP_SLOTS],
    delay_pool: [DelayState; MAX_DELAY_SLOTS],
    delay_epoch: u64,
    esq1_pool: [Esq1PolySynth; MAX_ESQ1_SLOTS],
    cz5000_pool: [Cz5000Synth; MAX_CZ5000_SLOTS],
    chorus_pool: [Mn3209Chorus; MAX_CHORUS_SLOTS],
    disorder_pool: [DisorderResonator; MAX_DISORDER_SLOTS],
    ion_filter_pool: [crate::ion_patch::StereoFilter; MAX_ION_FILTER_SLOTS],
    cathedral: crate::cartridge::cathedral::Rack,
    waveset: crate::waveset::Waveset,
    tau: crate::aggregate::tau::Tau,
    aggregate_pool: [crate::aggregate::Bank; MAX_AGGREGATE_SLOTS],
    coda_vowel_pool: [CodaVowel; MAX_CODA_VOWEL_SLOTS],
}

fn reconcile_owners<const N: usize>(
    owners: &mut [Option<u16>; N],
    next: &PatchGraph,
    kind: fn(PatchModule) -> bool,
) -> [bool; N] {
    let mut reset = [false; N];
    for i in 0..N {
        if owners[i].is_some_and(|id| {
            !next
                .node_index(id)
                .is_some_and(|j| kind(next.nodes[j].module))
        }) {
            owners[i] = None;
            reset[i] = true;
        }
    }
    for node in next.nodes[..usize::from(next.node_count)]
        .iter()
        .filter(|n| kind(n.module))
    {
        if owners.contains(&Some(node.id)) {
            continue;
        }
        if let Some(i) = owners.iter().position(Option::is_none) {
            owners[i] = Some(node.id);
            reset[i] = true;
        }
    }
    reset
}

fn compatible_node_state(old: PatchNodeDef, next: PatchNodeDef) -> bool {
    old.id == next.id
        && core::mem::discriminant(&old.module) == core::mem::discriminant(&next.module)
        // Séance retains spectral reconstruction. Disorder retains only its
        // edge detectors across bypass; its separate body pool is cleared.
        && (old.bypassed == next.bypassed
            // Entering bypass clears the helix. Keep its edge detectors on return.
            || (old.bypassed && matches!(next.module, PatchModule::DoubleHelix { .. }))
            || matches!(next.module, PatchModule::Seance { .. } | PatchModule::DisorderResonator { .. } | PatchModule::CodaVowel { .. }))
}

impl PatchState {
    pub fn kinetic_frame(&self) -> [[u32; 4]; 17] {
        if self.kinetic_owner[0].and_then(|id| self.graph.node_index(id))
            .is_some_and(|i| !self.graph.nodes[i].bypassed) {
            self.kinetic.frame()
        } else {
            [[0; 4]; 17]
        }
    }

    pub fn helix_frame(&self) -> [[f32; 4]; 4] {
        self.helix_index.map_or([[0.; 4]; 4], |i| self.nodes[i].helix.frame())
    }

    /// The first unbypassed Shield in patch order.
    pub fn shield_frame(&self) -> [u32; 4] {
        match self.shield_index.map(|i| (i, self.graph.nodes[i].module)) {
            Some((i, PatchModule::BbShield { flaw, .. })) => self.nodes[i].shield.frame(flaw),
            _ => crate::shield::EMPTY_FRAME,
        }
    }

    /// Drain the current interval on the render thread only.
    pub fn take_cable_activity(&self) -> CableActivity {
        self.meters.0.take()
    }

    /// Build site telemetry only when the host has room to publish a snapshot.
    /// The audio sample loop does not copy the 32-site energy arrays.
    pub fn telemetry_snapshot(&self) -> PatchTelemetry {
        let mut snapshot = self.telemetry;
        snapshot.aggregate_levels = core::array::from_fn(|slot| {
            self.aggregate_owner[slot].map(|id| (id, self.aggregate_pool[slot].levels()))
        });
        snapshot.disorder_snapshots = core::array::from_fn(|slot| {
            self.disorder_owner[slot].map(|node_id| DisorderSnapshot {
                node_id,
                energy: self.disorder_pool[slot].site_energy(),
            })
        });
        snapshot
    }

    /// Read this render pass's Probe outputs. A disabled graph reads as silence.
    pub fn probe_frames(&self, frames: &mut [(u16, [f32; 2])]) -> usize {
        if self.graph.is_empty() { return 0; }
        let nodes = &self.graph.nodes[..usize::from(self.graph.node_count)];
        let mut count = 0;
        for (i, node) in nodes.iter().enumerate() {
            if matches!(node.module, PatchModule::Probe { .. }) {
                let Some(slot) = frames.get_mut(count) else { break; };
                *slot = (node.id, self.cur_out[i].audio[0]);
                count += 1;
            }
        }
        count
    }

    pub fn new(rate: f32) -> Self {
        let mut state = core::mem::MaybeUninit::uninit();
        Self::init(&mut state, rate);
        // SAFETY: init has initialized the entire patch state.
        unsafe { state.assume_init() }
    }

    /// Build the runtime pools in caller-owned storage.
    pub fn init(slot: &mut core::mem::MaybeUninit<Self>, rate: f32) -> &mut Self {
        let rate = if rate.is_finite() {
            rate.clamp(8000.0, 384000.0)
        } else {
            48000.0
        };
        init_fields!(slot, Self {
            helix_index: None,
            shield_index: None,
            graph: PatchGraph::default(),
            input_routing: InputRouting::default(),
            meters: CableMeter::default(),
            sum_lane_returns: [false; NUM_LANES],
            #[cfg(test)]
            scan_inputs_for_test: false,
            nodes => |slot| crate::init::array(slot, |_| NodeRuntime::default()),
            prev_out: [PortValues::default(); MAX_PATCH_NODES],
            cur_out: [PortValues::default(); MAX_PATCH_NODES],
            last_pre_voice: PreVoiceOverrides::default(),
            telemetry: PatchTelemetry {
                sample_rate_hz: rate,
                ..PatchTelemetry::default()
            },
            rate: rate,
            tracker_word: 0,
            shader_return: None,
            plugin_cv: [0.; MAX_PATCH_NODES],
            plugin_notes: [PluginNote::default(); MAX_PATCH_NODES],
            plugin_sends: [None; MAX_PATCH_NODES],
            plugin_returns: [None; MAX_PATCH_NODES],
            seance_owner: [None; MAX_SEANCE_SLOTS],
            k2000_owner: [None; MAX_K2000_SLOTS],
            crt_owner: [None; MAX_CRT_SLOTS],
            membrane_owner: [None; MAX_MEMBRANE_SLOTS],
            ans_owner: [None; MAX_ANS_SLOTS],
            kb3_owner: [None; MAX_KB3_SLOTS],
            swarm_owner: [None; MAX_SWARM_SLOTS],
            pickup_owner: [None; MAX_PICKUP_SLOTS],
            delay_owner: [None; MAX_DELAY_SLOTS],
            esq1_owner: [None; MAX_ESQ1_SLOTS],
            cz5000_owner: [None; MAX_CZ5000_SLOTS],
            chorus_owner: [None; MAX_CHORUS_SLOTS],
            disorder_owner: [None; MAX_DISORDER_SLOTS],
            ion_filter_owner: [None; MAX_ION_FILTER_SLOTS],
            kinetic_owner: [None],
            kinetic: Default::default(),
            cathedral_owner: [None],
            waveset_owner: [None],
            tau_owner: [None],
            aggregate_owner: [None; MAX_AGGREGATE_SLOTS],
            coda_vowel_owner: [None; MAX_CODA_VOWEL_SLOTS],
            k2000_pool => |slot| crate::init::array_with(slot, |slot, _| K2000SlotState::init(slot, rate)),
            crt_pool => |slot| crate::init::array(slot, |_| CrtSpeaker::default()),
            membrane_pool => |slot| crate::init::array(slot, |_| MembraneVoice::default()),
            ans_pool => |slot| crate::init::array(slot, |_| MurzinAnsVoice::default()),
            kb3_pool => |slot| crate::init::array(slot, |_| Kb3SlotState::new(rate)),
            swarm_pool => |slot| crate::init::array(slot, |_| AquiferSwarmVoice::default()),
            pickup_pool => |slot| crate::init::array(slot, |_| PickupSlotState::default()),
            delay_pool => |slot| crate::init::array(slot, |_| DelayState::default()),
            delay_epoch: 0,
            esq1_pool => |slot| crate::init::array(slot, |_| Esq1PolySynth::default()),
            cz5000_pool => |slot| crate::init::array(slot, |_| Cz5000Synth::default()),
            chorus_pool => |slot| crate::init::array(slot, |_| Mn3209Chorus::default()),
            disorder_pool => |slot| crate::init::array(slot, |_| DisorderResonator::default()),
            ion_filter_pool => |slot| crate::init::array(slot, |_| crate::ion_patch::stereo_filter()),
            cathedral => crate::cartridge::cathedral::Rack::init,
            waveset => crate::waveset::Waveset::init,
            tau => crate::aggregate::tau::Tau::init,
            aggregate_pool => |slot| crate::init::array_with(slot, |s, _| crate::aggregate::Bank::init(s)),
            coda_vowel_pool => |slot| crate::init::array_with(slot, |slot, _| CodaVowel::init(slot)),
        })
    }
    pub fn graph(&self) -> &PatchGraph {
        &self.graph
    }
    pub fn set_graph(
        &mut self,
        mut next: PatchGraph,
        rows: &mut [SeanceRow],
    ) -> Result<(), RuntimeError> {
        validate_runtime(&next)?;
        self.plugin_returns.fill(None);
        if rows.len() < MAX_SEANCE_SLOTS * 2 {
            return Err(RuntimeError::Storage);
        }
        if !next.compile() {
            return Err(RuntimeError::Graph);
        }
        // A disabled graph may contain unsupported editor nodes; retain it
        // without allocating runtime ownership or changing tracker audio.
        if next.is_empty() {
            self.helix_index = None;
            self.shield_index = None;
            self.graph = next;
            self.input_routing = InputRouting::default();
            self.seance_owner = [None; MAX_SEANCE_SLOTS];
            self.k2000_owner = [None; MAX_K2000_SLOTS];
            self.crt_owner = [None; MAX_CRT_SLOTS];
            self.membrane_owner = [None; MAX_MEMBRANE_SLOTS];
            self.ans_owner = [None; MAX_ANS_SLOTS];
            self.kb3_owner = [None; MAX_KB3_SLOTS];
            self.swarm_owner = [None; MAX_SWARM_SLOTS];
            self.pickup_owner = [None; MAX_PICKUP_SLOTS];
            self.delay_owner = [None; MAX_DELAY_SLOTS];
            self.esq1_owner = [None; MAX_ESQ1_SLOTS];
            self.cz5000_owner = [None; MAX_CZ5000_SLOTS];
            self.chorus_owner = [None; MAX_CHORUS_SLOTS];
            self.disorder_owner = [None; MAX_DISORDER_SLOTS];
            self.ion_filter_owner = [None; MAX_ION_FILTER_SLOTS];
            self.kinetic_owner = [None];
            self.cathedral_owner = [None];
            self.waveset_owner = [None];
            self.tau_owner = [None];
            self.aggregate_owner = [None; MAX_AGGREGATE_SLOTS];
            self.coda_vowel_owner = [None; MAX_CODA_VOWEL_SLOTS];
            self.reset_transport(rows);
            return Ok(());
        }
        let old = self.graph;
        let mut owners: [Option<PatchNodeDef>; MAX_PATCH_NODES] = core::array::from_fn(|i| {
            if i < usize::from(old.node_count) && !old.is_empty() {
                Some(old.nodes[i])
            } else {
                None
            }
        });
        for i in 0..usize::from(next.node_count) {
            let node = next.nodes[i];
            let compatible = |n: PatchNodeDef| compatible_node_state(n, node);
            if let Some(j) = (i..MAX_PATCH_NODES).find(|&j| owners[j].is_some_and(compatible)) {
                owners.swap(i, j);
                self.nodes.swap(i, j);
                self.prev_out.swap(i, j);
                self.cur_out.swap(i, j);
            } else {
                // Preserve any old state required by a later node before resetting this slot.
                let j = (i..MAX_PATCH_NODES)
                    .find(|&j| {
                        !owners[j].is_some_and(|o| {
                            next.nodes[i + 1..usize::from(next.node_count)]
                                .iter()
                                .any(|&n| compatible_node_state(o, n))
                        })
                    })
                    .expect("bounded graph slots");
                owners.swap(i, j);
                self.nodes.swap(i, j);
                self.prev_out.swap(i, j);
                self.cur_out.swap(i, j);
                self.nodes[i] = NodeRuntime::default();
                self.prev_out[i] = PortValues::default();
                self.cur_out[i] = PortValues::default();
            }
            owners[i] = Some(node);
        }
        for i in usize::from(next.node_count)..MAX_PATCH_NODES {
            self.prev_out[i] = PortValues::default();
            self.cur_out[i] = PortValues::default();
        }
        let sr = reconcile_owners(&mut self.seance_owner, &next, |m| {
            matches!(m, PatchModule::Seance { .. })
        });
        for (i, reset) in sr.into_iter().enumerate() {
            if reset {
                rows[i * 2].reset_all();
                rows[i * 2 + 1].reset_all();
            }
        }
        let kr = reconcile_owners(&mut self.k2000_owner, &next, |m| {
            matches!(m, PatchModule::K2000Vast { .. })
        });
        for (i, reset) in kr.into_iter().enumerate() {
            if let Some(id) = self.k2000_owner[i] {
                let node = next.nodes[next.node_index(id).unwrap()];
                if let PatchModule::K2000Vast {
                    preset,
                    mono,
                    portamento_keys_s,
                    ..
                } = node.module
                {
                    let program = program_for(preset, mono, portamento_keys_s);
                    if reset
                        || self.k2000_pool[i].program != program
                        || old
                            .node_index(id)
                            .is_some_and(|j| old.nodes[j].bypassed != node.bypassed)
                    {
                        self.k2000_pool[i].configure(program);
                    }
                }
            } else if reset {
                self.k2000_pool[i].reset();
            }
        }
        let cr = reconcile_owners(&mut self.crt_owner, &next, |m| {
            matches!(m, PatchModule::CrtSpeaker { .. })
        });
        for (i, reset) in cr.into_iter().enumerate() {
            if reset
                || self.crt_owner[i].is_some_and(|id| {
                    old.node_index(id).is_some_and(|j| {
                        old.nodes[j].bypassed != next.nodes[next.node_index(id).unwrap()].bypassed
                    })
                })
            {
                self.crt_pool[i] = CrtSpeaker::default();
            }
        }
        let mr = reconcile_owners(&mut self.membrane_owner, &next, |m| {
            matches!(m, PatchModule::BesselMembrane { .. })
        });
        for (i, reset) in mr.into_iter().enumerate() {
            if reset
                || self.membrane_owner[i].is_some_and(|id| {
                    old.node_index(id).is_some_and(|j| {
                        old.nodes[j].bypassed != next.nodes[next.node_index(id).unwrap()].bypassed
                    })
                })
            {
                self.membrane_pool[i].reset();
            }
        }
        let ar = reconcile_owners(&mut self.ans_owner, &next, |m| {
            matches!(m, PatchModule::MurzinAns { .. })
        });
        for (i, reset) in ar.into_iter().enumerate() {
            if reset
                || self.ans_owner[i].is_some_and(|id| {
                    old.node_index(id).is_some_and(|j| {
                        old.nodes[j].bypassed != next.nodes[next.node_index(id).unwrap()].bypassed
                    })
                })
            {
                self.ans_pool[i].reset();
            }
        }
        let kr = reconcile_owners(&mut self.kb3_owner, &next, |m| {
            matches!(m, PatchModule::K2600Kb3 { .. })
        });
        for (i, reset) in kr.into_iter().enumerate() {
            if reset
                || self.kb3_owner[i].is_some_and(|id| {
                    old.node_index(id).is_some_and(|j| {
                        old.nodes[j].bypassed != next.nodes[next.node_index(id).unwrap()].bypassed
                    })
                })
            {
                self.kb3_pool[i].reset(self.rate);
            }
        }
        let swr = reconcile_owners(&mut self.swarm_owner, &next, |m| {
            matches!(m, PatchModule::AquiferSwarm { .. })
        });
        for (i, reset) in swr.into_iter().enumerate() {
            if reset
                || self.swarm_owner[i].is_some_and(|id| {
                    old.node_index(id).is_some_and(|j| {
                        old.nodes[j].bypassed != next.nodes[next.node_index(id).unwrap()].bypassed
                    })
                })
            {
                self.swarm_pool[i].reset();
            }
        }
        let pr = reconcile_owners(&mut self.pickup_owner, &next, |m| {
            matches!(m, PatchModule::PickupLooper { .. })
        });
        for (i, reset) in pr.into_iter().enumerate() {
            if reset
                || self.pickup_owner[i].is_some_and(|id| {
                    old.node_index(id).is_some_and(|j| {
                        old.nodes[j].bypassed != next.nodes[next.node_index(id).unwrap()].bypassed
                    })
                })
            {
                self.pickup_pool[i].mark_reset();
            }
        }
        let delay_resets = reconcile_owners(&mut self.delay_owner, &next, |module| {
            matches!(module, PatchModule::Delay { .. })
        });
        for (slot, reset) in delay_resets.into_iter().enumerate() {
            let bypass_changed = self.delay_owner[slot].is_some_and(|id| {
                old.node_index(id).is_some_and(|index| {
                    old.nodes[index].bypassed != next.nodes[next.node_index(id).unwrap()].bypassed
                })
            });
            if reset || bypass_changed {
                self.delay_pool[slot] = DelayState::default();
            }
        }
        let er = reconcile_owners(&mut self.esq1_owner, &next, |m| {
            matches!(m, PatchModule::Esq1Voice { .. })
        });
        for (i, reset) in er.into_iter().enumerate() {
            if reset
                || self.esq1_owner[i].is_some_and(|id| {
                    old.node_index(id).is_some_and(|j| {
                        old.nodes[j].bypassed != next.nodes[next.node_index(id).unwrap()].bypassed
                    })
                })
            {
                self.esq1_pool[i].reset();
            }
        }
        let resets = reconcile_owners(&mut self.cz5000_owner, &next, |m| matches!(m, PatchModule::Cz5000 { .. }));
        for (slot, reassigned) in resets.into_iter().enumerate() {
            let bypass_changed = self.cz5000_owner[slot].is_some_and(|id| old.node_index(id).is_some_and(|index|
                old.nodes[index].bypassed != next.nodes[next.node_index(id).unwrap()].bypassed));
            if reassigned || bypass_changed { self.cz5000_pool[slot].reset(); }
        }
        let resets = reconcile_owners(&mut self.chorus_owner, &next, |m| matches!(m, PatchModule::Mn3209Chorus { .. }));
        for (slot, reassigned) in resets.into_iter().enumerate() {
            let bypass_changed = self.chorus_owner[slot].is_some_and(|id| old.node_index(id).is_some_and(|index|
                old.nodes[index].bypassed != next.nodes[next.node_index(id).unwrap()].bypassed));
            if reassigned || bypass_changed { self.chorus_pool[slot].reset(); }
        }
        let resets = reconcile_owners(&mut self.disorder_owner, &next, |module| {
            matches!(module, PatchModule::DisorderResonator { .. })
        });
        for (slot, reassigned) in resets.into_iter().enumerate() {
            let bypass_changed = self.disorder_owner[slot].is_some_and(|id| {
                old.node_index(id).is_some_and(|index| {
                    old.nodes[index].bypassed != next.nodes[next.node_index(id).unwrap()].bypassed
                })
            });
            if reassigned || bypass_changed { self.disorder_pool[slot].reset(); }
        }
        let resets = reconcile_owners(&mut self.ion_filter_owner, &next, |m| matches!(m, PatchModule::IonFilter { .. }));
        for (slot, reassigned) in resets.into_iter().enumerate() {
            let bypass_changed = self.ion_filter_owner[slot].is_some_and(|id| old.node_index(id).is_some_and(|index|
                old.nodes[index].bypassed != next.nodes[next.node_index(id).unwrap()].bypassed));
            if reassigned || bypass_changed { self.ion_filter_pool[slot].iter_mut().for_each(|f| f.reset()); }
        }
        let [changed] = reconcile_owners(&mut self.kinetic_owner, &next, |m| matches!(m, PatchModule::Kinetic { .. }));
        // Clear on entering bypass. Keep the observed clock level on exit.
        if changed || self.kinetic_owner[0].is_some_and(|id|
            next.node_index(id).is_some_and(|i| next.nodes[i].bypassed)
            && old.node_index(id).is_some_and(|i| !old.nodes[i].bypassed)) {
            self.kinetic = Default::default();
        }
        let [reassigned] = reconcile_owners(&mut self.cathedral_owner, &next, |module| {
            matches!(module, PatchModule::Cathedral { .. })
        });
        if reassigned || self.cathedral_owner[0].is_some_and(|id| old.node_index(id).is_some_and(|i|
            old.nodes[i].bypassed != next.nodes[next.node_index(id).unwrap()].bypassed)) {
            self.cathedral.reset();
        }
        let [reassigned] = reconcile_owners(&mut self.waveset_owner, &next, |module| {
            matches!(module, PatchModule::Waveset { .. })
        });
        if reassigned || self.waveset_owner[0].is_some_and(|id| old.node_index(id).is_some_and(|i|
            old.nodes[i].bypassed != next.nodes[next.node_index(id).unwrap()].bypassed)) {
            self.waveset.reset();
        }
        let [reassigned] = reconcile_owners(&mut self.tau_owner, &next, |module| {
            matches!(module, PatchModule::Tau { .. })
        });
        if reassigned || self.tau_owner[0].is_some_and(|id| old.node_index(id).is_some_and(|i|
            old.nodes[i].bypassed != next.nodes[next.node_index(id).unwrap()].bypassed)) {
            self.tau.reset();
        }
        let resets = reconcile_owners(&mut self.aggregate_owner, &next, |module| {
            matches!(module, PatchModule::Aggregate { .. })
        });
        for (slot, reassigned) in resets.into_iter().enumerate() {
            let bypass_changed = self.aggregate_owner[slot].is_some_and(|id| {
                old.node_index(id).is_some_and(|index| {
                    old.nodes[index].bypassed != next.nodes[next.node_index(id).unwrap()].bypassed
                })
            });
            if reassigned || bypass_changed { self.aggregate_pool[slot].reset(); }
        }
        let resets = reconcile_owners(&mut self.coda_vowel_owner, &next, |module| {
            matches!(module, PatchModule::CodaVowel { .. })
        });
        for (slot, reassigned) in resets.into_iter().enumerate() {
            let bypass_changed = self.coda_vowel_owner[slot].is_some_and(|id| {
                old.node_index(id).is_some_and(|index| {
                    old.nodes[index].bypassed != next.nodes[next.node_index(id).unwrap()].bypassed
                })
            });
            if reassigned || bypass_changed { self.coda_vowel_pool[slot].reset(); }
        }
        // Retain outputs for stable delayed wires; discard previous rail overrides
        // when a graph changes its actual routing or processor configuration.
        let same = old.enabled == next.enabled
            && old.node_count == next.node_count
            && old.cable_count == next.cable_count
            && next.nodes[..usize::from(next.node_count)].iter().all(|n| {
                old.node_index(n.id).is_some_and(|j| {
                    old.nodes[j].module == n.module && old.nodes[j].bypassed == n.bypassed
                })
            })
            && next.cables[..usize::from(next.cable_count)]
                .iter()
                .all(|c| old.cables[..usize::from(old.cable_count)].contains(c));
        if !same {
            self.last_pre_voice = PreVoiceOverrides::default();
        }
        self.input_routing = InputRouting::compile(&next);
        self.sum_lane_returns = core::array::from_fn(|lane| {
            use crate::patchbay::LaneReturnMode;
            match next.lane_return_modes[lane] {
                LaneReturnMode::Sum => true,
                LaneReturnMode::Replace => false,
                LaneReturnMode::Auto => !next.cables[..usize::from(next.cable_count)].iter().any(|cable| {
                    cable.source == PatchSource::LaneAudio(lane as u8)
                        && (matches!(cable.dest, PatchDest::NodeIn { .. })
                            || cable.dest == PatchDest::LaneAudioReturn(lane as u8))
                }),
            }
        });
        self.helix_index = next.nodes[..usize::from(next.node_count)].iter()
            .position(|n| !n.bypassed && matches!(n.module, PatchModule::DoubleHelix { .. }));
        self.shield_index = next.nodes[..usize::from(next.node_count)].iter()
            .position(|n| !n.bypassed && matches!(n.module, PatchModule::BbShield { .. }));
        self.graph = next;
        self.meters.0.set(CableActivity::default());
        self.telemetry = PatchTelemetry {
            sample_rate_hz: self.telemetry.sample_rate_hz,
            ..PatchTelemetry::default()
        };
        Ok(())
    }
    /// Sets the shader return the next frames read; the host calls it every frame.
    pub fn set_shader_return(&mut self, v: Option<BusSignal>) {
        self.shader_return = v;
    }

    /// Sets what the plugin at `node_id` plays in the next frame. Without one,
    /// a `Plugin` node passes its input through.
    pub fn set_plugin_return(&mut self, node_id: u16, frame: Option<[f32; 2]>) {
        if let Some(index) = self.graph.node_index(node_id) {
            self.plugin_returns[index] = frame;
        }
    }

    pub fn plugin_cv(&self, node_id: u16) -> f32 {
        self.graph.node_index(node_id).map_or(0., |i| self.plugin_cv[i])
    }

    /// What the node's note jacks carried in the last frame.
    pub fn plugin_note(&self, node_id: u16) -> PluginNote {
        self.graph.node_index(node_id).map(|i| self.plugin_notes[i]).unwrap_or_default()
    }

    /// Whether a plugin loaded for `node_id` is in use: patched in, not bypassed.
    pub fn plugin_active(&self, node_id: u16) -> bool {
        !self.graph.is_empty() && self.graph.compile_error.is_none()
            && self.graph.node_index(node_id).is_some_and(|i| !self.graph.nodes[i].bypassed)
    }

    /// Input for the plugin at `node_id` from the last frame; silence while the
    /// node is bypassed, held or missing.
    pub fn plugin_send(&self, node_id: u16) -> [f32; 2] {
        self.graph.node_index(node_id).and_then(|i| self.plugin_sends[i]).unwrap_or_default()
    }

    pub fn reset_transport(&mut self, rows: &mut [SeanceRow]) {
        self.last_pre_voice = PreVoiceOverrides::default();
        self.meters.0.set(CableActivity::default());
        self.telemetry = PatchTelemetry {
            sample_rate_hz: self.telemetry.sample_rate_hz,
            ..PatchTelemetry::default()
        };
        self.tracker_word = 0;
        self.shader_return = None;
        for i in 0..MAX_PATCH_NODES {
            self.nodes[i] = NodeRuntime::default();
            self.prev_out[i] = PortValues::default();
            self.cur_out[i] = PortValues::default();
        }
        for row in rows {
            row.reset_all();
        }
        for k in &mut self.k2000_pool {
            k.configure(k.program);
        }
        for c in &mut self.crt_pool {
            c.reset();
        }
        for membrane in &mut self.membrane_pool {
            membrane.reset();
        }
        for ans in &mut self.ans_pool {
            ans.reset();
        }
        for kb3 in &mut self.kb3_pool {
            kb3.reset(self.rate);
        }
        for sw in &mut self.swarm_pool {
            sw.reset();
        }
        self.delay_pool = core::array::from_fn(|_| DelayState::default());
        for pk in &mut self.pickup_pool {
            pk.mark_reset();
        }
        for esq1 in &mut self.esq1_pool {
            esq1.reset();
        }
        for engine in &mut self.cz5000_pool { engine.reset(); }
        for chorus in &mut self.chorus_pool { chorus.reset(); }
        for disorder in &mut self.disorder_pool { disorder.reset(); }
        for filter in self.ion_filter_pool.iter_mut().flatten() { filter.reset(); }
        self.kinetic = Default::default();
        self.cathedral.reset();
        self.waveset.reset();
        self.tau.reset();
        for bank in &mut self.aggregate_pool { bank.reset(); }
        for coda in &mut self.coda_vowel_pool { coda.reset(); }
    }

    /// Eagerly zero any pickup looper slots flagged for reset (call after
    /// `set_graph` / `reset_transport` on the host boundary).
    pub fn clear_pending_loops(&mut self, loop_storage: &mut [[f32; 2]]) {
        let stride = loop_storage.len() / MAX_PICKUP_SLOTS;
        if stride == 0 {
            return;
        }
        for (slot, state) in self.pickup_pool.iter_mut().enumerate() {
            if state.needs_clear {
                let slice = &mut loop_storage[slot * stride..(slot + 1) * stride];
                state.buffer.clear(slice);
                state.needs_clear = false;
            }
        }
    }

    /// Reset one stable node owner, without disturbing adjacent instruments or routing.
    fn reset_node(&mut self, node: usize, rows: &mut [SeanceRow]) {
        let id = self.graph.nodes[node].id;
        self.nodes[node] = NodeRuntime::default();
        self.prev_out[node] = PortValues::default();
        self.cur_out[node] = PortValues::default();
        if let Some(slot) = self.seance_owner.iter().position(|&owner| owner == Some(id)) {
            for row in &mut rows[slot * 2..slot * 2 + 2] { row.reset_all(); }
        }
        if let Some(slot) = self.k2000_owner.iter().position(|&owner| owner == Some(id)) {
            let state = &mut self.k2000_pool[slot];
            state.configure(state.program);
        }
        if let Some(slot) = self.crt_owner.iter().position(|&owner| owner == Some(id)) { self.crt_pool[slot].reset(); }
        if let Some(slot) = self.membrane_owner.iter().position(|&owner| owner == Some(id)) { self.membrane_pool[slot].reset(); }
        if let Some(slot) = self.ans_owner.iter().position(|&owner| owner == Some(id)) { self.ans_pool[slot].reset(); }
        if let Some(slot) = self.kb3_owner.iter().position(|&owner| owner == Some(id)) { self.kb3_pool[slot].reset(self.rate); }
        if let Some(slot) = self.swarm_owner.iter().position(|&owner| owner == Some(id)) { self.swarm_pool[slot].reset(); }
        if let Some(slot) = self.pickup_owner.iter().position(|&owner| owner == Some(id)) { self.pickup_pool[slot].mark_reset(); }
        if let Some(slot) = self.delay_owner.iter().position(|&owner| owner == Some(id)) {
            self.delay_pool[slot] = DelayState::default();
        }
        if let Some(slot) = self.esq1_owner.iter().position(|&owner| owner == Some(id)) { self.esq1_pool[slot].reset(); }
        if let Some(slot) = self.cz5000_owner.iter().position(|&owner| owner == Some(id)) { self.cz5000_pool[slot].reset(); }
        if let Some(slot) = self.chorus_owner.iter().position(|&owner| owner == Some(id)) { self.chorus_pool[slot].reset(); }
        if let Some(slot) = self.disorder_owner.iter().position(|&owner| owner == Some(id)) { self.disorder_pool[slot].reset(); }
        if let Some(slot) = self.ion_filter_owner.iter().position(|&owner| owner == Some(id)) {
            self.ion_filter_pool[slot].iter_mut().for_each(|f| f.reset());
        }
        if self.kinetic_owner[0] == Some(id) { self.kinetic = Default::default(); }
        if self.cathedral_owner[0] == Some(id) { self.cathedral.reset(); }
        if self.waveset_owner[0] == Some(id) { self.waveset.reset(); }
        if self.tau_owner[0] == Some(id) { self.tau.reset(); }
        if let Some(slot) = self.aggregate_owner.iter().position(|&owner| owner == Some(id)) { self.aggregate_pool[slot].reset(); }
        if let Some(slot) = self.coda_vowel_owner.iter().position(|&owner| owner == Some(id)) { self.coda_vowel_pool[slot].reset(); }
    }

    #[inline]
    pub fn pre_voice(&self) -> PreVoiceOverrides {
        if self.graph.is_empty() || self.graph.compile_error.is_some() {
            PreVoiceOverrides::default()
        } else {
            self.last_pre_voice
        }
    }

    fn input_connections(&self, node: usize, port: u8, kind: SignalKind) -> Option<InputConnections<'_>> {
        let accepts = |actual| actual == Some(kind)
            || (kind == SignalKind::Cv && actual == Some(SignalKind::Gate));
        #[cfg(test)]
        if self.scan_inputs_for_test {
            let definition = self.graph.nodes[node];
            if !accepts(definition.module.input_ports().get(usize::from(port)).map(|entry| entry.1)) {
                return None;
            }
            return Some(InputConnections::Scanned {
                graph: &self.graph, node_id: definition.id, port, next: 0,
            });
        }
        let range = self.input_routing.ports[node].get(usize::from(port))?;
        if !accepts(range.kind) {
            return None;
        }
        let start = usize::from(range.start);
        let end = start + usize::from(range.len);
        Some(InputConnections::Compiled(self.input_routing.connections[start..end].iter()))
    }

    fn input_node_values(&self, input: InputConnection) -> Option<(&PatchModule, &PortValues)> {
        let index = usize::from(input.node_index?);
        let values = if input.delayed { &self.prev_out[index] } else { &self.cur_out[index] };
        Some((&self.graph.nodes[index].module, values))
    }

    fn read_audio_input(
        &self, align: &mut impl FnMut(usize, [f32; 2]) -> [f32; 2], node: usize, port: u8, cv: &CvFrame, clock_high: bool,
        lanes: &[[f32; 2]; NUM_LANES], kit: [f32; 2],
    ) -> Option<[f32; 2]> {
        let mut sum = [0.0; 2];
        let mut any = false;
        for input in self.input_connections(node, port, SignalKind::Audio)? {
            any = true;
            let pair = match input.source {
                PatchSource::LaneAudio(lane) => lanes.get(usize::from(lane)).copied().unwrap_or_default(),
                PatchSource::KitAudio => kit,
                PatchSource::NodeOut { port, .. } => self.input_node_values(input)
                    .map_or([0.0; 2], |(module, values)| Self::source_as_audio(module, values, port)),
                other => {
                    let value = Self::tracker_scalar(other, cv, clock_high) * 0.2;
                    [value, value]
                }
            };
            // A Free processor or a plugin can keep running while a Composition source is
            // paused. Fade that boundary as audio, while retaining unscaled
            // internal wires between Composition nodes for exact resumption.
            let gain = if self.graph.nodes[node].run_mode == RunMode::Free || matches!(self.graph.nodes[node].module, PatchModule::Plugin) {
                input.node_index.filter(|&source| self.graph.nodes[usize::from(source)].run_mode == RunMode::Composition)
                    .map_or(1.0, |source| self.nodes[usize::from(source)].run_gain)
            } else { 1.0 };
            let pair = align(input.cable as usize, pair);
            self.meters.audio(input.cable as usize, pair, gain);
            if gain == 1.0 {
                sum[0] += pair[0];
                sum[1] += pair[1];
            } else {
                sum[0] += pair[0] * gain;
                sum[1] += pair[1] * gain;
            }
        }
        any.then_some(sum)
    }

    fn read_cv_input(
        &self, node: usize, port: u8, cv: &CvFrame, clock_high: bool,
        lanes: &[[f32; 2]; NUM_LANES], kit: [f32; 2],
    ) -> Option<f32> {
        let mut sum = 0.0;
        let mut any = false;
        for input in self.input_connections(node, port, SignalKind::Cv)? {
            any = true;
            let value = match input.source {
                PatchSource::NodeOut { port, .. } => self.input_node_values(input)
                    .map_or(0.0, |(module, values)| Self::source_as_cv(module, values, port)),
                PatchSource::LaneAudio(lane) => {
                    let pair = lanes.get(usize::from(lane)).copied().unwrap_or_default();
                    2.5 * (pair[0] + pair[1])
                }
                PatchSource::KitAudio => 2.5 * (kit[0] + kit[1]),
                other => Self::tracker_scalar(other, cv, clock_high),
            };
            let active = if input.gate { value >= 1.0 } else { value.abs() >= 0.001 };
            self.meters.observe(input.cable as usize, active, false);
            sum += value;
        }
        any.then_some(sum)
    }

    fn read_bus_input(
        &self, node: usize, port: u8, cv: &CvFrame, clock_high: bool,
        tracker_bus: Option<BusSignal>,
    ) -> Option<BusSignal> {
        // Bus inputs keep their first connected cable, including a present
        // zero word or an unclocked source; later connections cannot replace it.
        let input = self.input_connections(node, port, SignalKind::ByteBus)?.next()?;
        let bus = match input.source {
            PatchSource::TrackerByteBus => tracker_bus,
            PatchSource::ShaderReturn => self.shader_return,
            PatchSource::NodeOut { port, .. } => self.input_node_values(input)
                .and_then(|(module, values)| Self::source_as_bus(module, values, port)),
            other => {
                let value = Self::tracker_scalar(other, cv, clock_high);
                Some(BusSignal::unclocked(u8::from(value >= 1.0)))
            }
        };
        self.meters.bus(input.cable as usize, bus);
        bus
    }

    fn gate_retrigger(&self, node: usize, cv: &CvFrame) -> bool {
        #[cfg(test)]
        if self.scan_inputs_for_test {
            let definition = self.graph.nodes[node];
            return trigger_port(definition.module).is_some_and(|port| {
                self.graph.cables[..usize::from(self.graph.cable_count)].iter().any(|cable| {
                    cable.dest == (PatchDest::NodeIn { node_id: definition.id, port })
                        && matches!(cable.source, PatchSource::LaneGate(lane)
                            if cv.retrigger_mask & (1 << lane) != 0)
                })
            });
        }
        self.input_routing.retrigger_lanes[node] & cv.retrigger_mask != 0
    }

    #[allow(clippy::too_many_arguments)]
    pub fn step_frame(
        &mut self,
        cv: &CvFrame,
        bpm: f64,
        sample_rate: f32,
        lane_audio: &mut [[f32; 2]; NUM_LANES],
        kit_audio: [f32; 2],
        sample_bank: &SampleBank,
        extended_sampler: Option<&dyn ExtendedMemory>,
        rows: &mut [SeanceRow],
    ) -> [f32; 2] {
        self.step_frame_with_loop(
            cv,
            bpm,
            sample_rate,
            lane_audio,
            kit_audio,
            sample_bank,
            extended_sampler,
            rows,
            &mut [],
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn step_frame_with_loop(
        &mut self,
        cv: &CvFrame,
        bpm: f64,
        sample_rate: f32,
        lane_audio: &mut [[f32; 2]; NUM_LANES],
        kit_audio: [f32; 2],
        sample_bank: &SampleBank,
        extended_sampler: Option<&dyn ExtendedMemory>,
        rows: &mut [SeanceRow],
        loop_storage: &mut [[f32; 2]],
    ) -> [f32; 2] {
        self.step_frame_with_loop_and_morph(cv, bpm, sample_rate, lane_audio, kit_audio,
            sample_bank, extended_sampler, rows, loop_storage, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn step_frame_with_loop_and_morph(
        &mut self,
        cv: &CvFrame,
        bpm: f64,
        sample_rate: f32,
        lane_audio: &mut [[f32; 2]; NUM_LANES],
        kit_audio: [f32; 2],
        sample_bank: &SampleBank,
        extended_sampler: Option<&dyn ExtendedMemory>,
        rows: &mut [SeanceRow],
        loop_storage: &mut [[f32; 2]],
        morph: leviathan_core::morph_compiled::MorphInput<'_>,
    ) -> [f32; 2] {
        self.step_frame_with_memory(cv, bpm, sample_rate, lane_audio, kit_audio,
            sample_bank, extended_sampler, rows, loop_storage, morph, None)
    }

    /// Without Delay storage: Delay nodes pass nothing. Hosts that own Delay
    /// lines call `step_frame_with_storage_and_memory`.
    #[allow(clippy::too_many_arguments)]
    pub fn step_frame_with_memory(
        &mut self,
        cv: &CvFrame,
        bpm: f64,
        sample_rate: f32,
        lane_audio: &mut [[f32; 2]; NUM_LANES],
        kit_audio: [f32; 2],
        sample_bank: &SampleBank,
        extended_sampler: Option<&dyn ExtendedMemory>,
        rows: &mut [SeanceRow],
        loop_storage: &mut [[f32; 2]],
        morph: leviathan_core::morph_compiled::MorphInput<'_>,
        memory: Option<&dyn crate::droid_memory_bank::Host>,
    ) -> [f32; 2] {
        self.step_frame_with_storage_and_memory(cv, bpm, sample_rate, lane_audio, kit_audio,
            sample_bank, extended_sampler, rows, loop_storage, &mut [], morph, memory, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn step_frame_with_storage_and_morph(
        &mut self,
        cv: &CvFrame,
        bpm: f64,
        sample_rate: f32,
        lane_audio: &mut [[f32; 2]; NUM_LANES],
        kit_audio: [f32; 2],
        sample_bank: &SampleBank,
        extended_sampler: Option<&dyn ExtendedMemory>,
        rows: &mut [SeanceRow],
        loop_storage: &mut [[f32; 2]],
        delay_storage: &mut [[f32; 2]],
        morph: leviathan_core::morph_compiled::MorphInput<'_>,
    ) -> [f32; 2] {
        self.step_frame_with_storage_and_memory(cv, bpm, sample_rate, lane_audio, kit_audio,
            sample_bank, extended_sampler, rows, loop_storage, delay_storage, morph, None, None)
    }

    /// One frame with every caller-owned store: looper slots, Delay lines and
    /// the Droid memory bank.
    #[allow(clippy::too_many_arguments)]
    pub fn step_frame_with_storage_and_memory(
        &mut self,
        cv: &CvFrame,
        bpm: f64,
        sample_rate: f32,
        lane_audio: &mut [[f32; 2]; NUM_LANES],
        kit_audio: [f32; 2],
        sample_bank: &SampleBank,
        extended_sampler: Option<&dyn ExtendedMemory>,
        rows: &mut [SeanceRow],
        loop_storage: &mut [[f32; 2]],
        delay_storage: &mut [[f32; 2]],
        morph: leviathan_core::morph_compiled::MorphInput<'_>,
        memory: Option<&dyn crate::droid_memory_bank::Host>,
        canvas: Option<&dyn crate::spectral_canvas::SpectralCanvasHost>,
    ) -> [f32; 2] {
        self.step_frame_aligned(cv, bpm, sample_rate, lane_audio, kit_audio, sample_bank,
            extended_sampler, rows, loop_storage, delay_storage, morph, memory, canvas, |_, pair| pair)
    }

    /// Let the host align each audio cable before summing. Implicit mixer dry
    /// inputs occupy the indices MAX_PATCH_CABLES + lane. No control delays.
    #[allow(clippy::too_many_arguments)]
    pub fn step_frame_aligned(
        &mut self,
        cv: &CvFrame,
        bpm: f64,
        sample_rate: f32,
        lane_audio: &mut [[f32; 2]; NUM_LANES],
        kit_audio: [f32; 2],
        sample_bank: &SampleBank,
        extended_sampler: Option<&dyn ExtendedMemory>,
        rows: &mut [SeanceRow],
        loop_storage: &mut [[f32; 2]],
        delay_storage: &mut [[f32; 2]],
        morph: leviathan_core::morph_compiled::MorphInput<'_>,
        memory: Option<&dyn crate::droid_memory_bank::Host>,
        canvas: Option<&dyn crate::spectral_canvas::SpectralCanvasHost>,
        mut align: impl FnMut(usize, [f32; 2]) -> [f32; 2],
    ) -> [f32; 2] {
        let sr = if sample_rate.is_finite() && sample_rate >= 8000.0_f32 {
            sample_rate
        } else {
            48_000.0_f32
        };
        self.plugin_cv = [0.; MAX_PATCH_NODES];
        self.plugin_notes = [PluginNote::default(); MAX_PATCH_NODES];
        self.plugin_sends = [None; MAX_PATCH_NODES];
        self.telemetry.sample_rate_hz = sr;
        if self.graph.is_empty() || self.graph.compile_error.is_some() {
            self.last_pre_voice = PreVoiceOverrides::default();
            return [0.0_f32; 2];
        }

        if rows.len() < MAX_SEANCE_SLOTS * 2 {
            return [0.0; 2];
        }
        let n_nodes = usize::from(self.graph.node_count).min(MAX_PATCH_NODES);
        let n_cables = usize::from(self.graph.cable_count).min(MAX_PATCH_CABLES);

        // Pausing and the offline tail keep the epoch. MIDI Start and other
        // transport restarts invalidate each line without clearing large slices.
        if self.delay_epoch != cv.transport_epoch {
            self.delay_epoch = cv.transport_epoch;
            self.delay_pool = core::array::from_fn(|_| DelayState::default());
        }
        let transport_clk_high = cv.run_v > 2.5 && cv.clock_v > 2.5_f32;

        if cv.run_v > 2.5 {
            self.tracker_word = cv.bytebus_v[..8]
                .iter()
                .enumerate()
                .fold(0u8, |w, (bit, &v)| w | (u8::from(v > 5.0_f32) << bit));
        }
        // Stopping transport does not unplug the rail. Keep its held word and
        // clock ownership so Auto nodes do not fall back to their oscillators.
        let tracker_bus = Some(BusSignal::clocked(
            self.tracker_word,
            cv.run_v > 2.5 && cv.bytebus_v[8] > 5.0,
        ));

        self.telemetry.active_nodes = n_nodes as u8;
        self.telemetry.otis_capture_recording = false;
        self.telemetry.swarm_snapshot = None;

        for step_pos in 0..n_nodes {
            let ni = usize::from(self.graph.exec_order[step_pos]);
            if ni >= n_nodes {
                continue;
            }
            let mut def = self.graph.nodes[ni];
            if matches!(def.module, PatchModule::Probe { .. } | PatchModule::Delay { .. }) {
                def.run_mode = RunMode::Free;
            }
            // Resolve the chord first so a course lock or morph always acts on
            // the recalled tuning, independently of the tracker column order.
            if let PatchModule::Cathedral { params } = &mut def.module {
                use crate::cartridge::cathedral::{lookup, VOICING};
                let target = leviathan_core::control::ControlTarget::Patch {
                    node: def.id, parameter: VOICING,
                };
                let s = &mut params.settings;
                let position = crate::control::resolve_scalar(
                    s.voicing, target, &cv.controls, morph.map(|m| m.0), morph.map_or(0.0, |m| m.1),
                );
                s.chord = lookup(&self.graph.voicings, s.chord, position);
            }
            let overlay = crate::control::patch_overlay_with_morph(def.module, def.id, &cv.controls, morph);
            def.module = overlay.module;
            if overlay.reset { self.reset_node(ni, rows); }
            if overlay.trigger { self.nodes[ni].control_excitation = 64; }
            if overlay.trigger && matches!(def.module, PatchModule::MurzinAns { .. }) {
                if let Some(slot) = self.ans_owner.iter().position(|&owner| owner == Some(def.id)) {
                    self.ans_pool[slot].trigger_scan();
                }
            }
            // A scored process follows transport even if the underlying patch
            // normally runs free. No clip leaves the original patch untouched.
            if !def.bypassed && !cv.processes.clips.empty() {
                use leviathan_core::process::{Instrument, Mode, Sweep};
                let clips = cv.processes.clips;
                let clip = match def.module {
                    PatchModule::Kinetic { .. } => clips.get(Instrument::Kinetic, def.id),
                    PatchModule::DoubleHelix { .. } => clips.get(Instrument::Helix, def.id),
                    _ => None,
                };
                if let Some(clip) = clip {
                    def.run_mode = RunMode::Composition;
                    let restart = cv.processes.restart(clip);
                    let seed = if clip.mode == Mode::Stop { 0 } else { clip.seed };
                    let value = clip.value(cv.scene_phase);
                    match &mut def.module {
                        PatchModule::Kinetic { params } => {
                            if restart { self.kinetic.restart(seed); }
                            match clip.sweep {
                                Sweep::Drive => params.drive = value,
                                Sweep::Coupling => params.coupling = value,
                                Sweep::Damping => params.damping = value,
                                _ => {}
                            }
                        }
                        PatchModule::DoubleHelix { params } => {
                            if restart { self.nodes[ni].helix.restart(seed); }
                            match clip.sweep {
                                Sweep::Reach => params.reach = value,
                                Sweep::Rotation => params.rotation = value,
                                Sweep::Coupling => params.coupling = value,
                                _ => {}
                            }
                        }
                        _ => {}
                    }
                    if restart { self.nodes[ni].held_output = PortValues::default(); }
                    if matches!(clip.mode, Mode::Freeze | Mode::Stop) {
                        // Keep continuous outputs on Freeze. Never sustain a DC
                        // audio sample or replay a gate or ByteBus clock.
                        let [clk, rst] = [0, 1].map(|port|
                            self.read_cv_input(ni, port, cv, transport_clk_high, lane_audio, kit_audio));
                        let rt = &mut self.nodes[ni];
                        if matches!(def.module, PatchModule::Kinetic { .. }) {
                            self.kinetic.observe(clk, rst);
                        } else {
                            rt.helix.observe(clk, rst);
                        }
                        let mut held = PortValues::default();
                        if clip.mode == Mode::Freeze {
                            held.cv = rt.held_output.cv;
                            held.bus = rt.held_output.bus;
                            for bus in held.bus.iter_mut().flatten() { bus.clk = false; }
                        }
                        rt.held_output = held;
                        self.cur_out[ni] = held;
                        self.telemetry.node_rms_peak[ni] = 0.;
                        self.telemetry.node_bus_words[ni] = held.bus.iter().flatten().next().map(|b| b.word);
                        continue;
                    }
                }
            }
            let fade_step = 1.0 / (sr * 0.004).max(1.0);
            // A plugin cannot be frozen mid-block, so let its tail ring out instead.
            let holds = !matches!(def.module, PatchModule::Plugin);
            if def.run_mode == RunMode::Composition && cv.run_v <= 2.5 && holds {
                if matches!(def.module, PatchModule::DisorderResonator { .. })
                    && (overlay.reset || def.bypassed)
                {
                    // Reset and bypass discard excitation, even during pause.
                    // Consume their held input levels before the frozen-state
                    // return so resuming cannot defer a Strike or Reset edge.
                    let strike = self.read_cv_input(ni, 1, cv, transport_clk_high, lane_audio, kit_audio);
                    let reset = self.read_cv_input(ni, 8, cv, transport_clk_high, lane_audio, kit_audio);
                    self.nodes[ni].disorder_trig.step(strike.unwrap_or(0.0));
                    self.nodes[ni].disorder_reset.step(reset.unwrap_or(0.0));
                }
                if matches!(def.module, PatchModule::CodaVowel { .. })
                    && (overlay.reset || def.bypassed)
                {
                    let strike = self.read_cv_input(ni, 1, cv, transport_clk_high, lane_audio, kit_audio);
                    let reset = self.read_cv_input(ni, 7, cv, transport_clk_high, lane_audio, kit_audio);
                    self.nodes[ni].coda_trig.step(strike.unwrap_or(0.0));
                    self.nodes[ni].coda_reset.step(reset.unwrap_or(0.0));
                }
                if matches!(def.module, PatchModule::Kinetic { .. } | PatchModule::DoubleHelix { .. }) {
                    let [clk, rst] = [0, 1].map(|port| self.read_cv_input(ni, port, cv, transport_clk_high, lane_audio, kit_audio));
                    if matches!(def.module, PatchModule::Kinetic { .. }) {
                        self.kinetic.observe(clk, rst);
                    } else {
                        self.nodes[ni].helix.observe(clk, rst);
                    }
                }
                let rt = &mut self.nodes[ni];
                rt.run_gain = (rt.run_gain - fade_step).max(0.0);
                let held = rt.held_output;
                // Keep feedback wires intact. The pause fade belongs to external
                // audio returns, not the closed-loop simulation state.
                self.cur_out[ni] = held;
                self.telemetry.node_rms_peak[ni] = held.audio[0][0].abs().max(held.audio[0][1].abs()) * rt.run_gain;
                self.telemetry.node_bus_words[ni] = held.bus.iter().flatten().next().map(|bus| bus.word);
                if matches!(def.module, PatchModule::AquiferSwarm { .. }) {
                    if let Some(slot) = self.swarm_owner.iter().position(|&owner| owner == Some(def.id)) {
                        if slot == 0 { self.telemetry.swarm_snapshot = Some(self.swarm_pool[slot].snapshot()); }
                    }
                }
                continue;
            }
            let mut out = PortValues::default();

            let in_a = self.read_audio_input(&mut align, ni, 0, cv, transport_clk_high, lane_audio, kit_audio);
            let in_b = self.read_audio_input(&mut align, ni, 1, cv, transport_clk_high, lane_audio, kit_audio);
            let mixer_inputs = if matches!(def.module, PatchModule::Mixer { .. }) {
                [
                    in_a,
                    in_b,
                    self.read_audio_input(&mut align, ni, 2, cv, transport_clk_high, lane_audio, kit_audio),
                    self.read_audio_input(&mut align, ni, 3, cv, transport_clk_high, lane_audio, kit_audio),
                ]
            } else {
                [None; 4]
            };
            let cv0 = self.read_cv_input(ni, 0, cv, transport_clk_high, lane_audio, kit_audio);
            let cv1 = self.read_cv_input(ni, 1, cv, transport_clk_high, lane_audio, kit_audio);
            let cv2 = self.read_cv_input(ni, 2, cv, transport_clk_high, lane_audio, kit_audio);
            let cv3 = self.read_cv_input(ni, 3, cv, transport_clk_high, lane_audio, kit_audio);
            let cv4 = self.read_cv_input(ni, 4, cv, transport_clk_high, lane_audio, kit_audio);
            let cv5 = self.read_cv_input(ni, 5, cv, transport_clk_high, lane_audio, kit_audio);
            let bus0 = self.read_bus_input(ni, 0, cv, transport_clk_high, tracker_bus);
            let bus1 = self.read_bus_input(ni, 1, cv, transport_clk_high, tracker_bus);
            let bus2 = self.read_bus_input(ni, 2, cv, transport_clk_high, tracker_bus);
            let bus3 = self.read_bus_input(ni, 3, cv, transport_clk_high, tracker_bus);
            let bus4 = self.read_bus_input(ni, 4, cv, transport_clk_high, tracker_bus);
            let bus5 = self.read_bus_input(ni, 5, cv, transport_clk_high, tracker_bus);
            let (disorder_input, disorder_cv) = if matches!(def.module, PatchModule::DisorderResonator { .. }) {
                (
                    self.read_audio_input(&mut align, ni, 2, cv, transport_clk_high, lane_audio, kit_audio),
                    core::array::from_fn::<_, 3, _>(|index| {
                        self.read_cv_input(ni, 6 + index as u8, cv, transport_clk_high, lane_audio, kit_audio)
                    }),
                )
            } else {
                (None, [None; 3])
            };
            let cathedral_cv = if matches!(def.module, PatchModule::Cathedral { .. }) {
                core::array::from_fn::<_, 3, _>(|i| {
                    self.read_cv_input(ni, 6 + i as u8, cv, transport_clk_high, lane_audio, kit_audio)
                        .unwrap_or_default()
                })
            } else { [0.0; 3] };
            let shield_reset = if matches!(def.module, PatchModule::BbShield { .. }) {
                self.read_cv_input(ni, 6, cv, transport_clk_high, lane_audio, kit_audio)
            } else {
                None
            };
            let gendyn_reset = if matches!(def.module, PatchModule::Gendyn { .. }) {
                self.read_cv_input(ni, 6, cv, transport_clk_high, lane_audio, kit_audio)
            } else { None };
            let (coda_input, coda_cv) = if matches!(def.module, PatchModule::CodaVowel { .. }) {
                (
                    self.read_audio_input(&mut align, ni, 2, cv, transport_clk_high, lane_audio, kit_audio),
                    core::array::from_fn::<_, 3, _>(|index| {
                        self.read_cv_input(ni, 6 + index as u8, cv, transport_clk_high, lane_audio, kit_audio)
                    }),
                )
            } else {
                (None, [None; 3])
            };

            if def.bypassed && !matches!(def.module, PatchModule::Seance { .. }) {
                for (port, (_, kind)) in def.module.output_ports().iter().enumerate() {
                    match kind {
                        SignalKind::Audio if port < out.audio.len() => {
                            // A wet-only chorus return must stay silent during
                            // bypass; forwarding dry there doubles a parallel
                            // dry path. Other modules retain their bypass rule.
                            if port == 0 || !matches!(def.module, PatchModule::Mn3209Chorus { .. } | PatchModule::Cathedral { .. }) {
                                out.audio[port] = in_a.unwrap_or([0.0; 2]);
                            }
                        }
                        SignalKind::ByteBus if port < out.bus.len() => out.bus[port] = bus0,
                        _ => {}
                    }
                }
                let rt = &mut self.nodes[ni];
                if matches!(def.module, PatchModule::DoubleHelix { .. }) {
                    rt.helix.observe(cv0, cv1);
                } else if matches!(def.module, PatchModule::Kinetic { .. }) {
                    self.kinetic.observe(cv0, cv1);
                }
                if matches!(def.module, PatchModule::DisorderResonator { .. }) {
                    // Bypass is silent for this instrument. Observe edges while
                    // muted so re-enabling a held gate never invents a strike.
                    rt.disorder_trig.step(cv1.unwrap_or(0.0));
                    rt.disorder_reset.step(disorder_cv[2].unwrap_or(0.0));
                }
                if matches!(def.module, PatchModule::CodaVowel { .. }) {
                    rt.coda_trig.step(cv1.unwrap_or(0.0));
                    rt.coda_reset.step(coda_cv[1].unwrap_or(0.0));
                }
                rt.held_output = out;
                rt.run_gain = if def.run_mode == RunMode::Composition { (rt.run_gain + fade_step).min(1.0) } else { 1.0 };
                self.telemetry.node_bus_words[ni] = out.bus.iter().flatten().next().map(|b| b.word);
                self.telemetry.node_rms_peak[ni] = out.audio[0][0].abs().max(out.audio[0][1].abs()) * rt.run_gain;
                self.cur_out[ni] = out;
                continue;
            }

            let droid_cv: [Option<f32>; 4] = if matches!(def.module, PatchModule::DroidGraph { .. }) {
                core::array::from_fn(|index| {
                    self.read_cv_input(
                        ni, 6 + index as u8, cv, transport_clk_high, lane_audio, kit_audio,
                    )
                })
            } else {
                [None; 4]
            };
            // A tracker note onset can retrigger while its gate stays high.
            // Carry that event separately for directly patched LaneGate rails;
            // node-generated gates retain their ordinary edge semantics.
            let gate_retrigger = self.gate_retrigger(ni, cv);
            let rt = &mut self.nodes[ni];
            let control_excite = f32::from(rt.control_excitation) / 128.0;
            rt.control_excitation = rt.control_excitation.saturating_sub(1);
            match def.module {
                PatchModule::Probe { .. } => out.audio[0] = in_a.unwrap_or([0.0; 2]),
                PatchModule::Drive { mut params } => {
                    params.drive_db = (params.drive_db + 3.6 * cv1.unwrap_or(0.0)).clamp(0.0, 36.0);
                    out.audio[0] = rt.drive.process(in_a.unwrap_or([0.0; 2]), params, sr);
                }
                PatchModule::Vca { gain_db, exponential } => {
                    if gain_db > -60.0 {
                        let cv_gain = cv1.map_or(1.0, |v| {
                            let unit = (v * 0.1).clamp(0.0, 1.0);
                            if exponential { (exp2_f32(unit * 8.0) - 1.0) / 255.0 } else { unit }
                        });
                        if cv_gain > 0.0 {
                            let gain = crate::drive::db_gain(gain_db) * cv_gain;
                            out.audio[0] = in_a.unwrap_or([0.0; 2]).map(|x| x * gain);
                        }
                    }
                }
                PatchModule::Mixer { levels, pans } => {
                    for (input, (level, pan)) in mixer_inputs.into_iter().zip(levels.into_iter().zip(pans)) {
                        if let Some(frame) = input {
                            let balance = [1.0 - pan.max(0.0), 1.0 + pan.min(0.0)];
                            for ch in 0..2 {
                                out.audio[0][ch] += frame[ch] * level * balance[ch];
                            }
                        }
                    }
                }
                PatchModule::Seance {
                    size,
                    seed,
                    mix,
                    slots,
                    release_ms,
                } => {
                    let pair_a = in_a.unwrap_or([0.0_f32; 2]);
                    let has_b = in_b.is_some();
                    let pair_b = in_b.unwrap_or([0.0; 2]);
                    let reset_hi = cv2.unwrap_or(0.0_f32) >= 1.0_f32;
                    let mask_word = bus3.map(|b| b.word);

                    let mut chain = [ExpanderSpec::Bypassed; MAX_ROW_EXPANDERS];
                    let mut static_freeze = false;
                    let mut freeze_drift = 0.0_f32;
                    let mut has_freeze = false;
                    for (slot, sc) in slots.into_iter().enumerate() {
                        let mapped = match sc {
                            // Keep physical slot positions stable when an
                            // earlier expander is disabled or removed.
                            SeanceSlotConfig::Off => ExpanderSpec::Bypassed,
                            SeanceSlotConfig::Freeze { active, drift } => {
                                if !has_freeze || active {
                                    freeze_drift = drift;
                                }
                                has_freeze = true;
                                static_freeze |= active;
                                ExpanderSpec::Bypassed
                            }
                            SeanceSlotConfig::Scramble {
                                range_semitones,
                                hold_frames,
                                phase_diffuse,
                            } => ExpanderSpec::Scramble {
                                range_semitones,
                                hold_frames,
                                phase_diffuse,
                            },
                            SeanceSlotConfig::Cross {
                                mode,
                                depth,
                                smooth,
                            } => ExpanderSpec::Cross {
                                mode,
                                depth,
                                smooth,
                            },
                            SeanceSlotConfig::Wipe { wipe, soft } => {
                                ExpanderSpec::Wipe { wipe, soft }
                            }
                            SeanceSlotConfig::Bridge {
                                thresh_dbfs,
                                hyst_db,
                                slew_ms,
                            } => ExpanderSpec::Bridge {
                                thresh_dbfs,
                                hyst_db,
                                slew_ms,
                                mask_in: mask_word,
                            },
                        };
                        chain[slot] = mapped;
                    }
                    // Arm a saved static freeze after the first audible stereo
                    // input reaches the centre of the analysis window. The
                    // channel pair captures together, even with one side silent.
                    if rt.seance_signal_age > 0 || pair_a.iter().any(|sample| sample.abs() > 1e-7) {
                        rt.seance_signal_age = (rt.seance_signal_age + 1).min(crate::seance::MAX_FFT_SIZE);
                    }
                    let static_freeze = static_freeze && rt.seance_signal_age >= size.samples() / 2;
                    let freeze = overlay.freeze.unwrap_or_else(|| cv4.map_or(static_freeze, |v| v >= 1.0));
                    rt.seance_freeze_seen |= overlay.freeze.is_some();

                    if let Some(i) = self.seance_owner.iter().position(|&id| id == Some(def.id)) {
                        let canvas_image = canvas.and_then(|host| host.image(i));
                        let mut word = 0u8;
                        let mut clk = false;
                        let mut present = false;
                        for ch in 0..2 {
                            let row = &mut rows[i * 2 + ch];
                            row.set_freeze_gate(has_freeze || cv4.is_some() || rt.seance_freeze_seen,
                                freeze, freeze_drift, release_ms);
                            let step = row.step(
                                pair_a[ch],
                                pair_b[ch],
                                reset_hi,
                                sr,
                                SeanceCoreParams {
                                    size,
                                    seed,
                                    // Bypass keeps the same stereo latency as
                                    // MIX=0 and leaves spectral state warm.
                                    mix: if def.bypassed { 0.0 } else { mix },
                                    sidechain_connected: has_b,
                                },
                                &chain[..slots.len()],
                                canvas_image,
                            );
                            out.audio[0][ch] = step.sample;
                            if step.bridge_present {
                                present = true;
                                word |= step.bridge_word;
                                clk |= step.bridge_clk;
                            }
                        }
                        if present {
                            // Keep ACT connected while bypassed so downstream
                            // Auto clocks do not fall back to internal clocks.
                            // Its spectral activity remains muted until enabled.
                            out.bus[1] = Some(if def.bypassed {
                                BusSignal::clocked(0, false)
                            } else {
                                BusSignal::clocked(word, clk)
                            });
                        }
                    }
                }
                PatchModule::BbRegister {
                    seed,
                    source,
                    rate_hz,
                } => {
                    let b =
                        rt.reg
                            .step(bus0, seed, source, rate_hz, sr, cv1, cv2.unwrap_or(0.0_f32));
                    out.bus[0] = Some(b);
                }
                PatchModule::BbConverter { params } => {
                    let sig_v = in_a.map_or(0.0_f32, |p| 2.5_f32 * (p[0] + p[1]));
                    let (adc_bus, dac_v, _) = rt.conv.step(sig_v, bus1, cv2, params);
                    out.bus[0] = Some(adc_bus);
                    let a = (dac_v * 0.2_f32).clamp(-1.5_f32, 1.5_f32);
                    out.audio[1] = [a, a];
                }
                PatchModule::BbAdapter {
                    params,
                    source,
                    rate_hz,
                } => {
                    let (b, trig, bip_v, lvl_v) = rt.adapt.step(
                        bus0,
                        source,
                        rate_hz,
                        sr,
                        cv1,
                        cv2.unwrap_or(0.0_f32),
                        params,
                    );
                    out.bus[0] = Some(b);
                    let a = (bip_v * 0.2_f32).clamp(-1.5_f32, 1.5_f32);
                    out.audio[1] = [a, a];
                    out.cv[2] = lvl_v;
                    out.gate[3] = trig != 0;
                }
                PatchModule::BbLookup {
                    family,
                    shape,
                    phase,
                    seed,
                    jump_bit,
                } => {
                    let (_, j_edge) = rt.jump_gate.step(cv2.unwrap_or(0.0_f32));
                    if j_edge {
                        rt.jump_steps = rt.jump_steps.wrapping_add(1) & 63;
                    }
                    let addr = if let Some(b) = bus0 {
                        b.word
                    } else if let Some(sig) = in_b {
                        byte_from_bipolar(0.5_f32 * (sig[0] + sig[1]))
                    } else {
                        0x80
                    };
                    let eff_shape =
                        shape + f32::from(rt.jump_steps) + cv3.unwrap_or(0.0_f32) * 6.4_f32;
                    let _ = jump_bit;
                    let w = if bus0.is_some() || in_b.is_some() {
                        eval_lookup(family, eff_shape, phase, seed, addr)
                    } else {
                        // An unpatched address input is neutral, independent
                        // of the selected transfer curve, shape, or phase.
                        0x80
                    };
                    let b = match bus0 {
                        Some(src) => BusSignal {
                            word: w,
                            clocked: src.clocked,
                            clk: src.clk,
                        },
                        None => BusSignal::unclocked(w),
                    };
                    out.bus[0] = Some(b);
                    let a = byte_to_bipolar(w);
                    out.audio[1] = [a, a];
                }
                PatchModule::BbLookup2 {
                    family,
                    shape,
                    b_word,
                } => {
                    let a = bus0.map_or(0, |x| x.word);
                    let b = bus1.map_or(b_word, |x| x.word);
                    let eff_shape = shape + cv2.unwrap_or(0.0_f32) * 6.4_f32;
                    let w = eval_lookup2(family, eff_shape, a, b);
                    let sig = match bus0 {
                        Some(src) => BusSignal {
                            word: w,
                            clocked: src.clocked,
                            clk: src.clk,
                        },
                        None => BusSignal::unclocked(w),
                    };
                    out.bus[0] = Some(sig);
                    let aud = byte_to_bipolar(w);
                    out.audio[1] = [aud, aud];
                }
                PatchModule::BbSwitch {
                    mode,
                    sel_bit,
                    b_word,
                    c_word,
                } => {
                    let a = bus0.map_or(0, |x| x.word);
                    let b = bus1.map_or(b_word, |x| x.word);
                    let c = bus2.map_or(c_word, |x| x.word);
                    let w = eval_switch(mode, sel_bit, a, b, c);
                    let sig = match bus0 {
                        Some(src) => BusSignal {
                            word: w,
                            clocked: src.clocked,
                            clk: src.clk,
                        },
                        None => BusSignal::unclocked(w),
                    };
                    out.bus[0] = Some(sig);
                }
                PatchModule::BbCounter {
                    mode,
                    inc,
                    modulus,
                    seed,
                    source,
                    rate_hz,
                } => {
                    let (b, carry) = rt.cnt.step(
                        mode,
                        inc,
                        modulus,
                        seed,
                        bus0,
                        source,
                        rate_hz,
                        sr,
                        cv1,
                        cv2.unwrap_or(0.0_f32),
                    );
                    out.bus[0] = Some(b);
                    out.gate[1] = carry;
                }
                PatchModule::BbCounter2 {
                    n,
                    d,
                    seed,
                    source,
                    rate_hz,
                } => {
                    let (b, carry, _, _) = rt.cnt2.step(
                        n,
                        d,
                        seed,
                        bus0,
                        source,
                        rate_hz,
                        sr,
                        cv1,
                        cv2.unwrap_or(0.0_f32),
                    );
                    out.bus[0] = Some(b);
                    out.gate[1] = carry;
                }
                PatchModule::BbPipeline {
                    delay,
                    spread,
                    loop_on,
                    source,
                    rate_hz,
                } => {
                    let lp = loop_on || cv1.unwrap_or(0.0_f32) >= 1.0_f32;
                    let b = rt.pipe.step(
                        bus0,
                        delay,
                        spread,
                        lp,
                        source,
                        rate_hz,
                        sr,
                        cv2,
                        cv3.unwrap_or(0.0_f32),
                    );
                    out.bus[0] = Some(b);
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
                    let com_in = in_a.map(|p| 2.5_f32 * (p[0] + p[1]));
                    let mux = [0.0_f32; 32];
                    let (b, com_out, _, eoc) = rt.fan.step(
                        com_in,
                        &mux,
                        bus1,
                        length,
                        count_down,
                        seed,
                        hold_unselected,
                        glitch,
                        source,
                        rate_hz,
                        sr,
                        cv2,
                        cv3.unwrap_or(0.0_f32),
                    );
                    out.bus[0] = Some(b);
                    let a = (com_out * 0.2_f32).clamp(-1.0_f32, 1.0_f32);
                    out.audio[1] = [a, a];
                    out.gate[2] = eoc;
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
                    let lo = rt.lat.step(
                        &steps,
                        jump_mode,
                        dir_h_down,
                        dir_v_down,
                        cv2.unwrap_or(0.0_f32),
                        cv3.unwrap_or(0.0_f32),
                        bus4,
                        slew_a_s,
                        slew_b_s,
                        seed,
                        source,
                        rate_hz,
                        sr,
                        cv0,
                        cv1,
                        cv5.unwrap_or(0.0_f32),
                    );
                    out.cv[0] = lo.cv;
                    out.cv[1] = lo.inv_cv;
                    out.cv[2] = lo.slew_a;
                    out.cv[3] = lo.slew_b;
                    out.bus[4] = Some(lo.bus_out);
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
                    let inj = in_a.map_or(0.0_f32, |p| 2.5_f32 * (p[0] + p[1]));
                    let (b, cv_v, aud_v, gate) = rt.psum.step(
                        mask,
                        bus1,
                        xnor_sense,
                        inj,
                        threshold_v,
                        &weights,
                        hot,
                        seed,
                        source,
                        rate_hz,
                        sr,
                        cv2,
                        cv3.unwrap_or(0.0_f32),
                    );
                    let a = (aud_v * 0.1_f32).clamp(-1.0_f32, 1.0_f32);
                    out.audio[0] = [a, a];
                    out.cv[1] = cv_v;
                    out.bus[2] = Some(b);
                    out.gate[3] = gate;
                }
                PatchModule::BbWheel {
                    loop_length,
                    offset,
                    stride,
                    seed,
                    source,
                    rate_hz,
                } => {
                    let wo = rt.wheel.step(
                        loop_length,
                        offset,
                        stride,
                        cv0.unwrap_or(0.0_f32),
                        seed,
                        source,
                        rate_hz,
                        sr,
                        cv1,
                        cv2.unwrap_or(0.0_f32),
                    );
                    out.bus[0] = Some(wo.loop_bus);
                    out.bus[1] = Some(wo.free_bus);
                    let u_aud = (wo.u_volts * 0.2_f32).clamp(-1.0_f32, 1.0_f32);
                    out.audio[2] = [u_aud, u_aud];
                    out.cv[3] = wo.g_volts;
                    out.gate[4] = wo.loop_gate;
                }
                PatchModule::BbRoulette {
                    f_max_hz,
                    filter_kohm,
                    cap_scale,
                } => {
                    let trk = in_a.map(|p| 2.5_f32 * (p[0] + p[1]));
                    let ro = rt.roul.step(
                        f_max_hz,
                        filter_kohm,
                        cap_scale,
                        trk,
                        cv1,
                        cv2,
                        cv3.unwrap_or(0.0_f32),
                        cv4.unwrap_or(0.0_f32),
                        sr,
                    );
                    out.bus[0] = Some(ro.lo_bus);
                    out.bus[1] = Some(ro.hi_bus);
                    out.bus[2] = Some(ro.result_bus);
                    let v = ro.vco_volts * 0.12_f32;
                    out.audio[3] = [v, v];
                }
                PatchModule::BbShield { root, flaw } => {
                    use crate::bytebus_lab::BusSignal;
                    let clock = cv3.unwrap_or(if bus0.is_some_and(|b| b.clocked && b.clk) { 10.0 } else { 0.0 });
                    let s = &mut rt.shield;
                    s.step(flaw, crate::shield::Inputs {
                        point: cv2.unwrap_or(0.0), clock, cast: cv4.unwrap_or(0.0),
                        flaw: cv5.unwrap_or(0.0), reset: shield_reset.unwrap_or(0.0),
                        buses: [bus0, bus1].map(|b| b.map(|b| b.word)),
                    }, sr);
                    let volts = |semitones: u8| (f32::from(root) + f32::from(semitones) - 60.0) / 12.0;
                    out.gate[0] = s.taps;
                    out.cv[1] = volts(s.pitch);
                    out.cv[2] = volts(s.root);
                    // No words while it listens for the first chart.
                    if s.step.is_some() {
                        out.bus[3] = Some(BusSignal::clocked(s.word(), s.tick));
                        out.bus[4] = Some(BusSignal::clocked(s.judge(), s.start));
                    }
                    out.gate[5] = s.botch();
                    out.gate[6] = s.start;
                }
                PatchModule::BbSigil { path, reverse } => {
                    use crate::bytebus_lab::BusSignal;
                    let clock = cv2.unwrap_or_else(|| if bus0.is_some_and(|b| b.clocked && b.clk) { 10. } else { 0. });
                    let r = &mut rt.sigil;
                    r.step(path, reverse, cv1.unwrap_or(0.), clock, cv3.unwrap_or(0.), bus0.map_or(0, |b| b.word));
                    let bus = |v| Some(BusSignal::clocked(v, r.tower.clock_high()));
                    out.cv[0] = r.tower.pitch;
                    out.bus[1] = bus(r.letter);
                    out.bus[2] = bus(r.tower.address);
                    out.gate[3] = r.tower.start;
                    out.bus[4] = bus(r.cell);
                    out.bus[5] = bus(r.sum);
                }
                PatchModule::BbWatchtower { table, offset } => {
                    use crate::bytebus_lab::BusSignal;
                    let clock = cv2.unwrap_or_else(|| if bus0.is_some_and(|b| b.clocked && b.clk) { 10. } else { 0. });
                    let w = &mut rt.tower;
                    w.step(table, offset, cv1.unwrap_or(0.), clock, cv3.unwrap_or(0.));
                    out.cv[0] = w.pitch;
                    out.bus[1] = bus0.map(|b| BusSignal { word: crate::watchtower::lookup(table, offset, b.word), ..b });
                    out.bus[2] = Some(BusSignal::clocked(w.address, w.clock_high()));
                    out.gate[3] = w.start;
                }
                PatchModule::BbDream { auto } => {
                    out.cv[0] = rt.dream.step(cv0.unwrap_or(0.), [cv1, cv2, cv3, cv4].map(|v| v.unwrap_or(0.)), auto);
                    out.gate[1] = rt.dream.playing;
                }
                PatchModule::Kinetic { params } => {
                    let k = &mut self.kinetic;
                    out.audio[0] = k.step(params, bpm, sr, [cv0, cv1, cv2, cv3, cv4, cv5]);
                    out.cv[1] = k.pitch;
                    out.gate[2] = k.gate;
                    out.cv[3] = k.velocity;
                    out.bus[4] = Some(crate::bytebus_lab::BusSignal::clocked(k.id, k.event));
                }
                PatchModule::DoubleHelix { params } => {
                    let h = &mut rt.helix;
                    out.audio[0] = h.step(params, bpm, sr, [cv0, cv1, cv2, cv3, cv4, cv5]);
                    for (i, strand) in h.strands.iter().enumerate() {
                        out.cv[1 + i * 3] = strand.pitch;
                        out.gate[2 + i * 3] = strand.gate;
                        out.cv[3 + i * 3] = strand.size;
                    }
                    out.bus[7] = Some(crate::bytebus_lab::BusSignal::clocked(h.cursor, h.tick));
                    out.gate[8] = h.tick;
                }
                PatchModule::BbYarrow { seed, mode, coins } => {
                    let y = &mut rt.yarrow;
                    y.step(seed, mode, coins, cv0.unwrap_or(0.), cv1.unwrap_or(0.));
                    for (i, w) in [y.present, y.future, y.change()].into_iter().enumerate() {
                        out.bus[i] = Some(crate::bytebus_lab::BusSignal::clocked(w, y.tick));
                    }
                    out.gate[3] = y.tick && y.change() != 0;
                }
                PatchModule::BbKamea {
                    order,
                    scan,
                    columns,
                    offset,
                    morph,
                    gain,
                } => {
                    let present = bus0.map_or(1, |b| b.word);
                    let banks = rt.kamea.step(
                        crate::oracle::Tone {
                            order,
                            columns,
                            offset,
                            present,
                            future: bus1.map_or(present, |b| b.word),
                            scan: scan + cv4.unwrap_or(0.) * 0.1,
                            pitch: cv2.unwrap_or(0.),
                            morph: cv3.map_or(morph, |v| 1. - v * 0.2),
                        },
                        sr,
                    );
                    let level = gain * (cv5.unwrap_or(10.) * 0.1).clamp(0., 1.);
                    for (i, v) in banks.into_iter().enumerate() {
                        out.audio[i + 1] = [v * level; 2];
                    }
                    out.audio[0] = [banks.iter().sum::<f32>() * level / 3.; 2];
                }
                PatchModule::BbNamagiri {
                    mut params,
                    source,
                    rate_hz,
                } => {
                    if let Some(acv) = cv3 {
                        params.angle_turns += acv * 0.1_f32;
                    }
                    let no = rt.nama.step(
                        params,
                        bus2,
                        source,
                        rate_hz,
                        sr,
                        cv0,
                        cv1.unwrap_or(0.0_f32),
                    );
                    out.cv[0] = no.v_oct;
                    out.gate[1] = no.gate;
                    out.cv[2] = no.vel_v;
                    out.cv[3] = no.real_v;
                    out.cv[4] = no.imag_v;
                    out.cv[5] = no.phase_v;
                    out.cv[6] = no.delta_v;
                    out.gate[7] = no.converged;
                    out.gate[8] = no.eoc;
                    out.bus[9] = Some(no.bus_out);
                }
                PatchModule::K2000Vast { mono, gain, .. } => {
                    if let Some(i) = self.k2000_owner.iter().position(|&id| id == Some(def.id)) {
                        let ks = &mut self.k2000_pool[i];
                        let gate = cv1.unwrap_or(0.0) >= 2.5;
                        let midi =
                            floor_f32((60.0 + cv0.unwrap_or(0.0) * 12.0).clamp(0.0, 127.0) + 0.5)
                                as u8;
                        let next = gate.then_some(midi);
                        let vel = (cv2.unwrap_or(8.0) * 12.7).clamp(1.0, 127.0) as u8;
                        let mut ctl = K2000Controllers::default();
                        ctl.mod_wheel = (cv4.unwrap_or(0.0) * 12.7).clamp(0.0, 127.0) as u8;
                        let _ = ks.pool.set_controllers(0, ctl);
                        if next != ks.note || (gate && gate_retrigger) {
                            if mono && !gate_retrigger && next.is_some() && ks.note.is_some() {
                                // Overlapping key event retains the real MonoProgram glide lifecycle.
                                if let Some(key) = next {
                                    let _ = ks.pool.note_on(0, &ks.program, key, vel);
                                }
                                if let Some(old) = ks.note {
                                    let _ = ks.pool.note_off(0, old, 64);
                                }
                            } else {
                                if let Some(old) = ks.note {
                                    let _ = ks.pool.note_off(0, old, 64);
                                }
                                if let Some(key) = next {
                                    let _ = ks.pool.note_on(0, &ks.program, key, vel);
                                }
                            }
                            ks.note = next;
                        }
                        let pair = ks.pool.render_frame(
                            bus5.map(|b| b.word),
                            Some(sample_bank),
                            extended_sampler,
                        );
                        out.audio[0] = pair.map(|x| flush_denorm(x * gain.clamp(0.0, 2.0)));
                    }
                }
                PatchModule::Es5505Chip { .. } => unreachable!("validated runtime"),
                PatchModule::PvxVoice {
                    wave_mix,
                    cutoff,
                    resonance,
                    drive,
                    bandpass,
                    decay,
                } => {
                    let hz = v_oct_to_hz(cv0.unwrap_or(0.0_f32));
                    let gate = cv1.unwrap_or(0.0_f32) >= 2.5_f32;
                    let trig = (gate && (!rt.pvx_prev_gate || gate_retrigger))
                        .then(|| (cv2.unwrap_or(8.0_f32) * 0.1_f32).clamp(0.05_f32, 1.0_f32));
                    rt.pvx_prev_gate = gate;
                    let eff_cut =
                        (cutoff + cv4.unwrap_or(0.0_f32) * 0.1_f32).clamp(0.0_f32, 1.0_f32);
                    let mode_drive = if bandpass {
                        0.5_f32 + 0.5_f32 * drive.clamp(0.0_f32, 1.0_f32)
                    } else {
                        0.49_f32 * drive.clamp(0.0_f32, 1.0_f32)
                    };
                    let params = [
                        wave_mix.clamp(0.0, 1.0),
                        0.5_f32,
                        0.2_f32,
                        eff_cut,
                        resonance.clamp(0.0, 1.0),
                        mode_drive,
                        0.55_f32,
                        decay.clamp(0.0, 1.0),
                    ];
                    let s = rt.pvx.step(hz, sr, trig, &params, &mut rt.pvx_rng);
                    out.audio[0] = [s, s];
                }
                PatchModule::DroidGraph { mut params } => {
                    let (_, reset) = rt.droid_reset.step(droid_cv[3].unwrap_or(0.0));
                    if reset {
                        rt.droid = crate::droid_graph::Instrument::default();
                        rt.droid_prev_gate = false;
                    }
                    let gate = cv1.unwrap_or(0.0) >= 2.5;
                    let velocity = (cv2.unwrap_or(10.0) * 0.1).clamp(0.0, 1.0);
                    let trigger = (overlay.trigger || (gate && (!rt.droid_prev_gate || gate_retrigger)))
                        .then_some(velocity);
                    rt.droid_prev_gate = gate;
                    // X/Y/Z/W add one normalized unit per 10 V. Phase and
                    // amplitude modulation are bipolar: +/-5 V reaches +/-1.
                    for (value, cv) in params.xyzw.iter_mut().zip([cv3, cv4, cv5, droid_cv[0]]) {
                        *value = (*value + cv.unwrap_or(0.0) * 0.1).clamp(0.0, 1.0);
                    }
                    let phase_mod = (droid_cv[1].unwrap_or(0.0) * 0.2).clamp(-1.0, 1.0);
                    let amp_mod = (droid_cv[2].unwrap_or(0.0) * 0.2).clamp(-1.0, 1.0);
                    let sample = rt.droid.step_host(
                        v_oct_to_hz(cv0.unwrap_or(0.0)), sr, gate, trigger,
                        params, phase_mod, amp_mod, memory, u32::from(def.id),
                    );
                    out.audio[0] = [sample; 2];
                    out.cv[1] = rt.droid.envelope() * 10.0;
                }
                PatchModule::Cz5000 { tone_a, tone_b, perf } => {
                    if let Some(slot) = self.cz5000_owner.iter().position(|&id| id == Some(def.id)) {
                        let gate = if overlay.trigger { Some(10.0) } else { cv0 };
                        let frame = self.cz5000_pool[slot].step_patchbay_event(
                            &tone_a, &tone_b, &perf, gate, cv1, cv2, cv3, cv4,
                            bus5.map(|bus| bus.word), sr, gate_retrigger || overlay.trigger,
                        );
                        out.audio[0] = frame.stereo;
                        out.audio[1] = frame.dry_40k;
                        out.audio[2] = [frame.chip_b_tap; 2];
                    }
                }
                PatchModule::Mn3209Chorus { params } => {
                    if let Some(slot) = self.chorus_owner.iter().position(|&id| id == Some(def.id)) {
                        let (stereo, wet) = self.chorus_pool[slot].step_pair_cv(
                            in_a.unwrap_or([0.0; 2]), &params, sr, cv1, cv2,
                        );
                        out.audio[0] = stereo;
                        out.audio[1] = wet;
                    }
                }
                PatchModule::Cathedral { params } => {
                    let ctl = crate::cartridge::Controls {
                        pitch: cv2.unwrap_or_default(),
                        macros: [cv3.unwrap_or_default(), cv4.unwrap_or_default(), cathedral_cv[0]],
                        bus: bus5.map(|b| b.word), freeze: cathedral_cv[1] >= 1.0,
                        gate: cathedral_cv[2] >= 1.0, strike: overlay.trigger || gate_retrigger,
                    };
                    out.bus[2] = Some(bus5.map_or_else(
                        || BusSignal::unclocked((params.program + 0.5) as u8),
                        |b| BusSignal { word: b.word & 7, ..b },
                    ));
                    (out.audio[0], out.audio[1]) = self.cathedral.process(
                        in_a.unwrap_or_default(), in_b, sr, bpm as f32, &params, ctl,
                    );
                }
                PatchModule::Waveset { params } => {
                    let ctl = crate::aggregate::Controls {
                        pitch: cv2.unwrap_or_default(), morph_cv: cv3.unwrap_or_default(),
                        hold: cv4.unwrap_or_default() >= 1.0,
                        bus: bus5.map_or(0, |b| b.word), strike: overlay.trigger,
                    };
                    let (audio, pulse) = self.waveset.process(
                        in_a.unwrap_or_default(), in_b, sr, &params, ctl,
                    );
                    out.audio[0] = audio;
                    out.gate[1] = pulse > 0.0;
                }
                PatchModule::Tau { params } => {
                    let ctl = crate::aggregate::Controls {
                        pitch: cv2.unwrap_or_default(), morph_cv: cv3.unwrap_or_default(),
                        hold: cv4.unwrap_or_default() >= 1.0,
                        bus: bus5.map_or(0, |b| b.word), strike: overlay.trigger,
                    };
                    (out.audio[0], out.cv[1]) = self.tau.process(
                        in_a.unwrap_or_default(), in_b, sr, &params, ctl,
                    );
                }
                PatchModule::Aggregate { params } => {
                    if let Some(slot) = self.aggregate_owner.iter().position(|&id| id == Some(def.id)) {
                        let controls = crate::aggregate::Controls {
                            pitch: cv2.unwrap_or_default(),
                            morph_cv: cv3.unwrap_or_default(),
                            hold: cv4.unwrap_or_default() >= 1.0,
                            bus: bus5.map_or(0, |b| b.word),
                            strike: overlay.trigger,
                        };
                        let (audio, peak) = self.aggregate_pool[slot].process(
                            in_a.unwrap_or_default(), in_b, sr, &params, controls,
                        );
                        out.audio[0] = audio;
                        out.cv[1] = peak;
                    }
                }
                PatchModule::DisorderResonator { base_hz, mut params } => {
                    if let Some(slot) = self.disorder_owner.iter().position(|&id| id == Some(def.id)) {
                        let (gate, edge) = rt.disorder_trig.step(cv1.unwrap_or(0.0));
                        let (_, reset_edge) = rt.disorder_reset.step(disorder_cv[2].unwrap_or(0.0));
                        let reset = reset_edge || overlay.reset;
                        let engine = &mut self.disorder_pool[slot];
                        if reset {
                            engine.reset();
                        } else {
                            params.coupling = (params.coupling + cv4.unwrap_or(0.0) * 0.1).clamp(0.0, 1.0);
                            params.disorder = (params.disorder + cv5.unwrap_or(0.0) * 0.1).clamp(0.0, 1.0);
                            params.excite_position = (params.excite_position + disorder_cv[0].unwrap_or(0.0) * 0.1).clamp(0.0, 1.0);
                            params.pickup_position = (params.pickup_position + disorder_cv[1].unwrap_or(0.0) * 0.1).clamp(0.0, 1.0);
                            let hz = base_hz * (v_oct_to_hz(cv0.unwrap_or(0.0)) / 261.625_58);
                            let strength = (cv3.unwrap_or(10.0) * 0.1).clamp(0.0, 1.0);
                            out.audio[0] = engine.process(
                                hz, sr, overlay.trigger || edge || (gate && gate_retrigger),
                                strength, disorder_input.unwrap_or([0.0; 2]), &params,
                            );
                        }
                        out.cv[1] = engine.energy().clamp(0.0, 1.0) * 10.0;
                    }
                }
                PatchModule::Parametron { mut params } => {
                    if !matches!(rt.oscillator, OscillatorState::Parametron(..)) {
                        rt.oscillator = OscillatorState::Parametron(Default::default(), Default::default());
                    }
                    let OscillatorState::Parametron(ring, quench) = &mut rt.oscillator else { unreachable!() };
                    if overlay.reset { *ring = Default::default(); }
                    // An unpatched Quench follows the byte's own clock.
                    let clock = cv1.unwrap_or(if bus5.is_some_and(|b| b.clocked && b.clk) { 10.0 } else { 0.0 });
                    let (gate, edge) = quench.step(clock);
                    params.base_hz = (params.base_hz * (v_oct_to_hz(cv2.unwrap_or(0.0)) / 261.625_58)).clamp(20.0, 4000.0);
                    params.drive = (params.drive + cv3.unwrap_or(0.0) * 0.1).clamp(0.0, 1.0);
                    params.vote = (params.vote + cv4.unwrap_or(0.0) * 0.1).clamp(-1.0, 1.0);
                    let excite = in_a.map_or(0.0, |pair| 0.5 * (pair[0] + pair[1]));
                    let frame = ring.step(
                        sr, &params, overlay.trigger || edge || (gate && gate_retrigger),
                        bus5.map(|b| b.word), excite,
                    );
                    out.audio[0] = frame.audio;
                    out.bus[1] = Some(BusSignal::clocked(frame.word, frame.settled));
                    out.cv[2] = frame.tally * 5.0;
                    out.gate[3] = frame.settled;
                }
                PatchModule::Gendyn { mut params } => {
                    if !matches!(rt.oscillator, OscillatorState::Gendyn(..)) {
                        rt.oscillator = OscillatorState::Gendyn(Default::default(), Default::default());
                    }
                    let OscillatorState::Gendyn(osc, reset) = &mut rt.oscillator else { unreachable!() };
                    if reset.step(gendyn_reset.unwrap_or(0.0)).1 {
                        *osc = Default::default();
                    }
                    for (value, input) in params[..2].iter_mut().zip([cv2, cv3]) {
                        *value = (*value + input.unwrap_or(0.0) * 0.1).clamp(0.0, 1.0);
                    }
                    let (sample, pulse, point) = osc.step(
                        crate::voice::pitch_hz(cv0.unwrap_or(0.0)), sr,
                        cv1.unwrap_or(10.0) >= 1.0, None, &params,
                        bus5.map(|b| b.word), cv4.unwrap_or(0.0) >= 1.0,
                    );
                    out.audio[0] = [sample; 2];
                    out.gate[1] = pulse;
                    out.cv[2] = point * 5.0;
                }
                PatchModule::CodaVowel { mut params } => {
                    if let Some(slot) = self.coda_vowel_owner.iter().position(|&id| id == Some(def.id)) {
                        let (gate, edge) = rt.coda_trig.step(cv1.unwrap_or(0.0));
                        let (_, reset_edge) = rt.coda_reset.step(coda_cv[1].unwrap_or(0.0));
                        let reset = reset_edge || overlay.reset;
                        let engine = &mut self.coda_vowel_pool[slot];
                        if reset {
                            engine.reset();
                        } else {
                            params.vowel_morph = (params.vowel_morph + cv4.unwrap_or(0.0) * 0.1).clamp(0.0, 1.0);
                            params.sac_length_cm = (params.sac_length_cm + cv5.unwrap_or(0.0) * 0.3).clamp(2.0, 5.0);
                            params.time_stretch = (params.time_stretch + coda_cv[0].unwrap_or(0.0) * 0.8).clamp(1.0, 16.0);
                            params.off_axis = (params.off_axis + coda_cv[2].unwrap_or(0.0) * 0.1).clamp(0.0, 1.0);
                            let pitch_ratio = v_oct_to_hz(cv0.unwrap_or(0.0)) / 261.625_58;
                            let velocity = (cv3.unwrap_or(10.0) * 0.1).clamp(0.0, 1.0);
                            let frame = engine.process(
                                pitch_ratio,
                                sr,
                                overlay.trigger || edge || (gate && gate_retrigger),
                                velocity,
                                coda_input.unwrap_or([0.0; 2]),
                                &params,
                            );
                            out.audio[0] = frame.stereo;
                            out.audio[1] = frame.distal_sac;
                        }
                        out.cv[2] = engine.envelope().clamp(0.0, 1.0) * 10.0;
                    }
                }
                PatchModule::Esq1Voice { mut patch, wave_scan_mode, bytebus_modes, performance } => {
                    if let Some(slot) = self.esq1_owner.iter().position(|&id| id == Some(def.id)) {
                        if bytebus_modes {
                            if let Some(bus) = bus5 {
                                patch.filt.mode_bits = (patch.filt.mode_bits & !(MODE_SYNC | MODE_AM))
                                    | if bus.word & 0x40 != 0 { MODE_SYNC } else { 0 }
                                    | if bus.word & 0x80 != 0 { MODE_AM } else { 0 };
                            }
                        }
                        let gate = if overlay.trigger { Some(10.0) } else { cv1 };
                        let frame = self.esq1_pool[slot].step_patchbay_event_with_performance(
                            &patch, in_a, gate, cv2, cv3, cv4, bus5.map(|bus| bus.word),
                            wave_scan_mode, sr, gate_retrigger || overlay.trigger, performance,
                        );
                        out.audio[0] = frame.stereo;
                        out.audio[1] = frame.raw_doc;
                        out.cv[2] = frame.env2_cv;
                    }
                }
                PatchModule::GenesisPcmDac { mode } => {
                    rt.gendac.set_mode(mode);
                    out.audio[0] = rt.gendac.process(in_a.unwrap_or([0.0_f32; 2]), sr);
                }
                PatchModule::GenesisBoard { model } => {
                    rt.genbrd.set_model(model);
                    out.audio[0] = rt.genbrd.process(in_a.unwrap_or([0.0_f32; 2]), sr);
                }
                PatchModule::CrtSpeaker { model } => {
                    if let Some(i) = self.crt_owner.iter().position(|&id| id == Some(def.id)) {
                        let tv = &mut self.crt_pool[i];
                        tv.set_model(model);
                        out.audio[0] = tv.process(in_a.unwrap_or([0.0_f32; 2]), sr);
                    } else {
                        out.audio[0] = in_a.unwrap_or([0.0_f32; 2]);
                    }
                }
                PatchModule::DacStage {
                    profile,
                    clock_hold,
                    drive,
                } => {
                    let pair = in_a.unwrap_or([0.0_f32; 2]);
                    let drv = drive.clamp(0.1_f32, 8.0_f32);
                    let l = rt.dac_l.step(
                        (pair[0] * drv).clamp(-1.0_f32, 1.0_f32),
                        sr,
                        profile,
                        clock_hold,
                    );
                    let r = rt.dac_r.step(
                        (pair[1] * drv).clamp(-1.0_f32, 1.0_f32),
                        sr,
                        profile,
                        clock_hold,
                    );
                    out.audio[0] = [l, r];
                    // Encoded high-byte tap matching DAC_STAGE_SPEC §9.4 / ADAPTER.md
                    let mono_pcm =
                        ((0.5_f32 * (l + r)).clamp(-1.0_f32, 0.999_96_f32) * 32_767.0_f32) as i16;
                    let high_byte = match profile {
                        ConverterProfile::Ym3012Fp => {
                            if mono_pcm == 0 {
                                0x30
                            } else {
                                (encode_ym3012_word(mono_pcm) >> 8) as u8
                            }
                        }
                        ConverterProfile::LinearSigned { .. } => ((mono_pcm >> 8) as i8) as u8,
                        _ => (((mono_pcm >> 8) + 128).clamp(0, 255)) as u8,
                    };
                    out.bus[1] = Some(BusSignal::unclocked(high_byte));
                }
                PatchModule::BesselMembrane { base_hz, mut params } => {
                    // Excitation is a mono force. Pickup placement is explicit:
                    // center is the left output and rim is the right output.
                    let excite = in_a.map_or(0.0, |pair| 0.5 * (pair[0] + pair[1]));
                    let (gate, edge) = rt.membrane_trig.step(cv1.unwrap_or(0.0));
                    let trigger = (overlay.trigger || edge || (gate && gate_retrigger))
                        .then(|| (cv1.unwrap_or(8.0) * 0.1).clamp(0.15, 1.25));
                    let hz = (base_hz * (v_oct_to_hz(cv2.unwrap_or(0.0)) / 261.625_58))
                        .clamp(22.0, 1800.0);
                    if let Some(radius) = cv3 {
                        params.strike_radius = (params.strike_radius + radius * 0.1).clamp(0.0, 0.95);
                    }
                    if let Some(air) = cv4 {
                        params.air_cavity = (params.air_cavity + air * 0.1).clamp(0.0, 1.0);
                        params.tension_glide = (params.tension_glide + air * 0.08).clamp(0.0, 1.0);
                    }
                    if let Some(i) = self.membrane_owner.iter().position(|&id| id == Some(def.id)) {
                        let [center, rim] = self.membrane_pool[i].step_stereo(hz, sr, trigger, excite, &params);
                        out.audio[0] = [center, rim];
                        out.audio[1] = [center, center];
                        out.audio[2] = [rim, rim];
                    }
                }
                PatchModule::BeaterImpulse { base_hz, mut params } => {
                    let (gate, edge) = rt.beater_trig.step(cv0.unwrap_or(0.0));
                    let velocity = cv2.map_or(1.0, |v| (v * 0.1).clamp(0.1, 1.35));
                    let trigger = (overlay.trigger || edge || (gate && gate_retrigger)).then_some(velocity);
                    let hz = (base_hz * (v_oct_to_hz(cv1.unwrap_or(0.0)) / 261.625_58))
                        .clamp(24.0, 3200.0);
                    if let Some(index) = cv2 {
                        params.alg_index = (params.alg_index + (index - 5.0) * 0.08).clamp(0.0, 1.0);
                    }
                    if let Some(algebra) = cv3 {
                        let slot = ((algebra.clamp(0.0, 9.99) * 0.6) as usize).min(5);
                        params.algebra = BeaterAlgebra::ALL[slot];
                    }
                    let (drum, click) = rt.beater.step_pair(hz, sr, trigger, bus4.map(|bus| bus.word), &params);
                    out.audio[0] = [drum, drum];
                    out.audio[1] = [click, click];
                }
                PatchModule::DualAvOsc { params } => {
                    let excite = in_a.map_or(0.0, |pair| 0.5 * (pair[0] + pair[1])) + control_excite;
                    let OscillatorState::Av(avosc) = &mut rt.oscillator else { unreachable!("module kind changed without reset") };
                    let res = avosc.process(
                        sr,
                        &params,
                        DualAvOscInputs {
                            voct_a: cv1.unwrap_or(0.0),
                            voct_b: cv2.unwrap_or(0.0),
                            voct_b_patched: cv2.is_some(),
                            mode_cv: cv3.unwrap_or(0.0),
                            optic_fb_cv: cv4.unwrap_or(0.0),
                            excite_audio: excite,
                            field_bus_word: bus5.map_or(0, |b| b.word),
                            field_bus_patched: bus5.is_some(),
                        },
                    );
                    out.audio[0] = [res.chladni_l, res.chladni_r];
                    out.audio[1] = [res.osc_a, res.osc_a];
                    out.audio[2] = [res.osc_b, res.osc_b];
                    out.cv[3] = res.nodal_cv;
                    out.bus[4] = Some(BusSignal::unclocked(res.optic_word));
                }
                PatchModule::MurzinAns { params } => {
                    let lamp = in_a.map_or(0.0, |pair| 0.5 * (pair[0] + pair[1]));
                    if let Some(i) = self.ans_owner.iter().position(|&id| id == Some(def.id)) {
                        let res = self.ans_pool[i].process(
                            sr,
                            &params,
                            AnsInputs {
                                lamp_audio: lamp,
                                lamp_patched: in_a.is_some(),
                                voct: cv1.unwrap_or(0.0),
                                scan_cv: cv2.unwrap_or(0.0),
                                scan_cv_patched: cv2.is_some(),
                                speed_cv: cv3.unwrap_or(0.0),
                                slew_cv: cv4.unwrap_or(0.0),
                                field_bus_word: bus5.map_or(0, |b| b.word),
                                field_bus_patched: bus5.is_some(),
                            },
                        );
                        out.audio[0] = [res.out_l, res.out_r];
                        out.audio[1] = [res.low_mono, res.low_mono];
                        out.audio[2] = [res.high_mono, res.high_mono];
                        out.bus[3] = Some(BusSignal::unclocked(res.spec_word));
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
                    if let Some(i) = self.kb3_owner.iter().position(|&id| id == Some(def.id)) {
                        let slot = &mut self.kb3_pool[i];
                        let mut ctl = Kb3Controls::default();
                        let sw = (cv2.unwrap_or(0.0) * 0.4).clamp(-3.0, 3.0);
                        let bus_w = bus3.map(|b| b.word);
                        for d in 0..9 {
                            let mut stop = drawbars[d] as f32;
                            if d >= 3 {
                                stop += sw;
                            }
                            if let Some(w) = bus_w {
                                if d >= 1 {
                                    let bit_hi = ((w >> (d - 1)) & 1) != 0;
                                    if bit_hi {
                                        stop += 1.5;
                                    }
                                }
                            }
                            let clamped = stop.clamp(0.0, 8.0);
                            ctl.drawbars[d] = ((clamped * 127.0) / 8.0) as u8;
                        }
                        ctl.percussion = percussion;
                        ctl.percussion_high = percussion_high;
                        ctl.percussion_fast = percussion_fast;
                        ctl.keyclick = keyclick.min(127);
                        if ctl != slot.last_ctl {
                            slot.organ.set_controls(ctl);
                            slot.last_ctl = ctl;
                        }

                        let gate = cv1.unwrap_or(0.0) >= 2.5;
                        let midi = floor_f32(
                            (60.0 + cv0.unwrap_or(0.0) * 12.0).clamp(24.0, 108.0) + 0.5,
                        ) as u8;
                        let next = gate.then_some(midi);
                        if next != slot.note || (gate && gate_retrigger) {
                            if let Some(old) = slot.note {
                                let _ = slot.organ.note_off(old);
                            }
                            if let Some(key) = next {
                                let _ = slot.organ.note_on(key, 112);
                            }
                            slot.note = next;
                        }

                        let mono = crate::fast_tanh(slot.organ.render_frame() * gain * 1.4);
                        // Gentle slow rotary stereo shimmer so KB3 organ breathes around the ANS field
                        slot.rotary_phase += 0.85 / sr;
                        if slot.rotary_phase >= 1.0 {
                            slot.rotary_phase -= 1.0;
                        }
                        let (rs, rc) = crate::bessel_membrane::sin_cos_turns(slot.rotary_phase);
                        out.audio[0] = [mono * (0.86 + 0.14 * rs), mono * (0.86 + 0.14 * rc)];
                    }
                }
                PatchModule::AquiferSwarm { params } => {
                    let excite = in_a.map_or(0.0, |pair| 0.5 * (pair[0] + pair[1])) + control_excite;
                    if let Some(i) = self.swarm_owner.iter().position(|&id| id == Some(def.id)) {
                        let res = self.swarm_pool[i].process(
                            sr,
                            &params,
                            AquiferInputs {
                                excite_audio: excite,
                                voct: cv1.unwrap_or(0.0),
                                locus_cv: cv2.unwrap_or(0.0),
                                duty_cv: cv3.unwrap_or(0.0),
                                swarm_cv: cv4.unwrap_or(0.0),
                                field_bus_word: bus5.map_or(0, |b| b.word),
                                field_bus_patched: bus5.is_some(),
                            },
                        );
                        out.audio[0] = [res.out_l, res.out_r];
                        out.audio[1] = [res.probes_dry, res.probes_dry];
                        out.cv[2] = res.swarm_cv_out * 5.0; // 0..5V CV
                        out.bus[3] = Some(BusSignal::unclocked(res.octant_word));
                        if i == 0 {
                            self.telemetry.swarm_snapshot = Some(self.swarm_pool[i].snapshot());
                        }
                    }
                }
                PatchModule::OtisCapture { .. } => unreachable!("validated runtime"),
                PatchModule::Esq1Osc { patch, sources } => {
                    let bank = rt.esq.bank(&patch, sources, [cv0, cv1, cv2, cv3], sr);
                    for (port, sample) in bank.into_iter().enumerate() {
                        out.audio[port] = [sample; 2];
                    }
                }
                PatchModule::Esq1Filter { cutoff_hz, resonance } => {
                    out.audio[0] = rt.esq.filter(in_a.unwrap_or_default(), cutoff_hz, resonance, [cv1, cv2], sr);
                }
                PatchModule::Esq1Envelope { env, reset } => {
                    out.cv[0] = rt.esq.envelope(&env, reset, [cv0, cv1, cv2], sr);
                }
                PatchModule::Esq1Lfo { regs } => {
                    out.cv[0] = rt.esq.lfo(&regs, [cv0, cv1, cv2], sr);
                }
                PatchModule::Esq1Dca { level, pan } => {
                    out.audio[0] = crate::esq1::components::dca(in_a.unwrap_or_default(), level, pan, cv1, cv2);
                }
                PatchModule::IonFilter { kind, cutoff_hz, resonance } => {
                    if let Some(slot) = self.ion_filter_owner.iter().position(|&id| id == Some(def.id)) {
                        out.audio[0] = crate::ion_patch::filter(
                            &mut self.ion_filter_pool[slot], in_a.unwrap_or([0.0; 2]), kind, cutoff_hz, resonance, cv1, cv2, sr,
                        );
                    }
                }
                PatchModule::IonOsc { oscs, sync, fm, fm_amt, drift } => {
                    let bank = rt.ion.oscillators(&oscs, sync, fm, fm_amt, drift, cv0, cv1, cv2, sr);
                    out.audio[0] = [bank.osc1; 2];
                    out.audio[1] = [bank.osc2; 2];
                    out.audio[2] = [bank.osc3; 2];
                    out.audio[3] = [bank.ring_mod; 2];
                }
                PatchModule::IonDrive { kind, level, output } => {
                    out.audio[0] = rt.ion.drive(in_a.unwrap_or([0.0; 2]), kind, level, output, cv1, sr);
                }
                PatchModule::IonEnvelope { env } => {
                    out.cv[0] = rt.ion.envelope(&env, cv0, cv1, sr);
                }
                PatchModule::IonLfo { rate_hz } => {
                    let shapes = rt.ion.lfo(rate_hz, cv0, cv1, sr);
                    out.cv[..8].copy_from_slice(&shapes);
                }
                PatchModule::Delay { params } => {
                    if let Some(slot) = self.delay_owner.iter().position(|&id| id == Some(def.id)) {
                        let stride = delay_storage.len() / MAX_DELAY_SLOTS;
                        let line = &mut delay_storage[slot * stride..(slot + 1) * stride];
                        out.audio[0] = self.delay_pool[slot].process(
                            line, in_a.unwrap_or_default(), cv1, params, bpm, sr,
                        );
                    }
                }
                PatchModule::Plugin => {
                    let input = in_a.unwrap_or_default();
                    self.plugin_sends[ni] = Some(input);
                    self.plugin_cv[ni] = cv1.unwrap_or_default();
                    self.plugin_notes[ni] = PluginNote {
                        pitch_v: cv2.unwrap_or_default(),
                        gate: cv3.unwrap_or_default() >= 2.5,
                        velocity_v: cv4.unwrap_or(8.0),
                        retrigger: gate_retrigger,
                    };
                    out.audio[0] = self.plugin_returns[ni].take().unwrap_or(input);
                }
                PatchModule::PickupLooper { feedback, beats, gain } => {
                    let dry = in_a.unwrap_or([0.0, 0.0]);
                    let g = if gain.is_finite() { gain.clamp(0.0, 2.0) } else { 1.0 };
                    let stride = loop_storage.len() / MAX_PICKUP_SLOTS;
                    if stride == 0 {
                        out.audio[0] = [dry[0] * g, dry[1] * g];
                    } else if let Some(slot) =
                        self.pickup_owner.iter().position(|&id| id == Some(def.id))
                    {
                        let slice = &mut loop_storage[slot * stride..(slot + 1) * stride];
                        let state = &mut self.pickup_pool[slot];
                        if state.needs_clear {
                            state.buffer.clear(slice);
                            state.prev_rec = false;
                            state.prev_trig = false;
                            state.needs_clear = false;
                        }
                        let eff_bpm = if bpm.is_finite() && bpm >= 20.0 { bpm } else { 120.0 };
                        let eff_beats = if beats.is_finite() {
                            (beats as f64).clamp(1.0, 16.0)
                        } else {
                            4.0
                        };
                        let raw_frames = (eff_beats * 60.0 / eff_bpm) * (sr as f64);
                        let target_len = (if raw_frames.is_finite() && raw_frames >= 1.0 {
                            (raw_frames + 0.5) as usize
                        } else {
                            1
                        })
                        .min(slice.len());
                        if state.length_beats != eff_beats as f32 || state.buffer.length() == 0 {
                            // An explicit musical-length edit re-anchors the loop.
                            state.buffer.set_length(slice.len(), target_len);
                            state.length_beats = eff_beats as f32;
                        } else if state.buffer.length() != target_len {
                            // MIDI clock tracking continuously corrects BPM. Keep
                            // loop phase instead of replaying frame zero each tick.
                            state.buffer.resize_preserving_phase(slice.len(), target_len);
                        }
                        let rec_high = cv1.unwrap_or(0.0) >= 1.0_f32;
                        let trig_high = cv2.unwrap_or(0.0) >= 1.0_f32;
                        if (!state.prev_trig && trig_high)
                            || (trig_high && gate_retrigger)
                            || overlay.trigger
                        {
                            state.buffer.retrigger();
                            if rec_high { state.buffer.sync_write_to_read(); }
                        }
                        if !state.prev_rec && rec_high {
                            state.buffer.sync_write_to_read();
                        }
                        state.prev_rec = rec_high;
                        state.prev_trig = trig_high;
                        if rec_high {
                            state.buffer.record(slice, dry, feedback);
                        }
                        let played = state.buffer.play(slice);
                        out.audio[0] = [played[0] * g, played[1] * g];
                    }
                }
            }

            if overlay.gain != 1.0 {
                for pair in &mut out.audio { for sample in pair { *sample *= overlay.gain; } }
            }
            // Default Free mode never scales output, retaining historical sample values.
            rt.held_output = out;
            if def.run_mode == RunMode::Composition {
                rt.run_gain = (rt.run_gain + fade_step).min(1.0);
            } else { rt.run_gain = 1.0; }

            // Record live telemetry for UI badges & glowing cables
            let primary_bus = out.bus.iter().flatten().next().map(|b| b.word);
            self.telemetry.node_bus_words[ni] = primary_bus;
            let pk = out.audio[0][0].abs().max(out.audio[0][1].abs()) * rt.run_gain;
            self.telemetry.node_rms_peak[ni] =
                self.telemetry.node_rms_peak[ni] * 0.995_f32 + pk * 0.005_f32;

            self.cur_out[ni] = out;
        }

        // Apply Right-Rail Destinations (`LaneAudioReturn`, `MasterAuxReturn`, and next-sample `PreVoiceOverrides`)
        let mut next_pre = PreVoiceOverrides::default();
        let mut lane_return_sum = [[0.0_f32; 2]; NUM_LANES];
        let mut lane_return_active = [false; NUM_LANES];
        let mut aux_sum = [0.0_f32; 2];

        for (ci, cab) in self.graph.cables[..n_cables].iter().enumerate() {
            match cab.dest {
                PatchDest::NodeIn { .. } => {}
                PatchDest::LaneAudioReturn(l) if usize::from(l) < NUM_LANES => {
                    let li = usize::from(l);
                    lane_return_active[li] = true;
                    let pair = self.eval_cable_audio(
                        cab.source,
                        cv,
                        transport_clk_high,
                        lane_audio,
                        kit_audio,
                    );
                    let pair = align(ci, pair);
                    self.meters.audio(ci, pair, 1.0);
                    lane_return_sum[li][0] += pair[0];
                    lane_return_sum[li][1] += pair[1];
                }
                PatchDest::MasterAuxReturn => {
                    let pair = self.eval_cable_audio(
                        cab.source,
                        cv,
                        transport_clk_high,
                        lane_audio,
                        kit_audio,
                    );
                    let pair = align(ci, pair);
                    self.meters.audio(ci, pair, 1.0);
                    aux_sum[0] += pair[0];
                    aux_sum[1] += pair[1];
                }
                PatchDest::LanePitchMod(l) if usize::from(l) < NUM_LANES => {
                    let value = self.eval_cable_cv(cab.source, cv, transport_clk_high);
                    self.meters.observe(ci, value.abs() >= 0.001, false);
                    next_pre.pitch_add_voct[usize::from(l)] += value;
                }
                PatchDest::LaneGateOverride(l) if usize::from(l) < NUM_LANES => {
                    let g = self.eval_cable_cv(cab.source, cv, transport_clk_high) >= 1.0_f32;
                    self.meters.observe(ci, g, false);
                    next_pre.gate_override[usize::from(l)] = Some(g);
                    if g && matches!(cab.source, PatchSource::LaneGate(source)
                        if cv.retrigger_mask & (1 << source) != 0)
                    {
                        next_pre.retrigger_mask |= 1 << l;
                    }
                }
                PatchDest::LaneByteBus(l) if usize::from(l) < NUM_LANES => {
                    let bus = self.eval_cable_bus(cab.source, tracker_bus);
                    self.meters.bus(ci, bus);
                    if let Some(b) = bus {
                        next_pre.lane_bytebus[usize::from(l)] = Some(b.word);
                    }
                }
                _ => {}
            }
        }

        for lane in 0..NUM_LANES {
            let dry = align(MAX_PATCH_CABLES + lane, lane_audio[lane]);
            if lane_return_active[lane] {
                let source = if self.sum_lane_returns[lane] { dry } else { [0.0; 2] };
                lane_audio[lane] = core::array::from_fn(|ch| flush_denorm(source[ch] + lane_return_sum[lane][ch]));
            } else { lane_audio[lane] = dry; }
        }

        self.prev_out = self.cur_out;
        self.last_pre_voice = next_pre;
        let g = self.graph.aux_gain.clamp(0.0_f32, 1.5_f32);
        [flush_denorm(aux_sum[0] * g), flush_denorm(aux_sum[1] * g)]
    }

    fn tracker_scalar(src: PatchSource, cv: &CvFrame, clk_high: bool) -> f32 {
        match src {
            PatchSource::LanePitch(l) => cv.pitch_v.get(usize::from(l)).copied().unwrap_or(0.0_f32),
            PatchSource::LaneGate(l) => cv.gate_v.get(usize::from(l)).copied().unwrap_or(0.0_f32),
            PatchSource::LaneVel(l) => cv
                .velocity_v
                .get(usize::from(l))
                .copied()
                .unwrap_or(0.0_f32),
            PatchSource::TransportClock => {
                if clk_high {
                    10.0_f32
                } else {
                    0.0_f32
                }
            }
            PatchSource::TransportReset => cv.reset_v,
            PatchSource::TransportRun => cv.run_v,
            PatchSource::TransportFill => 0.0, // rejected at install; not a ByteBus bit
            PatchSource::AutomationZ => cv.z_v,
            PatchSource::AutomationRoll => cv.roll_v,
            PatchSource::AutomationFeedback => cv.feedback_v,
            _ => 0.0_f32,
        }
    }

    fn source_as_audio(module: &PatchModule, pv: &PortValues, port: u8) -> [f32; 2] {
        let p = usize::from(port);
        match module.output_ports().get(p).map(|x| x.1) {
            Some(SignalKind::Audio) => pv.audio.get(p).copied().unwrap_or([0.0_f32; 2]),
            Some(SignalKind::Cv) => {
                let v = pv.cv.get(p).copied().unwrap_or(0.0_f32) * 0.2_f32;
                [v, v]
            }
            Some(SignalKind::Gate) => {
                let v = if pv.gate.get(p).copied().unwrap_or(false) {
                    0.5_f32
                } else {
                    0.0_f32
                };
                [v, v]
            }
            Some(SignalKind::ByteBus) => {
                let v = pv
                    .bus
                    .get(p)
                    .and_then(|b| *b)
                    .map_or(0.0_f32, |b| byte_to_bipolar(b.word));
                [v, v]
            }
            None => [0.0_f32; 2],
        }
    }

    fn source_as_cv(module: &PatchModule, pv: &PortValues, port: u8) -> f32 {
        let p = usize::from(port);
        match module.output_ports().get(p).map(|x| x.1) {
            Some(SignalKind::Cv) => pv.cv.get(p).copied().unwrap_or(0.0_f32),
            Some(SignalKind::Gate) => {
                if pv.gate.get(p).copied().unwrap_or(false) {
                    10.0_f32
                } else {
                    0.0_f32
                }
            }
            Some(SignalKind::Audio) => {
                let pair = pv.audio.get(p).copied().unwrap_or([0.0_f32; 2]);
                2.5_f32 * (pair[0] + pair[1])
            }
            Some(SignalKind::ByteBus) => pv
                .bus
                .get(p)
                .and_then(|b| *b)
                .map_or(0.0_f32, |b| byte_to_volts(b.word)),
            None => 0.0_f32,
        }
    }

    fn source_as_bus(module: &PatchModule, pv: &PortValues, port: u8) -> Option<BusSignal> {
        let p = usize::from(port);
        match module.output_ports().get(p).map(|x| x.1) {
            Some(SignalKind::ByteBus) => pv.bus.get(p).and_then(|b| *b),
            Some(SignalKind::Gate) => {
                let g = pv.gate.get(p).copied().unwrap_or(false);
                Some(BusSignal::unclocked(u8::from(g)))
            }
            Some(SignalKind::Cv) => {
                let v = pv.cv.get(p).copied().unwrap_or(0.0_f32);
                Some(BusSignal::unclocked(byte_from_bipolar(v * 0.2_f32)))
            }
            Some(SignalKind::Audio) => {
                let pair = pv.audio.get(p).copied().unwrap_or([0.0_f32; 2]);
                Some(BusSignal::unclocked(byte_from_bipolar(
                    0.5_f32 * (pair[0] + pair[1]),
                )))
            }
            None => None,
        }
    }

    fn eval_cable_audio(
        &self,
        src: PatchSource,
        cv: &CvFrame,
        clk_high: bool,
        lane_audio: &[[f32; 2]; NUM_LANES],
        kit_audio: [f32; 2],
    ) -> [f32; 2] {
        match src {
            PatchSource::LaneAudio(l) => {
                lane_audio.get(usize::from(l)).copied().unwrap_or_default()
            }
            PatchSource::KitAudio => kit_audio,
            PatchSource::NodeOut { node_id, port } => {
                if let Some(si) = self.graph.node_index(node_id) {
                    let pair = Self::source_as_audio(&self.graph.nodes[si].module, &self.cur_out[si], port);
                    let gain = self.nodes[si].run_gain;
                    if gain == 1.0 { pair } else { pair.map(|sample| sample * gain) }
                } else {
                    [0.0_f32; 2]
                }
            }
            other => {
                let v = Self::tracker_scalar(other, cv, clk_high) * 0.2_f32;
                [v, v]
            }
        }
    }

    fn eval_cable_cv(&self, src: PatchSource, cv: &CvFrame, clk_high: bool) -> f32 {
        match src {
            PatchSource::NodeOut { node_id, port } => {
                if let Some(si) = self.graph.node_index(node_id) {
                    let definition = &self.graph.nodes[si];
                    if definition.run_mode == RunMode::Composition && cv.run_v <= 2.5
                        && definition.module.output_ports().get(usize::from(port)).is_some_and(|(_, kind)| *kind == SignalKind::Gate)
                    { 0.0 } else { Self::source_as_cv(&definition.module, &self.cur_out[si], port) }
                } else {
                    0.0_f32
                }
            }
            other => Self::tracker_scalar(other, cv, clk_high),
        }
    }

    fn eval_cable_bus(
        &self,
        src: PatchSource,
        tracker_bus: Option<BusSignal>,
    ) -> Option<BusSignal> {
        match src {
            PatchSource::TrackerByteBus => tracker_bus,
            PatchSource::ShaderReturn => self.shader_return,
            PatchSource::NodeOut { node_id, port } => {
                let si = self.graph.node_index(node_id)?;
                Self::source_as_bus(&self.graph.nodes[si].module, &self.cur_out[si], port)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod runtime_tests {
    use super::*;

    #[test]
    fn plugin_nodes_trade_frames_by_node_id_and_stay_silent_to_the_host_in_bypass() {
        with_host(|state, rows| {
            let mut graph = PatchGraph { node_count: 1, cable_count: 2, aux_gain: 1.0, ..Default::default() };
            graph.nodes[0].id = 4;
            graph.nodes[0].module = PatchModule::Plugin;
            graph.cables[0] = PatchCable {
                source: PatchSource::LaneAudio(0), dest: PatchDest::NodeIn { node_id: 4, port: 0 },
            };
            graph.cables[1] = PatchCable {
                source: PatchSource::NodeOut { node_id: 4, port: 0 }, dest: PatchDest::LaneAudioReturn(1),
            };
            let bank = SampleBank::new();
            for bypassed in [false, true] {
                graph.nodes[0].bypassed = bypassed;
                state.set_graph(graph, rows).unwrap();
                let mut lanes = [[0.0; 2]; NUM_LANES];
                lanes[0] = [0.25, -0.5];
                state.set_plugin_return(4, Some([0.125, 0.0625]));
                state.set_plugin_return(5, Some([9.0; 2]));
                state.step_frame(&CvFrame::default(), 120.0, 48000.0, &mut lanes, [0.0; 2], &bank, None, rows);
                let (sent, heard) = if bypassed { ([0.0; 2], [0.25, -0.5]) } else { ([0.25, -0.5], [0.125, 0.0625]) };
                assert_eq!((state.plugin_send(4), lanes[1]), (sent, heard));
                assert_eq!(state.plugin_send(5), [0.0; 2]);
            }
        });
    }

    /// A stopped song leaves a plugin running, fed silence rather than the
    /// frozen last sample of the paused modules before it.
    #[test]
    fn composition_plugins_ring_out_after_the_song_stops() {
        with_host(|state, rows| {
            let mut graph = PatchGraph { node_count: 2, cable_count: 3, aux_gain: 1.0, ..Default::default() };
            graph.nodes[0].id = 1;
            graph.nodes[0].module = PatchModule::Vca { gain_db: 0.0, exponential: false };
            graph.nodes[1].id = 2;
            graph.nodes[1].module = PatchModule::Plugin;
            for node in &mut graph.nodes[..2] { node.run_mode = RunMode::Composition; }
            graph.cables[0] = PatchCable {
                source: PatchSource::LaneAudio(0), dest: PatchDest::NodeIn { node_id: 1, port: 0 },
            };
            graph.cables[1] = PatchCable {
                source: PatchSource::NodeOut { node_id: 1, port: 0 }, dest: PatchDest::NodeIn { node_id: 2, port: 0 },
            };
            graph.cables[2] = PatchCable {
                source: PatchSource::NodeOut { node_id: 2, port: 0 }, dest: PatchDest::LaneAudioReturn(1),
            };
            state.set_graph(graph, rows).unwrap();
            let bank = SampleBank::new();
            for frame in 0..1024 {
                let cv = CvFrame { run_v: if frame < 512 { 10.0 } else { 0.0 }, ..Default::default() };
                let mut lanes = [[0.0; 2]; NUM_LANES];
                lanes[0] = [0.25; 2];
                state.set_plugin_return(2, Some([0.125; 2]));
                state.step_frame(&cv, 120.0, 48000.0, &mut lanes, [0.0; 2], &bank, None, rows);
                if frame > 0 { assert_eq!(lanes[1], [0.125; 2], "tail cut at {frame}"); }
                if frame == 511 { assert!(state.plugin_send(2)[0] > 0.2); }
                if frame > 800 { assert_eq!(state.plugin_send(2), [0.0; 2]); }
            }
        });
    }

    /// One Auto-clocked counter. With `with_cable`, `ShaderReturn` feeds its
    /// bus input and lane 0's byte bus.
    fn shader_return_graph(with_cable: bool) -> PatchGraph {
        let mut graph = PatchGraph::default();
        graph.node_count = 1;
        graph.nodes[0].id = 1;
        graph.nodes[0].module = PatchModule::BbCounter {
            mode: crate::bytebus_lab::CounterRunMode::Loop,
            inc: 1,
            modulus: 256,
            seed: 0,
            source: ClockSource::Auto,
            rate_hz: 2048.0,
        };
        if with_cable {
            graph.cable_count = 2;
            graph.cables[0] = PatchCable {
                source: PatchSource::ShaderReturn,
                dest: PatchDest::NodeIn { node_id: 1, port: 0 },
            };
            graph.cables[1] = PatchCable {
                source: PatchSource::ShaderReturn,
                dest: PatchDest::LaneByteBus(0),
            };
        }
        graph
    }

    /// 64 frames with a fixed shader return: (counter word, lane 0 byte bus) per frame.
    fn run_shader_return_graph(
        with_cable: bool,
        shader_return: Option<BusSignal>,
    ) -> std::vec::Vec<(Option<u8>, Option<u8>)> {
        let (tx, rx) = std::sync::mpsc::channel();
        with_host(move |state, rows| {
            state.set_graph(shader_return_graph(with_cable), rows).unwrap();
            let bank = SampleBank::new();
            let cv = CvFrame::default();
            let mut out = std::vec::Vec::new();
            for _ in 0..64 {
                state.set_shader_return(shader_return);
                state.step_frame(&cv, 120.0, 48000.0, &mut [[0.0; 2]; NUM_LANES], [0.0; 2], &bank, None, rows);
                out.push((state.telemetry.node_bus_words[0], state.pre_voice().lane_bytebus[0]));
            }
            tx.send(out).unwrap();
        });
        rx.recv().unwrap()
    }

    #[test]
    fn shader_return_clocks_bus_inputs_and_reaches_lane_bytebus() {
        with_host(|state, rows| {
            state.set_graph(shader_return_graph(true), rows).unwrap();
            let bank = SampleBank::new();
            let cv = CvFrame::default();
            let step = |state: &mut PatchState, rows: &mut [SeanceRow], clk: bool| {
                state.set_shader_return(Some(BusSignal::clocked(0xA5, clk)));
                state.step_frame(&cv, 120.0, 48000.0, &mut [[0.0; 2]; NUM_LANES], [0.0; 2], &bank, None, rows);
            };
            step(state, rows, false);
            assert_eq!(state.pre_voice().lane_bytebus[0], Some(0xA5));
            let start = state.telemetry.node_bus_words[0].expect("counter word");
            // Port 0 is the counter's increment: each rising edge of the
            // return's clock adds the return's word once.
            step(state, rows, true);
            assert_eq!(state.telemetry.node_bus_words[0], Some(start.wrapping_add(0xA5)));
            step(state, rows, true);
            assert_eq!(state.telemetry.node_bus_words[0], Some(start.wrapping_add(0xA5)));
            step(state, rows, false);
            step(state, rows, true);
            assert_eq!(state.telemetry.node_bus_words[0], Some(start.wrapping_add(0xA5).wrapping_add(0xA5)));
            assert_eq!(state.pre_voice().lane_bytebus[0], Some(0xA5));
        });
    }

    #[test]
    fn unrouted_shader_return_is_no_signal_like_an_unconnected_input() {
        let unrouted = run_shader_return_graph(true, None);
        let unconnected = run_shader_return_graph(false, None);
        assert_eq!(unrouted, unconnected);
        assert!(unrouted.iter().all(|&(_, lane)| lane.is_none()));
        // A present zero word is a different thing: it owns the lane's byte bus.
        let zero = run_shader_return_graph(true, Some(BusSignal::clocked(0, false)));
        assert!(zero.iter().all(|&(_, lane)| lane == Some(0)));
    }

    fn seance_graph(size: FftSize, mix: f32, bypassed: bool) -> PatchGraph {
        let mut graph = PatchGraph::default();
        graph.node_count = 1;
        graph.nodes[0].id = 1;
        graph.nodes[0].bypassed = bypassed;
        graph.nodes[0].module = PatchModule::Seance {
            size,
            seed: 1,
            mix,
            release_ms: crate::patchbay::SEANCE_RELEASE_MS,
            slots: [SeanceSlotConfig::Off; 4],
        };
        graph.aux_gain = 1.0;
        graph.cable_count = 2;
        graph.cables[0] = PatchCable {
            source: PatchSource::LaneAudio(0),
            dest: PatchDest::NodeIn {
                node_id: 1,
                port: 0,
            },
        };
        graph.cables[1] = PatchCable {
            source: PatchSource::NodeOut {
                node_id: 1,
                port: 0,
            },
            dest: PatchDest::MasterAuxReturn,
        };
        graph
    }

    fn with_host(f: impl FnOnce(&mut PatchState, &mut [SeanceRow]) + Send + 'static) {
        std::thread::Builder::new()
            .stack_size(16 * 1024 * 1024)
            .spawn(move || {
                let mut rows: std::vec::Vec<_> = (0..MAX_SEANCE_SLOTS * 2)
                    .map(|_| SeanceRow::default())
                    .collect();
                let mut state = PatchState::new(48000.0);
                f(&mut state, &mut rows);
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn process_clips_seed_freeze_and_clear_both_engines() {
        use leviathan_core::process::{Clip, Edge, Mode, Sweep};
        with_host(|state, rows| {
            state.set_graph(PatchGraph::preset_double_helix(), rows).unwrap();
            let bank = SampleBank::new();
            let mut cv = CvFrame { run_v: 10., scene_phase: 0.5, ..Default::default() };
            let step = |state: &mut PatchState, rows: &mut [SeanceRow], cv: &CvFrame| {
                state.step_frame(cv, 120., 48000., &mut [[0.; 2]; NUM_LANES], [0.; 2], &bank, None, rows);
            };
            let clip = Clip { node: 1, seed: 63, sweep: Sweep::Reach, from: 10, to: 90, ..Default::default() };
            cv.processes.clips.helix = Some(clip);
            cv.processes.edge = Edge::Enter;
            step(state, rows, &cv);
            let start = state.helix_frame();
            assert_eq!(start[0][2], 0.5);
            assert_eq!(start[3][0], 63.);
            cv.processes.clips.helix = Some(Clip { mode: Mode::Freeze, ..clip });
            step(state, rows, &cv);
            assert_eq!(state.helix_frame(), start);
            assert_eq!(state.cur_out[0].audio[0], [0.; 2]);
            assert!(!state.cur_out[0].gate[8]);
            assert!(!state.cur_out[0].bus[7].unwrap().clk);
            cv.processes.clips.helix = Some(Clip { seed: 100, ..clip });
            cv.processes.edge = Edge::Carry;
            step(state, rows, &cv);
            assert_eq!(state.helix_frame()[3][0], 63.);
            cv.processes.edge = Edge::Restart;
            step(state, rows, &cv);
            assert_eq!(state.helix_frame()[3][0], 100.);
            cv.processes.clips.helix = Some(Clip { mode: Mode::Stop, ..clip });
            step(state, rows, &cv);
            assert_eq!(state.helix_frame(), [[0.; 4]; 4]);

            state.set_graph(PatchGraph::preset_kinetic(), rows).unwrap();
            let k = Clip { sweep: Sweep::Off, ..clip };
            cv.processes.clips.kinetic = Some(k);
            step(state, rows, &cv);
            assert_eq!(state.kinetic.id, 63);
            let before = state.kinetic_frame();
            cv.processes.clips.kinetic = Some(Clip { mode: Mode::Freeze, ..k });
            cv.processes.edge = Edge::Enter;
            for _ in 0..480 { step(state, rows, &cv); }
            assert_eq!(state.kinetic_frame(), before);
            assert_eq!(state.cur_out[0].cv[1], state.kinetic.pitch);
            cv.processes.clips.kinetic = Some(Clip { mode: Mode::Stop, ..k });
            step(state, rows, &cv);
            assert_eq!(state.kinetic_frame(), crate::kinetic::Engine::default().frame());
        });
    }

    #[test]
    fn kinetic_freezes_on_pause_and_consumes_clocks_while_bypassed() {
        with_host(|state, rows| {
            let mut graph = PatchGraph::preset_kinetic();
            graph.cables[1] = PatchCable { source: PatchSource::LaneGate(0),
                dest: PatchDest::NodeIn { node_id: 1, port: 0 } };
            graph.cable_count = 2;
            state.set_graph(graph, rows).unwrap();
            let bank = SampleBank::new();
            let step = |state: &mut PatchState, rows: &mut [SeanceRow], run, gate| {
                let mut cv = CvFrame { run_v: run, ..Default::default() };
                cv.gate_v[0] = gate;
                state.step_frame(&cv, 120., 48000., &mut [[0.; 2]; NUM_LANES],
                    [0.; 2], &bank, None, rows);
                state.kinetic_frame()
            };
            let hit = step(state, rows, 5., 5.);
            assert!(hit[16][0] > 0);
            assert_eq!(hit, step(state, rows, 0., 0.));
            graph.nodes[0].bypassed = true;
            state.set_graph(graph, rows).unwrap();
            assert_eq!(step(state, rows, 5., 5.), [[0; 4]; 17]);
            graph.nodes[0].bypassed = false;
            state.set_graph(graph, rows).unwrap();
            assert_eq!(step(state, rows, 5., 5.)[16][0], 0);
            step(state, rows, 5., 0.);
            assert_eq!(step(state, rows, 5., 5.), hit);
        });
    }

    #[test]
    fn helix_freezes_on_pause_and_consumes_clocks_while_bypassed() {
        with_host(|state, rows| {
            let mut graph = PatchGraph::preset_double_helix();
            graph.cables[1] = PatchCable { source: PatchSource::LaneGate(0),
                dest: PatchDest::NodeIn { node_id: 1, port: 0 } };
            graph.cable_count = 2;
            state.set_graph(graph, rows).unwrap();
            let bank = SampleBank::new();
            let step = |state: &mut PatchState, rows: &mut [SeanceRow], run, gate| {
                let mut cv = CvFrame { run_v: run, ..Default::default() };
                cv.gate_v[0] = gate;
                state.step_frame(&cv, 120., 48000., &mut [[0.; 2]; NUM_LANES],
                    [0.; 2], &bank, None, rows);
                state.helix_frame()
            };
            let hit = step(state, rows, 5., 5.);
            assert!(hit[1][1] > 0.);
            assert_eq!(hit, step(state, rows, 0., 0.));
            graph.nodes[0].bypassed = true;
            state.set_graph(graph, rows).unwrap();
            assert_eq!(step(state, rows, 5., 5.), [[0.; 4]; 4]);
            graph.nodes[0].bypassed = false;
            state.set_graph(graph, rows).unwrap();
            assert_eq!(step(state, rows, 5., 5.)[3][3], 0.);
            step(state, rows, 5., 0.);
            assert_eq!(step(state, rows, 5., 5.), hit);
        });
    }

    #[test]
    fn chorus_bypass_keeps_stereo_dry_silences_wet_and_clears_history() {
        with_host(|state, rows| {
            let mut graph = PatchGraph { node_count: 1, cable_count: 3, aux_gain: 1.0, ..Default::default() };
            graph.nodes[0].id = 77;
            graph.nodes[0].module = PatchModule::Mn3209Chorus {
                params: crate::mn3209_chorus::ChorusPreset::CzSliderHalf.params(),
            };
            graph.cables[0] = PatchCable { source: PatchSource::LaneAudio(0),
                dest: PatchDest::NodeIn { node_id: 77, port: 0 } };
            graph.cables[1] = PatchCable { source: PatchSource::NodeOut { node_id: 77, port: 0 },
                dest: PatchDest::MasterAuxReturn };
            graph.cables[2] = PatchCable { source: PatchSource::NodeOut { node_id: 77, port: 1 },
                dest: PatchDest::LaneAudioReturn(7) };
            state.set_graph(graph, rows).unwrap();
            let bank = SampleBank::new();
            let cv = CvFrame::default();
            let mut wet_energy = 0.0;
            for _ in 0..256 {
                let mut lanes = [[0.0; 2]; NUM_LANES];
                lanes[0] = [1.0, -0.25];
                state.step_frame(&cv, 120.0, 48_000.0, &mut lanes, [0.0; 2], &bank, None, rows);
                wet_energy += lanes[7][0].abs() + lanes[7][1].abs();
            }
            assert!(wet_energy > 0.01, "exercise a live wet return before bypass");
            graph.nodes[0].bypassed = true;
            state.set_graph(graph, rows).unwrap();
            for input in [[6.25, -5.5], [0.375, -0.125], [0.0; 2]] {
                let mut lanes = [[0.0; 2]; NUM_LANES];
                lanes[0] = input;
                assert_eq!(state.step_frame(&cv, 120.0, 48_000.0, &mut lanes, [0.0; 2], &bank, None, rows), input);
                assert_eq!(lanes[7], [0.0; 2], "bypass must not leak dry into Wet BBD");
            }
            graph.nodes[0].bypassed = false;
            state.set_graph(graph, rows).unwrap();
            for _ in 0..256 {
                let mut lanes = [[0.0; 2]; NUM_LANES];
                assert_eq!(state.step_frame(&cv, 120.0, 48_000.0, &mut lanes, [0.0; 2], &bank, None, rows), [0.0; 2]);
                assert_eq!(lanes[7], [0.0; 2], "re-enable must start without stale wet history");
            }
        });
    }

    #[test]
    fn delay_slots_keep_independent_lines_and_accept_velocity_and_gate_sends() {
        use crate::patch_delay::{DelayParams, DelayTimeMode};

        with_host(|state, rows| {
            let mut graph = PatchGraph {
                node_count: 5,
                cable_count: 7,
                ..PatchGraph::default()
            };
            for slot in 0..MAX_DELAY_SLOTS {
                let id = slot as u16 + 1;
                graph.nodes[slot] = PatchNodeDef {
                    id,
                    module: PatchModule::Delay {
                        params: DelayParams {
                            time_mode: DelayTimeMode::Ms,
                            ms: f32::from(id),
                            tone: 1.0,
                            feedback: 0.5,
                            ..DelayParams::default()
                        },
                    },
                    ..graph.nodes[slot]
                };
                graph.cables[slot] = PatchCable {
                    source: PatchSource::LaneAudio(slot as u8),
                    dest: PatchDest::NodeIn { node_id: id, port: 0 },
                };
            }
            graph.nodes[4].id = 5;
            graph.nodes[4].module = PatchModule::Probe { name: Default::default() };
            for (index, (source, node_id)) in [
                (PatchSource::LaneVel(0), 2),
                (PatchSource::LaneGate(2), 3),
                (PatchSource::LaneGate(3), 4),
            ].into_iter().enumerate() {
                graph.cables[4 + index] = PatchCable {
                    source,
                    dest: PatchDest::NodeIn { node_id, port: 1 },
                };
            }
            let mut too_many = graph;
            too_many.nodes[4].module = graph.nodes[0].module;
            assert!(!too_many.compile());
            assert_eq!(too_many.compile_error, Some(GraphError::DelayCapacity));
            state.set_graph(graph, rows).unwrap();

            let bank = SampleBank::new();
            let mut storage = [[0.0; 2]; MAX_DELAY_SLOTS * 64];
            let mut cv = CvFrame { bpm: 120.0, ..CvFrame::default() };
            cv.velocity_v[0] = 4.0;
            cv.gate_v[3] = 10.0;
            for n in 0..80 {
                if n == 4 {
                    graph.nodes[4].module = PatchModule::Probe { name: ProbeName::new("Other").unwrap() };
                    state.set_graph(graph, rows).unwrap();
                }
                if n == 33 {
                    cv.transport_epoch += 1;
                }
                let mut lanes = [[0.0; 2]; NUM_LANES];
                if n == 0 {
                    lanes[..4].copy_from_slice(&[[0.25, -0.5], [1.0, 0.5], [1.0; 2], [0.75, 0.25]]);
                }
                state.step_frame_with_storage_and_morph(
                    &cv, cv.bpm, 8000.0, &mut lanes, [0.0; 2], &bank, None, rows,
                    &mut [], &mut storage, None,
                );
                for (slot, (period, first)) in [
                    (8, [0.25, -0.5]), (16, [0.4, 0.2]), (24, [0.0; 2]), (32, [0.75, 0.25]),
                ].into_iter().enumerate() {
                    let expected = if n > 0 && n <= 32 && n % period == 0 {
                        first.map(|x| x * 0.5_f32.powi((n / period - 1) as i32))
                    } else {
                        [0.0; 2]
                    };
                    assert_eq!(state.cur_out[slot].audio[0], expected, "delay {slot} at {n}");
                }
            }
        });
    }

    #[test]
    fn delay_control_columns_set_feedback_tone_mix_and_beats() {
        use crate::patch_delay::DelayParams;
        use leviathan_core::control::{ControlCell, ControlOp, ControlTarget};
        use leviathan_core::{EngineConfig, Pattern, TrackerEvaluator};

        with_host(|state, rows| {
            let mut graph = PatchGraph {
                aux_gain: 1.0,
                node_count: 1,
                cable_count: 2,
                ..PatchGraph::default()
            };
            graph.nodes[0] = PatchNodeDef {
                id: 1,
                module: PatchModule::Delay { params: DelayParams::default() },
                ..graph.nodes[0]
            };
            graph.cables[0] = PatchCable {
                source: PatchSource::LaneAudio(0),
                dest: PatchDest::NodeIn { node_id: 1, port: 0 },
            };
            graph.cables[1] = PatchCable {
                source: PatchSource::NodeOut { node_id: 1, port: 0 },
                dest: PatchDest::MasterAuxReturn,
            };
            state.set_graph(graph, rows).unwrap();

            let mut pattern = Pattern::default();
            for (lane, (parameter, value)) in pattern.controls.lanes.iter_mut().zip([
                (0x890, 0.125), (0x892, 0.5), (0x893, 0.0), (0x895, 0.5),
            ]) {
                lane.enabled = true;
                lane.target = ControlTarget::Patch { node: 1, parameter };
                lane.cells[0] = ControlCell { op: ControlOp::Set, value, ..ControlCell::default() };
            }
            let mut evaluator = TrackerEvaluator::new(EngineConfig {
                sample_rate: 8000.0,
                bpm: 120.0,
                ..EngineConfig::default()
            });
            evaluator.playing = true;
            let bank = SampleBank::new();
            let mut storage = [[0.0; 2]; MAX_DELAY_SLOTS * 1024];
            for n in 0..=1001 {
                let cv = evaluator.step_sample(&pattern);
                let mut lanes = [[0.0; 2]; NUM_LANES];
                if n == 0 {
                    lanes[0][0] = 1.0;
                }
                let out = state.step_frame_with_storage_and_morph(
                    &cv, cv.bpm, 8000.0, &mut lanes, [0.0; 2], &bank, None, rows,
                    &mut [], &mut storage, None,
                );
                assert_eq!(out[1], 0.0);
                // Mix 0.5 halves the dry impulse. Beats 0.125 puts the first
                // repeat at frame 500, where tone 0 (300 Hz) has already
                // darkened it. Feedback 0.5 sets the second repeat at 1000.
                match n {
                    0 => assert_eq!(out[0], 0.5),
                    1..=499 => assert_eq!(out[0], 0.0),
                    500 => assert!((0.104..0.106).contains(&out[0]), "{out:?}"),
                    501 => assert!((0.082..0.084).contains(&out[0]), "{out:?}"),
                    1000 => assert!((0.0105..0.0115).contains(&out[0]), "{out:?}"),
                    1001 => assert!((0.0170..0.0178).contains(&out[0]), "{out:?}"),
                    _ => assert!((0.0..0.07).contains(&out[0]), "{n}: {out:?}"),
                }
            }
        });
    }

    fn percussion_graph(module: PatchModule, trigger_port: u8) -> PatchGraph {
        let mut graph = PatchGraph::default();
        graph.aux_gain = 1.0;
        graph.node_count = 1;
        graph.nodes[0].id = 1;
        graph.nodes[0].module = module;
        graph.cables[0] = PatchCable {
            source: PatchSource::LaneGate(0),
            dest: PatchDest::NodeIn { node_id: 1, port: trigger_port },
        };
        graph.cables[1] = PatchCable {
            source: PatchSource::NodeOut { node_id: 1, port: 0 },
            dest: PatchDest::MasterAuxReturn,
        };
        graph.cable_count = 2;
        graph
    }

    fn routing_frame_matches_scan(
        state: &mut PatchState,
        reference: &mut PatchState,
        rows: &mut [SeanceRow],
        reference_rows: &mut [SeanceRow],
        bank: &SampleBank,
        frame: usize,
    ) -> f32 {
        let cv = CvFrame {
            run_v: if frame % 257 < 230 { 10.0 } else { 0.0 },
            clock_v: if frame % 16 < 8 { 10.0 } else { 0.0 },
            reset_v: if frame % 512 == 0 { 10.0 } else { 0.0 },
            pitch_v: [-0.5, 0.0, 0.25, 0.5, -0.25, 1.0, 0.75, -0.75],
            gate_v: core::array::from_fn(|lane| if frame % (19 + lane) < 13 { 10.0 } else { 0.0 }),
            retrigger_mask: if frame % 11 == 0 { 1 << ((frame / 11) % NUM_LANES) } else { 0 },
            velocity_v: [5.0, 6.0, 7.0, 8.0, 9.0, 10.0, 7.0, 8.0],
            z_v: (frame % 13) as f32 * 0.025,
            roll_v: (frame % 7) as f32 * -0.01,
            feedback_v: 0.1,
            bytebus_v: leviathan_core::encode_bytebus_frame((frame / 16) as u8, frame % 16 < 8),
            ..CvFrame::default()
        };
        let mut lanes = core::array::from_fn(|lane| {
            let left = ((frame + lane * 7) % 31) as f32 * 0.0125 - 0.15;
            [left, -0.5 * left + 0.03125]
        });
        let mut reference_lanes = lanes;
        let kit = [0.05, -0.075];
        let actual = state.step_frame(&cv, 120.0, 48_000.0, &mut lanes, kit, bank, None, rows);
        let expected = reference.step_frame(
            &cv, 120.0, 48_000.0, &mut reference_lanes, kit, bank, None, reference_rows,
        );
        assert_eq!(actual.map(f32::to_bits), expected.map(f32::to_bits), "aux frame {frame}");
        assert_eq!(lanes.map(|pair| pair.map(f32::to_bits)),
            reference_lanes.map(|pair| pair.map(f32::to_bits)), "lane returns frame {frame}");
        let actual_pre = state.pre_voice();
        let expected_pre = reference.pre_voice();
        assert_eq!(actual_pre.pitch_add_voct.map(f32::to_bits), expected_pre.pitch_add_voct.map(f32::to_bits));
        assert_eq!(actual_pre.gate_override, expected_pre.gate_override);
        assert_eq!(actual_pre.retrigger_mask, expected_pre.retrigger_mask);
        assert_eq!(actual_pre.lane_bytebus, expected_pre.lane_bytebus);
        for node in 0..usize::from(state.graph.node_count) {
            let actual = state.cur_out[node];
            let expected = reference.cur_out[node];
            assert_eq!(actual.audio.map(|pair| pair.map(f32::to_bits)),
                expected.audio.map(|pair| pair.map(f32::to_bits)), "node {node} audio frame {frame}");
            assert_eq!(actual.cv.map(f32::to_bits), expected.cv.map(f32::to_bits),
                "node {node} CV frame {frame}");
            assert_eq!(actual.gate, expected.gate, "node {node} gates frame {frame}");
            assert_eq!(actual.bus, expected.bus, "node {node} clocked bus frame {frame}");
        }
        actual[0].abs() + actual[1].abs()
    }

    #[test]
    fn cable_activity_holds_short_events_until_drain_and_clears_on_reset() {
        with_host(|state, rows| {
            let mut graph = shader_return_graph(true);
            graph.cables[2] = PatchCable {
                source: PatchSource::LaneGate(0), dest: PatchDest::LaneGateOverride(1),
            };
            graph.cables[3] = PatchCable {
                source: PatchSource::LanePitch(1), dest: PatchDest::LanePitchMod(2),
            };
            graph.cables[4] = PatchCable {
                source: PatchSource::LaneAudio(0), dest: PatchDest::MasterAuxReturn,
            };
            graph.cable_count = 5;
            state.set_graph(graph, rows).unwrap();
            let bank = SampleBank::new();
            let step = |state: &mut PatchState, rows: &mut [SeanceRow], pulse: bool| {
                let mut cv = CvFrame { run_v: 10., ..Default::default() };
                let mut audio = [[0.; 2]; NUM_LANES];
                if pulse {
                    cv.gate_v[0] = 10.;
                    cv.pitch_v[1] = -0.5;
                    audio[0][1] = -0.25;
                }
                state.set_shader_return(pulse.then_some(BusSignal::clocked(0, true)));
                state.step_frame(&cv, 120., 48000., &mut audio, [0.; 2], &bank, None, rows)
            };
            step(state, rows, false);
            assert_eq!(state.take_cable_activity(), CableActivity { read: 31, active: 0, clock: 0 });
            step(state, rows, true);
            for _ in 0..255 { step(state, rows, false); }
            assert_eq!(state.take_cable_activity(), CableActivity { read: 31, active: 31, clock: 3 });
            assert_eq!(state.take_cable_activity(), CableActivity::default());
            step(state, rows, true);
            state.reset_transport(rows);
            assert_eq!(state.take_cable_activity(), CableActivity::default());
            step(state, rows, true);
            state.set_graph(PatchGraph::default(), rows).unwrap();
            assert_eq!(state.take_cable_activity(), CableActivity::default());
        });
    }

    #[test]
    fn compiled_inputs_preserve_cable_order_stereo_and_connected_zero() {
        with_host(|state, rows| {
            let mut graph = PatchGraph::default();
            graph.node_count = 1;
            graph.nodes[0].id = 9;
            graph.nodes[0].module = PatchModule::BbLookup {
                family: LookupFamily::Walsh, shape: 0.0, phase: 0.0, seed: 0, jump_bit: 0,
            };
            for lane in 0..3 {
                graph.cables[lane] = PatchCable {
                    source: PatchSource::LaneAudio(lane as u8),
                    dest: PatchDest::NodeIn { node_id: 9, port: 1 },
                };
                graph.cables[3 + lane] = PatchCable {
                    source: PatchSource::LanePitch(lane as u8),
                    dest: PatchDest::NodeIn { node_id: 9, port: 3 },
                };
            }
            graph.cables[6] = PatchCable {
                source: PatchSource::TrackerByteBus,
                dest: PatchDest::NodeIn { node_id: 9, port: 0 },
            };
            graph.cable_count = 7;
            let cv = CvFrame { pitch_v: [1e20, -1e20, 0.25, 0.0, 0.0, 0.0, 0.0, 0.0], ..CvFrame::default() };
            let mut lanes = [[0.0; 2]; NUM_LANES];
            lanes[0] = [1e20, -1e20];
            lanes[1] = [-1e20, 1e20];
            lanes[2] = [0.25, -0.375];
            for reordered in [false, true] {
                if reordered {
                    graph.cables.swap(1, 2);
                    graph.cables.swap(4, 5);
                }
                state.set_graph(graph, rows).unwrap();
                for scan in [false, true] {
                    state.scan_inputs_for_test = scan;
                    let pair = if reordered { [0.0, 0.0] } else { [0.25, -0.375] };
                    assert_eq!(state.read_audio_input(&mut |_, x| x, 0, 1, &cv, false, &lanes, [0.0; 2]), Some(pair));
                    assert_eq!(state.read_cv_input(0, 3, &cv, false, &lanes, [0.0; 2]),
                        Some(if reordered { 0.0 } else { 0.25 }));
                    assert_eq!(state.read_audio_input(&mut |_, x| x, 0, 1, &cv, false, &[[0.0; 2]; NUM_LANES], [0.0; 2]), Some([0.0; 2]));
                    assert_eq!(state.read_audio_input(&mut |_, x| x, 0, 0, &cv, false, &lanes, [0.0; 2]), None);
                    assert_eq!(state.read_cv_input(0, 2, &cv, false, &lanes, [0.0; 2]), None);
                    assert_eq!(state.read_cv_input(0, 9, &cv, false, &lanes, [0.0; 2]), None);
                    // Even a cancelling sum retains activity on each individual input.
                    assert_eq!(state.take_cable_activity().active, 0b11_1111);
                    for carrier in [None, Some(BusSignal::clocked(0, false)), Some(BusSignal::unclocked(0xa5))] {
                        assert_eq!(state.read_bus_input(0, 0, &cv, false, carrier), carrier);
                        let bits = state.take_cable_activity();
                        assert_eq!(bits.active, if carrier.is_some() { 1 << 6 } else { 0 });
                        assert_eq!(bits.clock, 0);
                    }
                }
            }
        });
    }

    #[test]
    fn compiled_inputs_match_scans_after_reorder_rewire_delete_bypass_and_preset_replacement() {
        with_host(|state, rows| {
            let mut reference = PatchState::new(48_000.0);
            reference.scan_inputs_for_test = true;
            let mut reference_rows: std::vec::Vec<_> = (0..MAX_SEANCE_SLOTS * 2)
                .map(|_| SeanceRow::default()).collect();
            let bank = SampleBank::new();
            let mut graph = PatchGraph::preset_beater_bessel_sympathetic_rig();
            let extra = [
                PatchCable { source: PatchSource::KitAudio, dest: PatchDest::NodeIn { node_id: 3, port: 0 } },
                PatchCable { source: PatchSource::LaneAudio(4), dest: PatchDest::NodeIn { node_id: 3, port: 0 } },
                PatchCable { source: PatchSource::LanePitch(1), dest: PatchDest::NodeIn { node_id: 3, port: 2 } },
                PatchCable { source: PatchSource::AutomationZ, dest: PatchDest::NodeIn { node_id: 3, port: 2 } },
            ];
            let start = usize::from(graph.cable_count);
            graph.cables[start..start + extra.len()].copy_from_slice(&extra);
            graph.cable_count += extra.len() as u8;
            let mut energy = 0.0;
            for phase in 0..8 {
                match phase {
                    1 => graph.nodes[..usize::from(graph.node_count)].reverse(),
                    2 => graph.cables[..usize::from(graph.cable_count)].reverse(),
                    3 => {
                        for cable in &mut graph.cables[..usize::from(graph.cable_count)] {
                            if cable.source == PatchSource::LaneGate(0) {
                                cable.source = PatchSource::LaneGate(2);
                            }
                        }
                        graph.nodes[graph.node_index(3).unwrap()].bypassed = true;
                    }
                    4 => {
                        let removed = graph.node_index(2).unwrap();
                        graph.nodes.copy_within(removed + 1..usize::from(graph.node_count), removed);
                        graph.node_count -= 1;
                        let mut kept = 0;
                        for index in 0..usize::from(graph.cable_count) {
                            let cable = graph.cables[index];
                            if matches!(cable.source, PatchSource::NodeOut { node_id: 2, .. })
                                || matches!(cable.dest, PatchDest::NodeIn { node_id: 2, .. }) {
                                continue;
                            }
                            graph.cables[kept] = cable;
                            kept += 1;
                        }
                        graph.cable_count = kept as u8;
                    }
                    5 => graph.enabled = false,
                    6 => {
                        graph.enabled = true;
                        graph.nodes[graph.node_index(3).unwrap()].bypassed = false;
                    }
                    7 => graph = PatchGraph::preset_genesis_1996_crt(),
                    _ => {}
                }
                state.set_graph(graph, rows).unwrap();
                reference.set_graph(graph, &mut reference_rows).unwrap();
                if phase == 2 {
                    let mut invalid = graph;
                    invalid.nodes[0].id = invalid.nodes[1].id;
                    assert_eq!(state.set_graph(invalid, rows), Err(RuntimeError::Graph));
                    // An invalid install must leave the previous connections usable.
                }
                for frame in phase * 256..(phase + 1) * 256 {
                    energy += routing_frame_matches_scan(state, &mut reference, rows,
                        &mut reference_rows, &bank, frame);
                }
            }
            assert!(energy > 1.0, "comparison must exercise audible audio");
        });
    }

    #[test]
    fn compiled_inputs_match_scans_for_delayed_feedback_and_all_runnable_presets() {
        with_host(|state, rows| {
            let mut reference = PatchState::new(48_000.0);
            reference.scan_inputs_for_test = true;
            let mut reference_rows: std::vec::Vec<_> = (0..MAX_SEANCE_SLOTS * 2)
                .map(|_| SeanceRow::default()).collect();
            let bank = SampleBank::new();
            let presets = [
                PatchGraph::preset_seance_spectral_feedback(),
                PatchGraph::preset_namagiri_k2000_phrase(),
                PatchGraph::preset_shield(),
                PatchGraph::preset_sigil(),
                PatchGraph::preset_watchtower(),
                PatchGraph::preset_dream(),
                PatchGraph::preset_yarrow_kamea(),
                PatchGraph::preset_parametron(),
                PatchGraph::preset_genesis_1996_crt(),
                PatchGraph::preset_beater_bessel_sympathetic_rig(),
                PatchGraph::preset_chladni_av_optical_loop(),
                PatchGraph::preset_ans_chladni_optical_loop(),
                PatchGraph::preset_twin_tonewheels_kb3_ans(),
                PatchGraph::preset_aquifer_pulsar_swarm(),
            ];
            let mut saw_delay = false;
            let mut saw_bus = false;
            let mut saw_nonzero_feedback = false;
            for mut graph in presets {
                for reordered in [false, true] {
                    if reordered {
                        graph.nodes[..usize::from(graph.node_count)].reverse();
                        graph.cables[..usize::from(graph.cable_count)].reverse();
                    }
                    state.set_graph(graph, rows).unwrap();
                    reference.set_graph(graph, &mut reference_rows).unwrap();
                    saw_delay |= state.graph.delayed_cables.iter().any(|&delayed| delayed);
                    for frame in 0..3072 {
                        routing_frame_matches_scan(state, &mut reference, rows,
                            &mut reference_rows, &bank, frame);
                        saw_bus |= state.cur_out.iter().any(|out| out.bus.iter().flatten().any(|bus| bus.word != 0));
                        saw_nonzero_feedback |= state.graph.cables[..usize::from(state.graph.cable_count)]
                            .iter().enumerate().any(|(index, cable)| {
                                if !state.graph.delayed_cables[index] {
                                    return false;
                                }
                                let PatchSource::NodeOut { node_id, port } = cable.source else {
                                    return false;
                                };
                                state.prev_out[state.graph.node_index(node_id).unwrap()].bus[usize::from(port)]
                                    .is_some_and(|bus| bus.word != 0)
                            });
                    }
                }
            }
            assert!(saw_delay, "exercise the previous-frame side of a feedback cycle");
            assert!(saw_bus, "exercise data as well as connected-zero bus values");
            assert!(saw_nonzero_feedback, "a delayed connection must carry nonzero feedback");
        });
    }

    #[test]
    fn percussion_direct_tracker_retriggers_match_explicit_hits_and_pickup_channels() {
        with_host(|state, rows| {
            let bank = SampleBank::new();
            let mut lanes = [[0.0; 2]; NUM_LANES];
            for is_membrane in [true, false] {
                let membrane_params = MembranePreset::TightFieldSnare.params();
                let beater_params = BeaterPreset::SubPunchClick.params();
                let module = if is_membrane {
                    PatchModule::BesselMembrane { base_hz: 110.0, params: membrane_params }
                } else {
                    PatchModule::BeaterImpulse { base_hz: 132.0, params: beater_params }
                };
                for direct_lane in [true, false] {
                    let mut graph = percussion_graph(module, u8::from(is_membrane));
                    if !direct_lane {
                        graph.cables[0].source = PatchSource::TransportRun;
                    }
                    state.set_graph(graph, rows).unwrap();
                    state.reset_transport(rows);
                    let mut membrane = MembraneVoice::default();
                    let mut beater = BeaterVoice::default();
                    let mut cv = CvFrame::default();
                    cv.gate_v[0] = 10.0;
                    cv.run_v = 10.0;
                    let mut energy = 0.0_f32;
                    for t in 0..512 {
                        // The other lane's onset must not retrigger this module.
                        cv.retrigger_mask = if t == 64 { 2 } else if t == 128 { 1 } else { 0 };
                        let trigger = (t == 0 || (direct_lane && t == 128)).then_some(1.0);
                        let expected = if is_membrane {
                            membrane.step_stereo(110.0, 48000.0, trigger, 0.0, &membrane_params)
                        } else {
                            [beater.step(132.0, 48000.0, trigger, None, &beater_params); 2]
                        };
                        let actual = state.step_frame(&cv, 120.0, 48000.0, &mut lanes,
                            [0.0; 2], &bank, None, rows);
                        assert_eq!(actual, expected, "membrane={is_membrane}, direct={direct_lane}, frame={t}");
                        if is_membrane {
                            assert_eq!(state.cur_out[0].audio[1], [actual[0]; 2]);
                            assert_eq!(state.cur_out[0].audio[2], [actual[1]; 2]);
                        }
                        energy += actual[0] * actual[0] + actual[1] * actual[1];
                    }
                    assert!(energy > 0.001);
                }
            }
        });
    }

    #[test]
    fn membrane_ringing_state_follows_id_through_reorder_bypass_remove_and_reuse() {
        with_host(|state, rows| {
            let params = MembranePreset::HollowCenterFrame.params();
            let module = |base_hz| PatchModule::BesselMembrane { base_hz, params };
            let mut graph = percussion_graph(module(91.0), 1);
            graph.node_count = 2;
            graph.nodes[1] = PatchNodeDef { id: 2, pos: [200.0, 0.0], bypassed: false, run_mode: leviathan_core::control::RunMode::Free, module: module(173.0) };
            graph.cables[2] = PatchCable {
                source: PatchSource::LaneGate(1),
                dest: PatchDest::NodeIn { node_id: 2, port: 1 },
            };
            graph.cable_count = 3;
            state.set_graph(graph, rows).unwrap();
            let owner_two = state.membrane_owner.iter().position(|&id| id == Some(2)).unwrap();
            let mut reference_two = MembraneVoice::default();
            let mut cv = CvFrame::default();
            let bank = SampleBank::new();
            let mut lanes = [[0.0; 2]; NUM_LANES];
            for t in 0..768 {
                if t == 128 {
                    graph.nodes.swap(0, 1);
                    state.set_graph(graph, rows).unwrap();
                }
                if t == 256 {
                    graph.nodes[graph.node_index(1).unwrap()].bypassed = true;
                    state.set_graph(graph, rows).unwrap();
                }
                if t == 384 {
                    graph.nodes[0] = graph.nodes[graph.node_index(2).unwrap()];
                    graph.node_count = 1;
                    graph.cables[0] = graph.cables[2];
                    graph.cable_count = 1;
                    state.set_graph(graph, rows).unwrap();
                }
                if t == 512 {
                    graph.nodes[1] = PatchNodeDef { id: 3, pos: [400.0, 0.0], bypassed: false, run_mode: leviathan_core::control::RunMode::Free, module: module(91.0) };
                    graph.node_count = 2;
                    state.set_graph(graph, rows).unwrap();
                }
                assert_eq!(state.membrane_owner[owner_two], Some(2));
                cv.gate_v[0] = if t < 16 { 10.0 } else { 0.0 };
                cv.gate_v[1] = cv.gate_v[0];
                let expected = reference_two.step_stereo(173.0, 48000.0,
                    (t == 0).then_some(1.0), 0.0, &params);
                state.step_frame(&cv, 120.0, 48000.0, &mut lanes, [0.0; 2], &bank, None, rows);
                let index = state.graph.node_index(2).unwrap();
                assert_eq!(state.cur_out[index].audio[0], expected, "frame {t}");
                if let Some(index) = state.graph.node_index(3) {
                    assert_eq!(state.cur_out[index].audio[0], [0.0; 2], "new ID inherited an old tail");
                }
            }
        });
    }

    #[test]
    fn percussion_cv_bytebus_and_excitation_ports_reach_their_models() {
        with_host(|state, rows| {
            let bank = SampleBank::new();
            let mut lanes = [[0.0; 2]; NUM_LANES];
            let mut cv = CvFrame::default();
            cv.run_v = 10.0;
            cv.gate_v[0] = 10.0;
            cv.pitch_v[1] = 1.0;
            cv.velocity_v[2] = 3.0;
            cv.z_v = 2.0;
            let params = MembraneParams { strike_radius: 0.2, air_cavity: 0.1,
                tension_glide: 0.2, sympathetic_gain: 0.5, ..MembraneParams::default() };
            let mut graph = percussion_graph(PatchModule::BesselMembrane { base_hz: 110.0, params }, 1);
            for (index, source, port) in [
                (2, PatchSource::LanePitch(1), 2),
                (3, PatchSource::LaneVel(2), 3),
                (4, PatchSource::AutomationZ, 4),
                (5, PatchSource::LaneAudio(5), 0),
            ] {
                graph.cables[index] = PatchCable { source, dest: PatchDest::NodeIn { node_id: 1, port } };
            }
            graph.cable_count = 6;
            state.set_graph(graph, rows).unwrap();
            let expected_params = MembraneParams { strike_radius: 0.5, air_cavity: 0.3,
                tension_glide: 0.36, ..params };
            let mut reference = MembraneVoice::default();
            for t in 0..256 {
                lanes[5] = if t < 4 { [0.25, -0.125] } else { [0.0; 2] };
                let expected = reference.step_stereo(220.0, 48000.0, (t == 0).then_some(1.0),
                    0.5 * (lanes[5][0] + lanes[5][1]), &expected_params);
                let actual = state.step_frame(&cv, 120.0, 48000.0, &mut lanes, [0.0; 2], &bank, None, rows);
                for ch in 0..2 { assert!((actual[ch] - expected[ch]).abs() < 1e-5, "membrane CV frame {t}"); }
            }

            let params = BeaterParams::default();
            let mut graph = percussion_graph(PatchModule::BeaterImpulse { base_hz: 132.0, params }, 0);
            for (index, source, port) in [
                (2, PatchSource::LanePitch(1), 1),
                (3, PatchSource::LaneVel(2), 2),
                (4, PatchSource::AutomationZ, 3),
                (5, PatchSource::TrackerByteBus, 4),
            ] {
                graph.cables[index] = PatchCable { source, dest: PatchDest::NodeIn { node_id: 1, port } };
            }
            graph.cable_count = 6;
            state.set_graph(graph, rows).unwrap();
            cv.pitch_v[1] = -1.0;
            cv.velocity_v[2] = 7.5;
            cv.z_v = 6.0;
            for bit in 0..8 { cv.bytebus_v[bit] = if 0xa5 & (1 << bit) != 0 { 10.0 } else { 0.0 }; }
            let expected_params = BeaterParams { algebra: BeaterAlgebra::XorPhaseByte,
                alg_index: params.alg_index + 0.2, ..params };
            let mut reference = BeaterVoice::default();
            for t in 0..256 {
                let (drum, click) = reference.step_pair(66.0, 48000.0, (t == 0).then_some(0.75),
                    Some(0xa5), &expected_params);
                let actual = state.step_frame(&cv, 120.0, 48000.0, &mut lanes, [0.0; 2], &bank, None, rows);
                for value in actual { assert!((value - drum).abs() < 1e-5, "beater CV frame {t}"); }
                for value in state.cur_out[0].audio[1] { assert!((value - click).abs() < 1e-5, "click output frame {t}"); }
            }
        });
    }

    #[test]
    fn percussion_transport_reset_clears_tails_and_membrane_bypass_preserves_dry_stereo() {
        with_host(|state, rows| {
            let bank = SampleBank::new();
            let mut lanes = [[0.0; 2]; NUM_LANES];
            let mut cv = CvFrame::default();
            for (module, port) in [
                (PatchModule::BesselMembrane { base_hz: 110.0, params: MembraneParams::default() }, 1),
                (PatchModule::BeaterImpulse { base_hz: 132.0, params: BeaterParams::default() }, 0),
            ] {
                state.set_graph(percussion_graph(module, port), rows).unwrap();
                cv.gate_v[0] = 10.0;
                for _ in 0..128 {
                    state.step_frame(&cv, 120.0, 48000.0, &mut lanes, [0.0; 2], &bank, None, rows);
                }
                state.reset_transport(rows);
                cv.gate_v[0] = 0.0;
                for _ in 0..64 {
                    assert_eq!(state.step_frame(&cv, 120.0, 48000.0, &mut lanes,
                        [0.0; 2], &bank, None, rows), [0.0; 2]);
                }
            }
            let mut graph = percussion_graph(PatchModule::BesselMembrane {
                base_hz: 110.0, params: MembraneParams::default()
            }, 1);
            graph.nodes[0].bypassed = true;
            graph.cables[0] = PatchCable {
                source: PatchSource::LaneAudio(3),
                dest: PatchDest::NodeIn { node_id: 1, port: 0 },
            };
            state.set_graph(graph, rows).unwrap();
            lanes[3] = [0.375, -0.125];
            assert_eq!(state.step_frame(&cv, 120.0, 48000.0, &mut lanes,
                [0.0; 2], &bank, None, rows), lanes[3]);
        });
    }

    #[test]
    fn beater_click_excites_membrane_through_preset_audio_cable() {
        with_host(|state, rows| {
            state.set_graph(PatchGraph::preset_beater_bessel_sympathetic_rig(), rows).unwrap();
            let bank = SampleBank::new();
            let mut lanes = [[0.0; 2]; NUM_LANES];
            let mut cv = CvFrame::default();
            cv.run_v = 10.0;
            cv.bytebus_v[0] = 10.0;
            let mut energy = [0.0_f32; 2];
            for t in 0..2048 {
                cv.gate_v[0] = if t < 32 { 10.0 } else { 0.0 };
                // No membrane gate: all excitation must come from Click Spike.
                let pair = state.step_frame(&cv, 120.0, 48000.0, &mut lanes,
                    [0.0; 2], &bank, None, rows);
                for ch in 0..2 {
                    assert!(pair[ch].is_finite());
                    energy[ch] += pair[ch] * pair[ch];
                }
            }
            assert!(energy.into_iter().all(|e| e > 0.0001), "{energy:?}");
        });
    }
    #[test]
    fn invalid_install_is_atomic_and_disabled_is_silent() {
        with_host(|state, rows| {
            let graph = PatchGraph::preset_genesis_1996_crt();
            state.set_graph(graph, rows).unwrap();
            let mut invalid = graph;
            invalid.nodes[0].id = invalid.nodes[1].id;
            assert_eq!(state.set_graph(invalid, rows), Err(RuntimeError::Graph));
            assert_eq!(*state.graph(), graph);
            let mut disabled = graph;
            disabled.enabled = false;
            state.set_graph(disabled, rows).unwrap();
            let mut lanes = [[0.3, -0.2]; NUM_LANES];
            assert_eq!(
                state.step_frame(
                    &CvFrame::default(),
                    120.0,
                    48000.0,
                    &mut lanes,
                    [0.0; 2],
                    &SampleBank::new(),
                    None,
                    rows
                ),
                [0.0; 2]
            );
            assert_eq!(lanes, [[0.3, -0.2]; NUM_LANES]);
        });
    }
    #[test]
    fn stable_id_preserves_state_and_outputs_when_nodes_reorder() {
        with_host(|state, rows| {
            let mut g = PatchGraph::preset_genesis_1996_crt();
            state.set_graph(g, rows).unwrap();
            state.prev_out[0].audio[0] = [0.125, -0.5];
            state.prev_out[1].audio[0] = [0.75, 0.125];
            g.nodes.swap(0, 1);
            assert!(g.compile());
            state.set_graph(g, rows).unwrap();
            assert_eq!(state.prev_out[1].audio[0], [0.125, -0.5]);
            assert_eq!(state.prev_out[0].audio[0], [0.75, 0.125]);
            let old = state.crt_owner;
            g.nodes.swap(0, 2);
            assert!(g.compile());
            state.set_graph(g, rows).unwrap();
            assert_eq!(old, state.crt_owner);
        });
    }
    #[test]
    fn direct_stereo_rail_has_no_added_gain_or_downmix() {
        with_host(|state, rows| {
            let mut g = PatchGraph::default();
            g.aux_gain = 1.0;
            g.cable_count = 1;
            g.cables[0] = PatchCable {
                source: PatchSource::LaneAudio(0),
                dest: PatchDest::MasterAuxReturn,
            };
            state.set_graph(g, rows).unwrap();
            let mut lanes = [[0.0; 2]; NUM_LANES];
            lanes[0] = [0.25, -0.125];
            let out = state.step_frame(
                &CvFrame::default(),
                120.0,
                48000.0,
                &mut lanes,
                [0.0; 2],
                &SampleBank::new(),
                None,
                rows,
            );
            assert_eq!(out, [0.25, -0.125]);
        });
    }
    #[test]
    fn seance_stereo_impulses_keep_exact_latency_in_wet_mix_zero_and_bypass() {
        with_host(|state, rows| {
            let bank = SampleBank::new();
            for size in FftSize::ALL {
                let latency = size.latency_samples();
                let input = |t| {
                    if t == 0 {
                        [0.5, 0.0]
                    } else if t == size.hop() + 3 {
                        [0.0, -0.375]
                    } else if t == size.samples() + 7 {
                        [0.25, 0.0]
                    } else {
                        [0.0; 2]
                    }
                };
                for (mix, bypassed) in [(1.0, false), (0.0, false), (1.0, true)] {
                    state
                        .set_graph(seance_graph(size, mix, bypassed), rows)
                        .unwrap();
                    state.reset_transport(rows);
                    for t in 0..latency + size.samples() * 2 {
                        let mut lanes = [[0.0; 2]; NUM_LANES];
                        lanes[0] = input(t);
                        let out = state.step_frame(
                            &CvFrame::default(),
                            120.0,
                            48_000.0,
                            &mut lanes,
                            [0.0; 2],
                            &bank,
                            None,
                            rows,
                        );
                        let expected = t.checked_sub(latency).map_or([0.0; 2], input);
                        for ch in 0..2 {
                            assert!((out[ch] - expected[ch]).abs() < 2e-4,
                                "{size:?} mix={mix} bypass={bypassed} t={t} ch={ch}: {out:?} != {expected:?}");
                        }
                    }
                }
            }
        });
    }

    #[test]
    fn seance_probe_reads_the_held_tone_after_input_stops_and_silence_after_release() {
        use crate::audio_analysis::StereoProbe;

        with_host(|state, rows| {
            const RATE: u32 = 48_000;
            let bank = SampleBank::new();
            for static_flag in [false, true] {
                let mut graph = seance_graph(FftSize::S1024, 1.0, false);
                if static_flag {
                    let PatchModule::Seance { slots, .. } = &mut graph.nodes[0].module else { unreachable!() };
                    slots[0] = SeanceSlotConfig::Freeze { active: true, drift: 0.0 };
                } else {
                    graph.cables[2] = PatchCable {
                        source: PatchSource::LaneGate(1),
                        dest: PatchDest::NodeIn { node_id: 1, port: 4 },
                    };
                    graph.cable_count = 3;
                }
                state.set_graph(graph, rows).unwrap();
                state.reset_transport(rows);
                let mut probes = core::array::from_fn::<_, 3, _>(|_| {
                    let mut probe = StereoProbe::new(RATE);
                    probe.set_spectrum_enabled(false);
                    probe
                });
                for t in 0..84_000 {
                    if static_flag && t == 57_600 {
                        let PatchModule::Seance { slots, .. } = &mut graph.nodes[0].module else { unreachable!() };
                        slots[0] = SeanceSlotConfig::Freeze { active: false, drift: 0.0 };
                        state.set_graph(graph, rows).unwrap();
                    }
                    let mut cv = CvFrame::default();
                    cv.gate_v[1] = if (19_200..57_600).contains(&t) { 10.0 } else { 0.0 };
                    let mut lanes = [[0.0; 2]; NUM_LANES];
                    if (7200..33_600).contains(&t) {
                        let sample = 0.3 * (core::f32::consts::TAU * (t % 64) as f32 / 64.0).sin();
                        lanes[0] = [sample; 2];
                    }
                    let output = state.step_frame(&cv, 120.0, RATE as f32, &mut lanes, [0.0; 2], &bank, None, rows);
                    if (24_000..31_200).contains(&t) {
                        probes[0].push(output);
                    } else if (40_800..48_000).contains(&t) {
                        probes[1].push(output);
                    } else if (72_000..79_200).contains(&t) {
                        probes[2].push(output);
                    }
                }
                let [live, held, released] = probes.each_mut().map(|probe| probe.finish().rms_dbfs[0]);
                std::eprintln!("Séance static={static_flag}: tone {live:.2}, held {held:.2}, release {released:.2} dBFS RMS");
                assert!(held > -36.0 && (held - live).abs() <= 2.0);
                assert!(released < held - 30.0);
            }
        });
    }

    #[test]
    fn seance_bypass_and_mix_edits_preserve_warm_spectral_state_and_act_clock_ownership() {
        with_host(|state, rows| {
            let size = FftSize::S512;
            let latency = size.latency_samples();
            let mut graph = seance_graph(size, 1.0, false);
            graph.nodes[0].module = PatchModule::Seance {
                size,
                seed: 17,
                mix: 1.0,
                release_ms: crate::patchbay::SEANCE_RELEASE_MS,
                slots: [
                    SeanceSlotConfig::Freeze {
                        active: true,
                        drift: 0.0,
                    },
                    SeanceSlotConfig::Bridge {
                        thresh_dbfs: -72.0,
                        hyst_db: 3.0,
                        slew_ms: 0.0,
                    },
                    SeanceSlotConfig::Off,
                    SeanceSlotConfig::Off,
                ],
            };
            // The second row is an uninterrupted wet reference with its own
            // physical L/R state. Only node 1's mix and bypass are edited.
            graph.node_count = 2;
            graph.nodes[1] = graph.nodes[0];
            graph.nodes[1].id = 2;
            graph.cable_count = 3;
            graph.cables[2] = PatchCable {
                source: PatchSource::LaneAudio(0),
                dest: PatchDest::NodeIn {
                    node_id: 2,
                    port: 0,
                },
            };
            state.set_graph(graph, rows).unwrap();
            let bank = SampleBank::new();
            let input = |t: usize| {
                [
                    ((t % 97) as f32 / 96.0 - 0.5) * 0.5,
                    ((t % 71) as f32 / 70.0 - 0.5) * -0.375,
                ]
            };
            let mut saw_reference_clock = false;
            let mut wet_energy = 0.0_f32;
            for t in 0..5120 {
                if let Some((bypassed, mix)) = match t {
                    2048 => Some((true, 1.0)),
                    2560 => Some((false, 0.0)),
                    3072 => Some((false, 0.375)),
                    3584 => Some((false, 1.0)),
                    4096 => Some((true, 1.0)),
                    4608 => Some((false, 1.0)),
                    _ => None,
                } {
                    graph.nodes[0].bypassed = bypassed;
                    if let PatchModule::Seance { mix: m, .. } = &mut graph.nodes[0].module {
                        *m = mix;
                    }
                    state.set_graph(graph, rows).unwrap();
                }
                let mut lanes = [[0.0; 2]; NUM_LANES];
                lanes[0] = input(t);
                let out = state.step_frame(
                    &CvFrame::default(),
                    120.0,
                    48_000.0,
                    &mut lanes,
                    [0.0; 2],
                    &bank,
                    None,
                    rows,
                );
                let wet = state.cur_out[1].audio[0];
                let dry = t.checked_sub(latency).map_or([0.0; 2], input);
                let PatchModule::Seance { mix, .. } = graph.nodes[0].module else {
                    unreachable!()
                };
                let mix = if graph.nodes[0].bypassed { 0.0 } else { mix };
                for ch in 0..2 {
                    let expected = dry[ch] + (wet[ch] - dry[ch]) * mix;
                    assert!(
                        (out[ch] - expected).abs() < 1e-6,
                        "t={t} ch={ch}: {} != {expected}",
                        out[ch]
                    );
                    wet_energy += wet[ch] * wet[ch];
                }
                let reference_bus = state.cur_out[1].bus[1].expect("Bridge remains connected");
                saw_reference_clock |= reference_bus.clk;
                let actual_bus = state.cur_out[0].bus[1].expect("Bypassed ACT remains connected");
                assert!(actual_bus.clocked);
                if graph.nodes[0].bypassed {
                    assert_eq!((actual_bus.word, actual_bus.clk), (0, false));
                } else {
                    assert_eq!(
                        (actual_bus.word, actual_bus.clk),
                        (reference_bus.word, reference_bus.clk)
                    );
                }
            }
            assert!(saw_reference_clock && wet_energy > 0.01);
        });
    }

    #[test]
    fn seance_size_edits_and_transport_reset_report_actual_rate_and_delayed_dry_history() {
        with_host(|state, rows| {
            assert_eq!(state.telemetry.sample_rate_hz, 48_000.0);
            let mut graph = seance_graph(FftSize::S512, 0.0, false);
            state.set_graph(graph, rows).unwrap();
            let bank = SampleBank::new();
            let input = |t: usize| {
                [
                    ((t % 29) as f32 - 14.0) / 32.0,
                    ((t % 37) as f32 - 18.0) / -64.0,
                ]
            };
            let mut reset_at = 0;
            for t in 0..3600 {
                let sample_rate = if t < 1000 {
                    48_000.0
                } else if t < 2000 {
                    44_100.0
                } else {
                    96_000.0
                };
                if let Some(new_size) = match t {
                    600 => Some(FftSize::S1024),
                    1800 => Some(FftSize::S512),
                    _ => None,
                } {
                    if let PatchModule::Seance { size, .. } = &mut graph.nodes[0].module {
                        *size = new_size;
                    }
                    state.set_graph(graph, rows).unwrap();
                }
                if t == 2400 {
                    state.reset_transport(rows);
                    reset_at = t;
                    assert_eq!(state.telemetry.sample_rate_hz, sample_rate);
                }
                let mut lanes = [[0.0; 2]; NUM_LANES];
                lanes[0] = input(t);
                let out = state.step_frame(
                    &CvFrame::default(),
                    120.0,
                    sample_rate,
                    &mut lanes,
                    [0.0; 2],
                    &bank,
                    None,
                    rows,
                );
                assert_eq!(state.telemetry.sample_rate_hz, sample_rate);
                let PatchModule::Seance { size, .. } = graph.nodes[0].module else {
                    unreachable!()
                };
                let expected = t
                    .checked_sub(size.latency_samples())
                    .filter(|&s| s >= reset_at)
                    .map_or([0.0; 2], input);
                assert_eq!(out, expected, "t={t}");
            }
            graph.enabled = false;
            state.set_graph(graph, rows).unwrap();
            assert_eq!(state.telemetry.sample_rate_hz, 96_000.0);
            let mut lanes = [[0.0; 2]; NUM_LANES];
            state.step_frame(
                &CvFrame::default(),
                120.0,
                88_200.0,
                &mut lanes,
                [0.0; 2],
                &bank,
                None,
                rows,
            );
            assert_eq!(state.telemetry.sample_rate_hz, 88_200.0);
        });
    }
    #[test]
    fn explicit_delayed_register_feedback_is_order_independent() {
        with_host(|state, rows| {
            let mut g = PatchGraph::default();
            g.node_count = 2;
            g.cable_count = 2;
            for i in 0..2 {
                g.nodes[i].id = (i + 1) as u16;
                g.nodes[i].module = PatchModule::BbRegister {
                    seed: (i + 1) as u8,
                    source: ClockSource::Auto,
                    rate_hz: 8.0,
                };
            }
            g.cables[0] = PatchCable {
                source: PatchSource::NodeOut {
                    node_id: 1,
                    port: 0,
                },
                dest: PatchDest::NodeIn {
                    node_id: 2,
                    port: 0,
                },
            };
            g.cables[1] = PatchCable {
                source: PatchSource::NodeOut {
                    node_id: 2,
                    port: 0,
                },
                dest: PatchDest::NodeIn {
                    node_id: 1,
                    port: 0,
                },
            };
            state.set_graph(g, rows).unwrap();
            assert!(state.graph().delayed_cables[0] && state.graph().delayed_cables[1]);
            let bank = SampleBank::new();
            let mut baseline = std::vec::Vec::new();
            for _ in 0..32 {
                let mut lanes = [[0.0; 2]; NUM_LANES];
                state.step_frame(
                    &CvFrame::default(),
                    120.0,
                    48000.0,
                    &mut lanes,
                    [0.0; 2],
                    &bank,
                    None,
                    rows,
                );
                baseline.push(state.telemetry.node_bus_words);
            }
            g.nodes.swap(0, 1);
            state.set_graph(g, rows).unwrap();
            state.reset_transport(rows);
            for expected in baseline {
                let mut lanes = [[0.0; 2]; NUM_LANES];
                state.step_frame(
                    &CvFrame::default(),
                    120.0,
                    48000.0,
                    &mut lanes,
                    [0.0; 2],
                    &bank,
                    None,
                    rows,
                );
                assert_eq!(state.telemetry.node_bus_words[0], expected[1]);
                assert_eq!(state.telemetry.node_bus_words[1], expected[0]);
            }
        });
    }
    #[test]
    fn unsupported_capture_never_silently_runs() {
        let mut g = PatchGraph::default();
        g.node_count = 1;
        g.nodes[0].id = 9;
        g.nodes[0].module = PatchModule::OtisCapture {
            slot: 0,
            beats: 1.0,
            source: OtisCaptureSource::ExternalIn,
            gain: 1.0,
            arm_latch: 0,
        };
        assert_eq!(
            validate_runtime(&g),
            Err(RuntimeError::UnsupportedModule(9))
        );
        g.enabled = false;
        assert_eq!(validate_runtime(&g), Ok(()));
    }

    #[test]
    fn incomplete_fan_and_bus_bit_jump_are_explicitly_rejected() {
        let mut graph = PatchGraph::default();
        graph.node_count = 1;
        graph.nodes[0].id = 9;
        graph.nodes[0].module = PatchModule::BbFan {
            length: 32,
            count_down: false,
            seed: 0,
            hold_unselected: false,
            glitch: false,
            source: ClockSource::Auto,
            rate_hz: 8.0,
        };
        assert_eq!(
            validate_runtime(&graph),
            Err(RuntimeError::UnsupportedModule(9))
        );
        graph.enabled = false;
        assert_eq!(validate_runtime(&graph), Ok(()));
        graph.enabled = true;
        for jump_bit in 0..=7 {
            graph.nodes[0].module = PatchModule::BbLookup {
                family: crate::bytebus_lab::LookupFamily::Curve,
                shape: 0.0,
                phase: 0.0,
                seed: 0,
                jump_bit,
            };
            let expected = if jump_bit == 0 {
                Ok(())
            } else {
                Err(RuntimeError::UnsupportedParameter(9))
            };
            assert_eq!(validate_runtime(&graph), expected);
        }
    }

    #[test]
    fn unpatched_lookup_address_is_neutral_for_every_family() {
        with_host(|state, rows| {
            let mut graph = PatchGraph::default();
            graph.node_count = 1;
            graph.nodes[0].id = 1;
            graph.cable_count = 1;
            graph.aux_gain = 1.0;
            graph.cables[0] = PatchCable {
                source: PatchSource::NodeOut {
                    node_id: 1,
                    port: 1,
                },
                dest: PatchDest::MasterAuxReturn,
            };
            let bank = SampleBank::new();
            for family in crate::bytebus_lab::LookupFamily::ALL {
                graph.nodes[0].module = PatchModule::BbLookup {
                    family,
                    shape: 32.0,
                    phase: 0.25,
                    seed: 73,
                    jump_bit: 0,
                };
                state.set_graph(graph, rows).unwrap();
                let out = state.step_frame(
                    &CvFrame::default(),
                    120.0,
                    48000.0,
                    &mut [[0.0; 2]; NUM_LANES],
                    [0.0; 2],
                    &bank,
                    None,
                    rows,
                );
                assert_eq!(out, [0.0; 2], "{family:?}");
                assert_eq!(state.telemetry.node_bus_words[0], Some(0x80));
            }
        });
    }

    #[test]
    fn stopped_tracker_bus_holds_clock_ownership_and_independent_clocks_continue() {
        with_host(|state, rows| {
            let mut graph = PatchGraph::default();
            graph.node_count = 2;
            for i in 0..2 {
                graph.nodes[i].id = (i + 1) as u16;
                graph.nodes[i].module = PatchModule::BbCounter {
                    mode: crate::bytebus_lab::CounterRunMode::Loop,
                    inc: 1,
                    modulus: 256,
                    seed: 0,
                    source: if i == 0 {
                        ClockSource::Auto
                    } else {
                        ClockSource::Internal
                    },
                    rate_hz: 2048.0,
                };
            }
            graph.cable_count = 2;
            graph.cables[0] = PatchCable {
                source: PatchSource::TrackerByteBus,
                dest: PatchDest::NodeIn {
                    node_id: 1,
                    port: 0,
                },
            };
            graph.cables[1] = PatchCable {
                source: PatchSource::TrackerByteBus,
                dest: PatchDest::LaneByteBus(0),
            };
            state.set_graph(graph, rows).unwrap();
            let bank = SampleBank::new();
            let mut cv = CvFrame::default();
            cv.run_v = 10.0;
            cv.bytebus_v[0] = 10.0;
            let mut step = |state: &mut PatchState, cv: &CvFrame| {
                state.step_frame(
                    cv,
                    120.0,
                    48000.0,
                    &mut [[0.0; 2]; NUM_LANES],
                    [0.0; 2],
                    &bank,
                    None,
                    rows,
                );
            };
            step(state, &cv);
            cv.bytebus_v[8] = 10.0;
            step(state, &cv);
            assert_eq!(state.telemetry.node_bus_words[0], Some(1));

            // The tracker emits a zero word on stop. The connected rail must
            // remain present and hold its last running word without a clock.
            cv = CvFrame::default();
            for _ in 0..64 {
                step(state, &cv);
                assert_eq!(state.telemetry.node_bus_words[0], Some(1));
                assert_eq!(state.pre_voice().lane_bytebus[0], Some(1));
            }
            assert!(state.telemetry.node_bus_words[1].unwrap() > 0);
            cv.run_v = 10.0;
            cv.bytebus_v[0] = 10.0;
            step(state, &cv);
            cv.bytebus_v[8] = 10.0;
            step(state, &cv);
            assert_eq!(state.telemetry.node_bus_words[0], Some(2));
        });
    }

    #[test]
    fn direct_tracker_gate_retriggers_k2000_at_same_pitch_without_a_low_gap() {
        with_host(|state, rows| {
            let mut graph = PatchGraph::default();
            graph.node_count = 1;
            graph.nodes[0].id = 1;
            graph.nodes[0].module = PatchModule::K2000Vast {
                preset: K2000Preset::GrandAndStrings,
                mono: false,
                portamento_keys_s: 0.0,
                gain: 1.0,
            };
            graph.cable_count = 2;
            graph.cables[0] = PatchCable {
                source: PatchSource::LaneGate(0),
                dest: PatchDest::NodeIn {
                    node_id: 1,
                    port: 1,
                },
            };
            graph.cables[1] = PatchCable {
                source: PatchSource::LanePitch(0),
                dest: PatchDest::NodeIn {
                    node_id: 1,
                    port: 0,
                },
            };
            state.set_graph(graph, rows).unwrap();
            let bank = SampleBank::new();
            let mut cv = CvFrame::default();
            cv.gate_v[0] = 10.0;
            let mut step = |state: &mut PatchState, cv: &CvFrame| {
                state.step_frame(
                    cv,
                    120.0,
                    48000.0,
                    &mut [[0.0; 2]; NUM_LANES],
                    [0.0; 2],
                    &bank,
                    None,
                    rows,
                );
            };
            for _ in 0..128 {
                step(state, &cv);
            }
            let layers = state.k2000_pool[0].pool.active_layers();
            assert!(layers > 0);
            cv.retrigger_mask = 1 << 1;
            step(state, &cv);
            assert_eq!(state.k2000_pool[0].pool.active_layers(), layers);
            cv.retrigger_mask = 1;
            step(state, &cv);
            // A fresh polyphonic event starts a new layer set while the old
            // set releases; a held same-note gate alone starts no new voices.
            assert!(state.k2000_pool[0].pool.active_layers() > layers);
            assert_eq!(state.k2000_pool[0].note, Some(60));
        });
    }

    #[test]
    fn direct_tracker_gate_retriggers_decayed_pvx_without_a_low_gap() {
        with_host(|state, rows| {
            let mut graph = PatchGraph::default();
            graph.node_count = 1;
            graph.nodes[0].id = 1;
            graph.nodes[0].module = PatchModule::PvxVoice {
                wave_mix: 0.5,
                cutoff: 0.5,
                resonance: 0.2,
                drive: 0.0,
                bandpass: false,
                decay: 0.0,
            };
            graph.cable_count = 2;
            graph.aux_gain = 1.0;
            graph.cables[0] = PatchCable {
                source: PatchSource::LaneGate(0),
                dest: PatchDest::NodeIn {
                    node_id: 1,
                    port: 1,
                },
            };
            graph.cables[1] = PatchCable {
                source: PatchSource::NodeOut {
                    node_id: 1,
                    port: 0,
                },
                dest: PatchDest::MasterAuxReturn,
            };
            state.set_graph(graph, rows).unwrap();
            let bank = SampleBank::new();
            let mut cv = CvFrame::default();
            cv.gate_v[0] = 10.0;
            let mut step = |state: &mut PatchState, cv: &CvFrame| {
                state.step_frame(
                    cv,
                    120.0,
                    48000.0,
                    &mut [[0.0; 2]; NUM_LANES],
                    [0.0; 2],
                    &bank,
                    None,
                    rows,
                )[0]
                .abs()
            };
            for _ in 0..24000 {
                step(state, &cv);
            }
            cv.retrigger_mask = 1 << 1;
            assert!(step(state, &cv) < 1.0e-8);
            cv.retrigger_mask = 1;
            let mut peak = step(state, &cv);
            cv.retrigger_mask = 0;
            for _ in 0..512 {
                peak = peak.max(step(state, &cv));
            }
            assert!(peak > 0.01);
            assert_eq!(cv.gate_v[0], 10.0);
        });
    }

    #[test]
    fn patch_rail_routes_audio_gate_pitch_and_bytebus_on_the_upper_lanes() {
        with_host(|state, rows| {
            let cables = [
                PatchCable { source: PatchSource::LaneAudio(6), dest: PatchDest::LaneAudioReturn(7) },
                PatchCable { source: PatchSource::LaneAudio(7), dest: PatchDest::LaneAudioReturn(6) },
                PatchCable { source: PatchSource::LaneGate(6), dest: PatchDest::LaneGateOverride(7) },
                PatchCable { source: PatchSource::LanePitch(7), dest: PatchDest::LanePitchMod(6) },
                PatchCable { source: PatchSource::TrackerByteBus, dest: PatchDest::LaneByteBus(7) },
            ];
            let mut graph = PatchGraph { cable_count: cables.len() as u8, ..PatchGraph::default() };
            graph.lane_return_modes[7] = crate::patchbay::LaneReturnMode::Replace;
            graph.cables[..cables.len()].copy_from_slice(&cables);
            state.set_graph(graph, rows).unwrap();

            let mut cv = CvFrame {
                run_v: 10.0,
                retrigger_mask: 1 << 6,
                bytebus_v: leviathan_core::encode_bytebus_frame(0xc0, true),
                ..CvFrame::default()
            };
            cv.gate_v[6] = 10.0;
            cv.pitch_v[7] = 0.75;
            let mut lanes = [[0.0; 2]; NUM_LANES];
            lanes[6] = [0.25, -0.5];
            lanes[7] = [-0.125, 0.375];
            state.step_frame(&cv, 120.0, 48_000.0, &mut lanes, [0.0; 2], &SampleBank::new(), None, rows);
            assert_eq!(lanes[6], [0.125, -0.125]);
            assert_eq!(lanes[7], [0.25, -0.5]);
            let pending = state.pre_voice();
            assert_eq!(pending.gate_override[7], Some(true));
            assert_eq!(pending.pitch_add_voct[6], 0.75);
            assert_eq!(pending.retrigger_mask, 1 << 7);
            assert_eq!(pending.lane_bytebus[7], Some(0xc0));
        });
    }

    #[test]
    fn gate_override_carries_only_its_source_event_with_the_delayed_level() {
        with_host(|state, rows| {
            let mut graph = PatchGraph::default();
            graph.cable_count = 2;
            graph.cables[0] = PatchCable {
                source: PatchSource::LaneGate(1),
                dest: PatchDest::LaneGateOverride(0),
            };
            graph.cables[1] = PatchCable {
                source: PatchSource::TransportRun,
                dest: PatchDest::LaneGateOverride(2),
            };
            state.set_graph(graph, rows).unwrap();
            assert_eq!(state.pre_voice().retrigger_mask, 0);
            assert_eq!(state.pre_voice().gate_override[0], None);
            let bank = SampleBank::new();
            let mut cv = CvFrame::default();
            cv.run_v = 10.0;
            cv.gate_v[1] = 10.0;
            cv.retrigger_mask = 0b111;
            let mut step = |state: &mut PatchState, cv: &CvFrame| {
                state.step_frame(
                    cv,
                    120.0,
                    48000.0,
                    &mut [[0.0; 2]; NUM_LANES],
                    [0.0; 2],
                    &bank,
                    None,
                    rows,
                );
            };
            step(state, &cv);
            let pending = state.pre_voice();
            assert_eq!(pending.gate_override[0], Some(true));
            assert_eq!(pending.gate_override[2], Some(true));
            assert_eq!(pending.retrigger_mask, 1);
            // Only the source event follows its cable. A destination's own
            // note rhythm cannot retrigger a constant run gate or another lane.
            cv.retrigger_mask = 0b101;
            step(state, &cv);
            assert_eq!(state.pre_voice().retrigger_mask, 0);
            assert_eq!(state.pre_voice().gate_override[0], Some(true));
            cv.gate_v[1] = 0.0;
            cv.retrigger_mask = 0b010;
            step(state, &cv);
            assert_eq!(state.pre_voice().gate_override[0], Some(false));
            assert_eq!(state.pre_voice().retrigger_mask, 0);
        });
    }

    #[test]
    fn empty_graph_step_is_silent_and_deterministic() {
        with_host(|state, rows| {
            let out = state.step_frame(
                &CvFrame::default(),
                120.0,
                48000.0,
                &mut [[0.0; 2]; NUM_LANES],
                [0.0; 2],
                &SampleBank::new(),
                None,
                rows,
            );
            assert_eq!(out, [0.0; 2]);
            assert_eq!(state.pre_voice().retrigger_mask, 0);
            for o in state.pre_voice().gate_override {
                assert_eq!(o, None);
            }
        });
    }

    #[test]
    fn set_graph_rejects_short_rows_storage() {
        with_host(|state, rows| {
            let graph = PatchGraph::preset_genesis_1996_crt();
            let short: &mut [SeanceRow] = &mut rows[..1];
            assert_eq!(state.set_graph(graph, short), Err(RuntimeError::Storage));
        });
    }

    #[test]
    fn step_frame_with_nonfinite_rate_stays_finite() {
        with_host(|state, rows| {
            let out = state.step_frame(
                &CvFrame::default(),
                120.0,
                f32::NAN,
                &mut [[0.0; 2]; NUM_LANES],
                [0.0; 2],
                &SampleBank::new(),
                None,
                rows,
            );
            assert!(out[0].is_finite() && out[1].is_finite());
        });
    }

    #[test]
    fn esq1_components_patch_together_and_replay_after_reset() {
        use crate::esq1::{EnvRegs, Esq1Patch, LfoRegs, LfoWave, ModSrc};
        with_host(|state, rows| {
            let bank = SampleBank::new();
            let mut graph = PatchGraph::default();
            graph.aux_gain = 1.0;
            let modules = [
                PatchModule::Esq1Osc { patch: Esq1Patch::default(), sources: [4, 1] },
                PatchModule::Esq1Lfo {
                    regs: LfoRegs::new(40, 63, 63, 0, LfoWave::Triangle, true, false, ModSrc::Off),
                },
                PatchModule::Esq1Filter { cutoff_hz: 2000.0, resonance: 0.2 },
                PatchModule::Esq1Envelope {
                    env: EnvRegs::new(63, 63, 63, 0, 0, 0, 0, 0, 0, 0), reset: true,
                },
                PatchModule::Esq1Dca { level: 1.0, pan: -1.0 },
            ];
            for (i, module) in modules.into_iter().enumerate() {
                graph.nodes[i].id = i as u16 + 1;
                graph.nodes[i].module = module;
                graph.node_count += 1;
            }
            let output = |node_id| PatchSource::NodeOut { node_id, port: 0 };
            let input = |node_id, port| PatchDest::NodeIn { node_id, port };
            for (source, dest) in [
                (PatchSource::LanePitch(0), input(1, 0)),
                (output(1), input(3, 0)),
                (output(2), input(3, 1)),
                (PatchSource::LaneGate(0), input(4, 0)),
                (output(3), input(5, 0)),
                (output(4), input(5, 1)),
                (output(5), PatchDest::MasterAuxReturn),
            ] {
                graph.cables[usize::from(graph.cable_count)] = PatchCable { source, dest };
                graph.cable_count += 1;
            }
            state.set_graph(graph, rows).unwrap();
            let mut first = [0.0; 2048];
            for pass in 0..2 {
                state.reset_transport(rows);
                let mut cv = CvFrame { run_v: 10.0, ..Default::default() };
                for (frame, sample) in first.iter_mut().enumerate() {
                    cv.gate_v[0] = if (64..1024).contains(&frame) { 10.0 } else { 0.0 };
                    let mut lanes = [[0.0; 2]; NUM_LANES];
                    let [l, r] = state.step_frame(&cv, 120.0, 48_000.0, &mut lanes, [0.0; 2], &bank, None, rows);
                    assert_eq!(r, 0.0);
                    if frame < 64 || frame > 1900 { assert_eq!(l, 0.0); }
                    if pass == 0 { *sample = l; } else { assert_eq!(*sample, l); }
                }
            }
            assert!(first.iter().any(|x| x.abs() > 0.001));
        });
    }

    fn esq1_module(patch: crate::esq1::Esq1Patch) -> PatchModule {
        PatchModule::Esq1Voice {
            patch, wave_scan_mode: false, bytebus_modes: false, performance: [0.0; 3],
        }
    }

    #[test]
    fn esq1_ports_match_poly_engine_with_retriggers_performance_and_optional_bus_modes() {
        use crate::esq1::{pack_srcs, Esq1Patch, ModSrc};
        with_host(|state, rows| {
            let bank = SampleBank::new();
            let mut patch = Esq1Patch::default();
            patch.filt.pan = 3;
            patch.filt.filt_srcs = pack_srcs(ModSrc::Wheel, ModSrc::XCtrl);
            patch.filt.mod1_depth = 24;
            patch.filt.mod2_depth = 7;
            patch.dcas[0].mod_srcs = pack_srcs(ModSrc::Pedal, ModSrc::Press);
            patch.dcas[0].mod1_depth = 17;
            patch.dcas[0].mod2_depth = 9;
            let performance = [0.7, 0.3, 0.5];
            for wave_scan_mode in [false, true] {
                for bytebus_modes in [false, true] {
                    for bus_connected in [false, true] {
                        let module = PatchModule::Esq1Voice { patch, wave_scan_mode, bytebus_modes, performance };
                        let mut graph = PatchGraph::default();
                        graph.aux_gain = 1.0;
                        graph.node_count = 1;
                        graph.nodes[0].id = 1;
                        graph.nodes[0].module = module;
                        for (source, dest) in [
                            (PatchSource::LaneAudio(1), PatchDest::NodeIn { node_id: 1, port: 0 }),
                            (PatchSource::LaneGate(0), PatchDest::NodeIn { node_id: 1, port: 1 }),
                            (PatchSource::LanePitch(0), PatchDest::NodeIn { node_id: 1, port: 2 }),
                            (PatchSource::AutomationZ, PatchDest::NodeIn { node_id: 1, port: 3 }),
                            (PatchSource::AutomationRoll, PatchDest::NodeIn { node_id: 1, port: 4 }),
                            (PatchSource::TrackerByteBus, PatchDest::NodeIn { node_id: 1, port: 5 }),
                            (PatchSource::NodeOut { node_id: 1, port: 0 }, PatchDest::MasterAuxReturn),
                            (PatchSource::NodeOut { node_id: 1, port: 1 }, PatchDest::LaneAudioReturn(6)),
                            (PatchSource::NodeOut { node_id: 1, port: 2 }, PatchDest::LanePitchMod(7)),
                        ] {
                            if !bus_connected && source == PatchSource::TrackerByteBus { continue; }
                            graph.cables[usize::from(graph.cable_count)] = PatchCable { source, dest };
                            graph.cable_count += 1;
                        }
                        state.set_graph(graph, rows).unwrap();
                        state.reset_transport(rows);
                        let mut reference = Esq1PolySynth::default();
                        let mut energy = 0.0;
                        for frame in 0..2048 {
                            let gate = (64..700).contains(&frame) || (800..1500).contains(&frame);
                            let retrigger = matches!(frame, 64 | 320 | 512 | 960 | 1280 | 1800);
                            let word = [0x00, 0x40, 0x80, 0xc0][frame / 512];
                            let mut cv = CvFrame { run_v: 10.0, z_v: 0.375, roll_v: 2.0, ..Default::default() };
                            cv.gate_v[0] = if gate { 7.0 } else { 0.0 };
                            cv.pitch_v[0] = if frame < 1024 { 0.0 } else { 0.5 };
                            // An unrelated lane event must never rotate this node's voice.
                            cv.retrigger_mask = if retrigger { 1 } else if frame == 400 { 2 } else { 0 };
                            for bit in 0..8 { cv.bytebus_v[bit] = if word & (1 << bit) != 0 { 10.0 } else { 0.0 }; }
                            let mut effective = patch;
                            if bytebus_modes && bus_connected {
                                effective.filt.mode_bits &= !(MODE_SYNC | MODE_AM);
                                if word & 0x40 != 0 { effective.filt.mode_bits |= MODE_SYNC; }
                                if word & 0x80 != 0 { effective.filt.mode_bits |= MODE_AM; }
                            }
                            let external = [0.0625, -0.03125];
                            let expected = reference.step_patchbay_event_with_performance(
                                &effective, Some(external), Some(cv.gate_v[0]), Some(cv.pitch_v[0]),
                                Some(cv.z_v), Some(cv.roll_v), bus_connected.then_some(word),
                                wave_scan_mode, 48_000.0, retrigger, performance,
                            );
                            let mut lanes = [[0.0; 2]; NUM_LANES];
                            lanes[1] = external;
                            let actual = state.step_frame(&cv, 120.0, 48_000.0, &mut lanes, [0.0; 2], &bank, None, rows);
                            assert_eq!(actual, expected.stereo, "frame {frame}, scan={wave_scan_mode}, modes={bytebus_modes}, bus={bus_connected}");
                            if frame < 64 { assert_eq!(actual, [0.0; 2], "external audio cannot open an idle voice's envelope"); }
                            assert_eq!(lanes[6], expected.raw_doc);
                            assert_eq!(state.pre_voice().pitch_add_voct[7], expected.env2_cv);
                            assert_eq!(lanes[1], external, "node mono fold must not alter the source stereo lane");
                            assert_eq!(state.graph.nodes[0].module, module, "CV/ByteBus overlays must not rewrite saved registers");
                            assert!(actual.into_iter().all(f32::is_finite));
                            energy += actual[0].abs() + actual[1].abs();
                        }
                        assert!(energy > 0.001);
                    }
                }
            }
        });
    }

    #[test]
    fn esq1_pool_follows_node_ids_through_edits_reorder_bypass_remove_and_reuse() {
        use crate::esq1::Esq1Patch;
        with_host(|state, rows| {
            let mut patch = Esq1Patch::default();
            let mut graph = percussion_graph(esq1_module(patch), 1);
            graph.node_count = 2;
            graph.nodes[1] = graph.nodes[0];
            graph.nodes[1].id = 2;
            graph.cables[2] = PatchCable { source: PatchSource::LaneGate(1), dest: PatchDest::NodeIn { node_id: 2, port: 1 } };
            graph.cable_count = 3;
            state.set_graph(graph, rows).unwrap();
            let stable_slot = state.esq1_owner.iter().position(|&id| id == Some(2)).unwrap();
            let mut reference = Esq1PolySynth::default();
            let mut cv = CvFrame { run_v: 10.0, gate_v: [10.0; NUM_LANES], ..Default::default() };
            let bank = SampleBank::new();
            for frame in 0..768 {
                if frame == 128 {
                    graph.nodes.swap(0, 1);
                    graph.nodes[0].pos = [330.0, 40.0];
                    state.set_graph(graph, rows).unwrap();
                }
                if frame == 192 {
                    patch.filt.cutoff = 82;
                    graph.nodes[graph.node_index(2).unwrap()].module = esq1_module(patch);
                    state.set_graph(graph, rows).unwrap();
                }
                if frame == 256 {
                    graph.nodes[graph.node_index(1).unwrap()].bypassed = true;
                    state.set_graph(graph, rows).unwrap();
                }
                if frame == 384 {
                    graph.nodes[0] = graph.nodes[graph.node_index(2).unwrap()];
                    graph.node_count = 1;
                    graph.cables[0] = graph.cables[2];
                    graph.cable_count = 1;
                    state.set_graph(graph, rows).unwrap();
                }
                if frame == 512 {
                    graph.nodes[1] = graph.nodes[0];
                    graph.nodes[1].id = 3;
                    graph.node_count = 2;
                    state.set_graph(graph, rows).unwrap();
                }
                if frame == 576 {
                    let before = *state.graph();
                    let mut invalid = graph;
                    invalid.nodes[2] = invalid.nodes[0];
                    invalid.nodes[2].id = 4;
                    invalid.node_count = 3;
                    assert_eq!(state.set_graph(invalid, rows), Err(RuntimeError::Graph));
                    assert_eq!(state.graph(), &before, "failed admission must leave the running graph intact");
                }
                assert_eq!(state.esq1_owner[stable_slot], Some(2));
                cv.gate_v[1] = if frame < 640 { 10.0 } else { 0.0 };
                let expected = reference.step_patchbay(
                    &patch, None, Some(cv.gate_v[1]), None, None, None, None, false, 48_000.0,
                );
                state.step_frame(&cv, 120.0, 48_000.0, &mut [[0.0; 2]; NUM_LANES], [0.0; 2], &bank, None, rows);
                let node = state.graph.node_index(2).unwrap();
                assert_eq!(state.cur_out[node].audio[0], expected.stereo, "stable node frame {frame}");
                assert_eq!(state.cur_out[node].cv[2], expected.env2_cv);
                if frame >= 512 {
                    let added = state.graph.node_index(3).unwrap();
                    assert_eq!(state.cur_out[added].audio[0], [0.0; 2], "new owner must not inherit a released voice");
                }
            }
            state.reset_transport(rows);
            cv.gate_v = [0.0; NUM_LANES];
            for _ in 0..32 {
                state.step_frame(&cv, 120.0, 48_000.0, &mut [[0.0; 2]; NUM_LANES], [0.0; 2], &bank, None, rows);
                assert!(state.cur_out[..2].iter().all(|out| out.audio[0] == [0.0; 2] && out.cv[2] == 0.0));
            }
        });
    }

    #[test]
    fn esq1_composition_pause_preserves_state_and_bypass_disable_reset_clear_it() {
        use crate::esq1::Esq1Patch;
        with_host(|state, rows| {
            let patch = Esq1Patch::default();
            let mut graph = percussion_graph(esq1_module(patch), 1);
            graph.nodes[0].run_mode = RunMode::Composition;
            state.set_graph(graph, rows).unwrap();
            let mut reference = Esq1PolySynth::default();
            let bank = SampleBank::new();
            let mut cv = CvFrame { run_v: 10.0, gate_v: [10.0; NUM_LANES], ..Default::default() };
            for _ in 0..512 {
                let expected = reference.step_patchbay(&patch, None, Some(10.0), None, None, None, None, false, 48_000.0);
                control_sample(state, rows, &cv, &bank);
                assert_eq!(state.cur_out[0].audio[0], expected.stereo);
            }
            let held_env = state.cur_out[0].cv[2];
            cv.run_v = 0.0;
            for frame in 0..256 {
                let output = control_sample(state, rows, &cv, &bank);
                assert_eq!(state.cur_out[0].cv[2], held_env);
                if frame >= 220 { assert_eq!(output, [0.0; 2]); }
            }
            cv.run_v = 10.0;
            for _ in 0..256 {
                let expected = reference.step_patchbay(&patch, None, Some(10.0), None, None, None, None, false, 48_000.0);
                control_sample(state, rows, &cv, &bank);
                assert_eq!(state.cur_out[0].audio[0], expected.stereo, "pause must not advance voices");
            }
            for reset_kind in 0..3 {
                match reset_kind {
                    0 => {
                        graph.nodes[0].bypassed = true;
                        state.set_graph(graph, rows).unwrap();
                        assert_eq!(control_sample(state, rows, &cv, &bank), [0.0; 2]);
                        graph.nodes[0].bypassed = false;
                        state.set_graph(graph, rows).unwrap();
                    }
                    1 => {
                        graph.enabled = false;
                        state.set_graph(graph, rows).unwrap();
                        assert_eq!(control_sample(state, rows, &cv, &bank), [0.0; 2]);
                        graph.enabled = true;
                        state.set_graph(graph, rows).unwrap();
                    }
                    _ => state.reset_transport(rows),
                }
                reference.reset();
                for _ in 0..128 {
                    let expected = reference.step_patchbay(&patch, None, Some(10.0), None, None, None, None, false, 48_000.0);
                    control_sample(state, rows, &cv, &bank);
                    assert_eq!(state.cur_out[0].audio[0], expected.stereo, "reset kind {reset_kind}");
                }
            }
        });
    }

    #[test]
    fn esq1_control_triggers_and_resets_reach_the_owned_poly_engine() {
        use crate::esq1::Esq1Patch;
        use leviathan_core::control::{ControlAction, ControlTarget, ControlValue};
        with_host(|state, rows| {
            let patch = Esq1Patch::default();
            let graph = controlled_graph(esq1_module(patch));
            state.set_graph(graph, rows).unwrap();
            let bank = SampleBank::new();
            let mut reference = Esq1PolySynth::default();
            let mut energy = 0.0;
            for frame in 0..1024 {
                let trigger = matches!(frame, 32 | 96 | 512);
                let reset = frame == 384;
                let mut cv = CvFrame { run_v: 10.0, ..Default::default() };
                if trigger || reset {
                    cv.controls.values[0] = ControlValue {
                        target: ControlTarget::Patch { node: 41, parameter: 0 },
                        action: if reset { ControlAction::Reset } else { ControlAction::Trigger },
                        ..Default::default()
                    };
                }
                if reset { reference.reset(); }
                let expected = reference.step_patchbay_event(
                    &patch, None, trigger.then_some(10.0), None, None, None, None,
                    false, 48_000.0, trigger,
                );
                let actual = control_sample(state, rows, &cv, &bank);
                assert_eq!(actual, expected.stereo, "control frame {frame}");
                if frame < 32 || reset { assert_eq!(actual, [0.0; 2]); }
                energy += actual[0].abs() + actual[1].abs();
            }
            assert!(energy > 0.001, "named Trigger must sound without a physical Gate cable");
        });
    }

    fn controlled_graph(module: PatchModule) -> PatchGraph {
        let mut graph = PatchGraph::default();
        graph.aux_gain = 1.0;
        graph.node_count = 1;
        graph.nodes[0].id = 41;
        graph.nodes[0].module = module;
        graph.cables[0] = PatchCable { source: PatchSource::NodeOut { node_id: 41, port: 0 }, dest: PatchDest::MasterAuxReturn };
        graph.cable_count = 1;
        graph
    }

    fn control_sample(state: &mut PatchState, rows: &mut [SeanceRow], cv: &CvFrame, bank: &SampleBank) -> [f32; 2] {
        state.step_frame(cv, 120.0, 48_000.0, &mut [[0.0; 2]; NUM_LANES], [0.0; 2], bank, None, rows)
    }

    #[test]
    fn parametron_ring_latches_the_tracker_byte_on_quench_and_on_its_clock() {
        with_host(|state, rows| {
            let bank = SampleBank::new();
            for quench_patched in [true, false] {
                let mut graph = PatchGraph::default();
                graph.node_count = 1;
                graph.aux_gain = 1.0;
                graph.nodes[0].id = 1;
                graph.nodes[0].module = PatchModule::Parametron { params: crate::parametron::Params {
                    vote: 0.0, drive: 1.0, ..Default::default()
                } };
                let input = |port| PatchDest::NodeIn { node_id: 1, port };
                let cables = [
                    (PatchSource::TrackerByteBus, input(5)),
                    (PatchSource::NodeOut { node_id: 1, port: 0 }, PatchDest::MasterAuxReturn),
                    (PatchSource::LaneGate(0), input(1)),
                ];
                for (source, dest) in cables.into_iter().take(if quench_patched { 3 } else { 2 }) {
                    graph.cables[usize::from(graph.cable_count)] = PatchCable { source, dest };
                    graph.cable_count += 1;
                }
                state.set_graph(graph, rows).unwrap();
                state.reset_transport(rows);
                let mut heard = 0.0_f32;
                let mut play = |state: &mut PatchState, rows: &mut [SeanceRow], word, strike: bool| {
                    for n in 0..14_400 {
                        let high = strike && n < 480;
                        let mut cv = CvFrame { run_v: 10.0, ..Default::default() };
                        cv.bytebus_v = leviathan_core::encode_bytebus_frame(word, high && !quench_patched);
                        cv.gate_v[0] = if high && quench_patched { 10.0 } else { 0.0 };
                        heard = heard.max(control_sample(state, rows, &cv, &bank)[0].abs());
                    }
                    state.cur_out[0]
                };
                let out = play(state, rows, 0xA5, true);
                assert_eq!(out.bus[1].unwrap().word, 0xA5);
                assert!(out.gate[3] && out.bus[1].unwrap().clk);
                assert_eq!(out.cv[2], 0.0, "four up, four down");
                // The byte moves on, but the ring keeps its own until the next quench.
                assert_eq!(play(state, rows, 0xFF, false).bus[1].unwrap().word, 0xA5);
                let out = play(state, rows, 0xFF, true);
                assert_eq!((out.bus[1].unwrap().word, out.cv[2]), (0xFF, 5.0));
                assert!(heard > 0.05);
            }
        });
    }

    #[test]
    fn shield_starter_casts_lane_one_and_a_lane_two_gate_spoils_it() {
        use leviathan_core::{EngineConfig, Pattern, TrackerEvaluator};
        const POINTS: u16 = 0xA349;
        with_host(|state, rows| {
            let bank = SampleBank::new();
            state.set_graph(PatchGraph::preset_shield(), rows).unwrap();
            assert_eq!(state.shield_frame(), crate::shield::EMPTY_FRAME);
            let mut points = Pattern::default();
            for i in 0..16 {
                let cell = &mut points.lanes[0][i];
                (cell.active, cell.gate_fraction) = (POINTS >> i & 1 == 1, 0.5);
            }
            let mut spoil = Pattern::default();
            for i in 8..16 {
                let cell = &mut spoil.lanes[1][i];
                (cell.active, cell.gate_fraction) = (true, 1.0);
            }
            let config = EngineConfig::default();
            let sr = config.sample_rate as f32;
            let mut tracker = TrackerEvaluator::new(config);
            tracker.playing = true;
            let mut words = [None; 64];
            let (mut heard, mut starts, mut botched) = (0.0_f32, 0, 0);
            let mut row = 0;
            loop {
                let cv = tracker.step_sample(if row < 64 { &points } else { &spoil });
                row = (cv.beat * 4.0 + 1e-9) as usize;
                if row >= 80 { break; }
                let audio = state.step_frame(&cv, 120.0, sr, &mut [[0.0; 2]; NUM_LANES], [0.0; 2], &bank, None, rows);
                assert!(audio.iter().all(|v| v.is_finite()));
                heard = heard.max(audio[0].abs());
                let out = &state.cur_out[0];
                starts += u32::from(out.gate[6]);
                assert_eq!(out.bus[3].is_some(), row >= 16);
                if let Some(figure) = out.bus[3].filter(|bus| bus.clk) {
                    words[row - 16] = Some(figure.word);
                }
                if row == 71 {
                    let [points, step, flaw, _] = state.shield_frame();
                    assert_eq!((points & 0xFFFF, step & 0xFF, flaw), (u32::from(POINTS), 55, 99));
                    assert!(!out.gate[5]);
                }
                if row == 75 {
                    assert!(out.gate[5]);
                    assert_eq!(state.shield_frame()[2], 5);
                    assert_eq!((out.cv[2] * 12.0).round(), 45.0 + 5.0 - 60.0, "root holds the true judge");
                    botched += 1;
                }
            }
            let (truth, spoiled) = (crate::shield::chart(POINTS, None), crate::shield::chart(POINTS, Some(5)));
            assert_eq!((truth[14], spoiled[14]), (6, 4));
            for (step, word) in words.into_iter().enumerate() {
                // The spoiling gate starts with step 56, where the judge is read.
                let chart = if step < 56 { truth } else { spoiled };
                assert_eq!(word, Some((step / 4) as u8 * 16 + chart[step / 4]), "step {step}");
            }
            assert!(heard > 0.05 && starts == 1 && botched > 0);
        });
    }

    #[test]
    fn gendyn_patch_replays_on_reset_and_reports_cycle_and_point() {
        with_host(|state, rows| {
            let bank = SampleBank::new();
            let mut graph = PatchGraph::default();
            graph.node_count = 1;
            graph.aux_gain = 1.0;
            graph.nodes[0].id = 1;
            let mut params = crate::MachineKind::Gendyn.spec().default_params();
            params[5] = 1.0;
            graph.nodes[0].module = PatchModule::Gendyn { params };
            for (source, dest) in [
                (PatchSource::LanePitch(0), PatchDest::NodeIn { node_id: 1, port: 0 }),
                (PatchSource::LaneGate(0), PatchDest::NodeIn { node_id: 1, port: 4 }),
                (PatchSource::TrackerByteBus, PatchDest::NodeIn { node_id: 1, port: 5 }),
                (PatchSource::LaneGate(1), PatchDest::NodeIn { node_id: 1, port: 6 }),
                (PatchSource::NodeOut { node_id: 1, port: 0 }, PatchDest::MasterAuxReturn),
            ] {
                graph.cables[usize::from(graph.cable_count)] = PatchCable { source, dest };
                graph.cable_count += 1;
            }
            state.set_graph(graph, rows).unwrap();
            let mut cv = CvFrame { run_v: 10.0, bytebus_v: leviathan_core::encode_bytebus_frame(0x33, false), ..Default::default() };
            cv.pitch_v[0] = 1.0;
            let mut first = [0.0; 2048];
            for pass in 0..2 {
                let mut pulses = 0;
                let mut held = None;
                for (i, saved) in first.iter_mut().enumerate() {
                    cv.gate_v[1] = if i < 4 { 10.0 } else { 0.0 };
                    cv.gate_v[0] = if i >= 1024 { 10.0 } else { 0.0 };
                    let mut lanes = [[0.0; 2]; NUM_LANES];
                    let [l, r] = state.step_frame(&cv, 120.0, 48000.0, &mut lanes, [0.0; 2], &bank, None, rows);
                    assert_eq!(l, r);
                    if pass == 0 { *saved = l; } else { assert_eq!(*saved, l); }
                    pulses += usize::from(state.cur_out[0].gate[1]);
                    let point = state.cur_out[0].cv[2];
                    if i >= 1024 { assert_eq!(*held.get_or_insert(point), point); }
                }
                assert_eq!(pulses, 22);
            }
            assert!(first.iter().any(|x| x.abs() > 0.01));
        });
    }

    #[test]
    fn disorder_ports_match_core_stereo_excitation_controls_retriggers_and_resets() {
        use crate::disorder_resonator::{DisorderParams, Topology};
        use leviathan_core::control::{ControlAction, ControlTarget, ControlValue};
        with_host(|state, rows| {
            let bank = SampleBank::new();
            for topology in [Topology::Chain, Topology::Ring, Topology::Grid] {
                for rate in [44_100.0, 48_000.0, 96_000.0] {
                    let params = DisorderParams { topology, pickup_spread: 0.4, input_gain: 1.3, ..Default::default() };
                    let module = PatchModule::DisorderResonator { base_hz: 261.625_58, params };
                    let mut graph = percussion_graph(module, 1);
                    for (offset, (source, port)) in [
                        (PatchSource::LanePitch(0), 0),
                        (PatchSource::LaneAudio(1), 2),
                        (PatchSource::LaneVel(0), 3),
                        (PatchSource::AutomationZ, 4),
                        (PatchSource::AutomationRoll, 5),
                        (PatchSource::LanePitch(1), 6),
                        (PatchSource::LanePitch(2), 7),
                        (PatchSource::TransportReset, 8),
                    ].into_iter().enumerate() {
                        graph.cables[offset + 2] = PatchCable { source, dest: PatchDest::NodeIn { node_id: 1, port } };
                    }
                    graph.cables[10] = PatchCable {
                        source: PatchSource::NodeOut { node_id: 1, port: 1 }, dest: PatchDest::LanePitchMod(7),
                    };
                    graph.cable_count = 11;
                    state.set_graph(graph, rows).unwrap();
                    state.reset_transport(rows);
                    let mut reference = DisorderResonator::default();
                    let mut effective = params;
                    effective.coupling = (params.coupling + 2.0 * 0.1).clamp(0.0, 1.0);
                    effective.disorder = (params.disorder - 0.1).clamp(0.0, 1.0);
                    effective.excite_position = (params.excite_position - 0.2 * 0.1).clamp(0.0, 1.0);
                    effective.pickup_position = (params.pickup_position + 0.3 * 0.1).clamp(0.0, 1.0);
                    let hz = 261.625_58 * (v_oct_to_hz(0.25) / 261.625_58);
                    let mut audible = 0.0;
                    for frame in 0..768 {
                        let mut cv = CvFrame {
                            run_v: 10.0,
                            pitch_v: [0.25, -0.2, 0.3, 0.0, 0.0, 0.0, 0.0, 0.0],
                            gate_v: [if (32..448).contains(&frame) { 10.0 } else { 0.0 }; NUM_LANES],
                            velocity_v: [6.0; NUM_LANES],
                            z_v: 2.0, roll_v: -1.0,
                            retrigger_mask: if frame == 128 { 1 } else { 0 },
                            reset_v: if (256..272).contains(&frame) { 10.0 } else { 0.0 },
                            ..Default::default()
                        };
                        if frame == 512 || frame == 640 {
                            cv.controls.values[0] = ControlValue {
                                target: ControlTarget::Patch { node: 1, parameter: 0 },
                                action: if frame == 512 { ControlAction::Trigger } else { ControlAction::Reset },
                                ..Default::default()
                            };
                        }
                        let mut lanes = [[0.0; 2]; NUM_LANES];
                        if (160..192).contains(&frame) {
                            lanes[1] = if frame % 2 == 0 { [0.2, -0.6] } else { [-0.1, 0.3] };
                        }
                        let expected = if frame == 256 || frame == 640 {
                            reference.reset();
                            [0.0; 2]
                        } else {
                            reference.process(hz, rate, matches!(frame, 32 | 128 | 512), 0.6, lanes[1], &effective)
                        };
                        let actual = state.step_frame(&cv, 120.0, rate, &mut lanes, [0.0; 2], &bank, None, rows);
                        // Every graph return flushes magnitudes below 1e-20;
                        // compare the core through that existing host boundary.
                        assert_eq!(actual, expected.map(flush_denorm), "{topology:?}, {rate} Hz, frame {frame}");
                        assert_eq!(state.pre_voice().pitch_add_voct[7], reference.energy().clamp(0.0, 1.0) * 10.0);
                        if frame < 32 || frame >= 640 { assert_eq!(actual, [0.0; 2]); }
                        audible += actual[0].abs() + actual[1].abs();
                        if frame == 200 {
                            assert_eq!(state.telemetry.disorder_snapshots, [None; MAX_DISORDER_SLOTS],
                                "site arrays are assembled only when telemetry is requested");
                            let snapshot = state.telemetry_snapshot().disorder_snapshots[0].unwrap();
                            assert_eq!(snapshot.node_id, 1);
                            assert_eq!(snapshot.energy, reference.site_energy());
                        }
                    }
                    assert!(audible > 0.0001);
                    assert_eq!(state.graph.nodes[0].module, module, "CV must not rewrite authored parameters");
                }
            }
        });
    }

    #[test]
    fn voicing_memory_matches_four_courses_and_respects_independent_locks() {
        use crate::cartridge::cathedral::{lookup, FACTORY, VOICING};
        use leviathan_core::control::{ControlTarget, ControlValue};
        let manual = [0., 4., 7., 11.];
        assert_eq!(lookup(&FACTORY, manual, 0.), manual);
        assert_eq!(lookup(&FACTORY, manual, 16.), FACTORY[15]);
        assert_eq!(lookup(&FACTORY, manual, 1.5), [0., 7., 13., 15.]);
        assert_eq!(lookup(&FACTORY, manual, f32::NAN), manual);
        with_host(|state, rows| {
            let mut graph = PatchGraph::preset_cathedral();
            graph.voicings[1] = [0., 0.12, 7., 7.18];
            graph.voicings[2] = [-12., -2., 12., 36.];
            let PatchModule::Cathedral { params } = &mut graph.nodes[0].module else { panic!() };
            params.program = 6.;
            let mut invalid = graph;
            invalid.voicings[15][3] = f32::NAN;
            assert!(!invalid.compile());
            let bank = SampleBank::new();
            let lock = |parameter, offset| ControlValue {
                target: ControlTarget::Patch { node: 1, parameter },
                base_mix: 0., offset, ..Default::default()
            };
            let mut render = |indexed: bool, reversed: bool| {
                state.set_graph(graph, rows).unwrap();
                state.reset_transport(rows);
                let mut cv = CvFrame { run_v: 10., ..Default::default() };
                let mut result = std::vec::Vec::new();
                for i in 0..12000 {
                    let slot = i / 4000;
                    let mut chord = graph.voicings[slot];
                    let override_note = i >= 8000;
                    if override_note { chord[2] = 5.25; }
                    let values = &mut cv.controls.values;
                    if indexed {
                        values[usize::from(reversed)] = lock(VOICING, (slot + 1) as f32);
                        if override_note { values[usize::from(!reversed)] = lock(0x130F, chord[2]); }
                    } else {
                        for (j, value) in chord.into_iter().enumerate() {
                            values[j] = lock(0x130D + j as u16, value);
                        }
                    }
                    let mut lanes = [[0.; 2]; NUM_LANES];
                    if i % 4000 == 0 { lanes[0] = [0.8, 0.5]; }
                    state.step_frame(&cv, 120., 48000., &mut lanes, [0.; 2], &bank, None, rows);
                    result.push(lanes[0]);
                }
                result
            };
            let reference = render(false, false);
            assert!(reference[100..].iter().any(|frame| frame[0].abs() > 1e-6));
            assert_eq!(reference, render(true, false));
            assert_eq!(reference, render(true, true));
        });
    }

    #[test]
    fn cathedral_feedback_only_delays_the_return_and_is_order_independent() {
        with_host(|state, rows| {
            let bank = SampleBank::new();
            let cv = CvFrame { run_v: 10.0, ..Default::default() };
            let mut graph = PatchGraph::preset_cathedral_waveset();
            assert!(graph.compile());
            assert_eq!(&graph.delayed_cables[..4], &[false, false, false, true]);
            let mut illegal = graph;
            illegal.cables[3].dest = PatchDest::NodeIn { node_id: 1, port: 0 };
            assert!(!illegal.compile());
            assert_eq!(illegal.compile_error, Some(GraphError::CombinationalCycle));
            let mut extra = graph;
            extra.nodes[2] = extra.nodes[0];
            extra.nodes[2].id = 3;
            extra.nodes[2].bypassed = true;
            extra.node_count = 3;
            assert!(!extra.compile());
            assert_eq!(extra.compile_error, Some(GraphError::ProcessorCapacity));
            let mut render = |graph: PatchGraph| {
                state.set_graph(graph, rows).unwrap();
                state.reset_transport(rows);
                let mut energy = 0.0;
                let mut frames = std::vec::Vec::new();
                for i in 0..12000 {
                    let mut lanes = [[0.0; 2]; NUM_LANES];
                    if i < 2400 { lanes[0] = [crate::voice::sine((i%120) as f32/120.0),0.0]; }
                    state.step_frame(&cv,120.0,48000.0,&mut lanes,[0.0;2],&bank,None,rows);
                    energy += state.prev_out[graph.node_index(2).unwrap()].audio[0][0].abs();
                    frames.push(lanes[0]);
                }
                assert!(energy>0.0);
                frames
            };
            let original = render(graph);
            graph.nodes.swap(0,1);
            assert!(graph.compile());
            assert_eq!(original,render(graph));
            graph.nodes[1].bypassed = true;
            state.set_graph(graph,rows).unwrap();
            let mut lanes = [[0.0;2];NUM_LANES];
            lanes[0] = [0.3,-0.5];
            state.step_frame(&cv,120.0,48000.0,&mut lanes,[0.0;2],&bank,None,rows);
            assert_eq!(lanes[0],[0.3,-0.5]);
            assert_eq!(state.prev_out[1].audio[1],[0.0;2]);
        });
    }

    #[test]
    fn transformation_presets_route_stereo_and_enforce_capacity() {
        with_host(|state, rows| {
            let bank = SampleBank::new();
            let cv = CvFrame { run_v: 10.0, ..Default::default() };
            for mut graph in [PatchGraph::preset_waveset(), PatchGraph::preset_tau()] {
                state.set_graph(graph, rows).unwrap();
                let mut energy = 0.0;
                for i in 0..5000 {
                    let mut lanes = [[0.0; 2]; NUM_LANES];
                    lanes[0][0] = crate::voice::sine((i % 120) as f32 / 120.0);
                    lanes[1] = [0.3 * lanes[0][0]; 2];
                    state.step_frame(&cv, 120.0, 48000.0, &mut lanes, [0.0; 2], &bank, None, rows);
                    assert_eq!(lanes[0][1], 0.0);
                    energy += lanes[0][0].abs();
                }
                assert!(energy > 1.0);
                graph.nodes[1] = graph.nodes[0];
                graph.nodes[1].id = 2;
                graph.nodes[1].bypassed = true;
                graph.node_count = 2;
                assert_eq!(state.set_graph(graph, rows), Err(RuntimeError::Graph));
                graph.node_count = 1;
                graph.nodes[0].bypassed = true;
                state.set_graph(graph, rows).unwrap();
                graph.nodes[0].bypassed = false;
                state.set_graph(graph, rows).unwrap();
                let mut lanes = [[0.0; 2]; NUM_LANES];
                state.step_frame(&cv, 120.0, 48000.0, &mut lanes, [0.0; 2], &bank, None, rows);
                assert_eq!(lanes[0], [0.0; 2]);
            }
        });
    }

    #[test]
    fn aggregate_returns_lane_audio_and_preserves_only_live_owners() {
        with_host(|state, rows| {
            let bank = SampleBank::new();
            let mut graph = PatchGraph::preset_aggregate();
            state.set_graph(graph, rows).unwrap();
            let cv = CvFrame { run_v: 10.0, ..Default::default() };
            let mut lanes = [[0.0; 2]; NUM_LANES];
            let mut energy = 0.0;
            for i in 0..1200 {
                lanes[0] = [crate::voice::sine(i as f32 / 80.0), 0.0];
                state.step_frame(&cv, 120.0, 48000.0, &mut lanes, [0.0; 2], &bank, None, rows);
                assert_eq!(lanes[0][1], 0.0);
                energy += lanes[0][0].abs();
            }
            assert!(energy > 1.0);
            let levels = state.telemetry_snapshot().aggregate_levels[0].unwrap();
            assert_eq!(levels.0, 1);
            assert!(levels.1[14] > 0.1);
            graph.nodes[1] = graph.nodes[0];
            graph.nodes[1].id = 2;
            graph.nodes[1].bypassed = true;
            graph.node_count = 2;
            graph.nodes.swap(0, 1);
            state.set_graph(graph, rows).unwrap();
            assert_eq!(state.telemetry_snapshot().aggregate_levels[0], Some(levels));
            graph.nodes[2] = graph.nodes[0];
            graph.nodes[2].id = 3;
            graph.node_count = 3;
            assert_eq!(state.set_graph(graph, rows), Err(RuntimeError::Graph));
            graph.node_count = 2;
            graph.nodes[1].bypassed = true;
            state.set_graph(graph, rows).unwrap();
            assert_eq!(state.telemetry_snapshot().aggregate_levels[0], Some((1, [0.0; 32])));
        });
    }

    #[test]
    fn disorder_edits_reorder_without_restriking_and_bypass_consumes_held_gate() {
        use crate::disorder_resonator::{DisorderParams, Topology};
        with_host(|state, rows| {
            let bank = SampleBank::new();
            let mut params = DisorderParams { pickup_position: 0.2, ..Default::default() };
            let mut graph = percussion_graph(PatchModule::DisorderResonator { base_hz: 220.0, params }, 1);
            state.set_graph(graph, rows).unwrap();
            let mut reference = DisorderResonator::default();
            let mut cv = CvFrame { run_v: 10.0, gate_v: [10.0; NUM_LANES], ..Default::default() };
            for frame in 0..640 {
                if frame == 128 {
                    params.coupling = 0.25;
                    params.disorder = 0.9;
                    params.decay_s = 8.0;
                    params.seed ^= 0x1357_2468;
                    params.topology = Topology::Chain;
                    graph.nodes[1] = graph.nodes[0];
                    graph.nodes[1].module = PatchModule::DisorderResonator { base_hz: 220.0, params };
                    graph.nodes[1].pos = [440.0, 60.0];
                    graph.nodes[0] = PatchGraph::default().nodes[0];
                    graph.nodes[0].id = 17;
                    graph.node_count = 2;
                    state.set_graph(graph, rows).unwrap();
                }
                if frame == 256 || frame == 320 {
                    graph.nodes[1].bypassed = frame == 256;
                    state.set_graph(graph, rows).unwrap();
                    reference.reset();
                }
                // A held tracker gate can explicitly retrigger after bypass.
                cv.retrigger_mask = if frame == 448 { 1 } else { 0 };
                let expected = if (256..320).contains(&frame) { [0.0; 2] } else {
                    reference.process(220.0, 48_000.0, frame == 0 || frame == 448, 1.0, [0.0; 2], &params)
                };
                let actual = control_sample(state, rows, &cv, &bank);
                assert_eq!(actual, expected, "edit/bypass frame {frame}");
                if (256..448).contains(&frame) { assert_eq!(actual, [0.0; 2]); }
            }
            assert_eq!(state.telemetry_snapshot().disorder_snapshots[0].unwrap().node_id, 1);
        });
    }

    #[test]
    fn disorder_composition_pause_preserves_body_while_free_node_keeps_decaying() {
        use crate::disorder_resonator::DisorderParams;
        with_host(|state, rows| {
            let bank = SampleBank::new();
            let params = DisorderParams { pickup_position: 0.2, ..Default::default() };
            let mut graph = percussion_graph(PatchModule::DisorderResonator { base_hz: 180.0, params }, 1);
            graph.nodes[0].run_mode = RunMode::Composition;
            graph.nodes[1] = graph.nodes[0];
            graph.nodes[1].id = 2;
            graph.nodes[1].run_mode = RunMode::Free;
            graph.node_count = 2;
            graph.cables[2] = PatchCable { source: PatchSource::LaneGate(1), dest: PatchDest::NodeIn { node_id: 2, port: 1 } };
            graph.cable_count = 3;
            state.set_graph(graph, rows).unwrap();
            let mut composition = DisorderResonator::default();
            let mut free = DisorderResonator::default();
            let mut cv = CvFrame { run_v: 10.0, gate_v: [10.0; NUM_LANES], ..Default::default() };
            for frame in 0..1024 {
                let paused = (256..768).contains(&frame);
                cv.run_v = if paused { 0.0 } else { 10.0 };
                let expected_free = free.process(180.0, 48_000.0, frame == 0, 1.0, [0.0; 2], &params);
                let expected_composition = if paused { None } else {
                    Some(composition.process(180.0, 48_000.0, frame == 0, 1.0, [0.0; 2], &params))
                };
                let actual = control_sample(state, rows, &cv, &bank);
                assert_eq!(state.cur_out[1].audio[0], expected_free, "free frame {frame}");
                if let Some(expected) = expected_composition {
                    assert_eq!(state.cur_out[0].audio[0], expected, "composition frame {frame}");
                }
                assert_eq!(state.disorder_pool[0].site_energy(), composition.site_energy());
                assert_eq!(state.disorder_pool[1].site_energy(), free.site_energy());
                if (480..768).contains(&frame) { assert_eq!(actual, [0.0; 2]); }
            }
            state.reset_transport(rows);
            assert!(state.disorder_pool.iter().all(|engine| engine.energy() == 0.0));
        });
    }

    #[test]
    fn disorder_paused_reset_and_bypass_do_not_defer_gate_edges_until_resume() {
        use crate::disorder_resonator::DisorderParams;
        use leviathan_core::control::{ControlAction, ControlTarget, ControlValue};
        with_host(|state, rows| {
            let bank = SampleBank::new();
            for bypass in [false, true] {
                for held_reset in [false, true] {
                    state.reset_transport(rows);
                    let mut graph = percussion_graph(PatchModule::DisorderResonator {
                        base_hz: 220.0,
                        params: DisorderParams { pickup_position: 0.2, ..Default::default() },
                    }, 1);
                    graph.nodes[0].run_mode = RunMode::Composition;
                    graph.cables[2] = PatchCable {
                        source: PatchSource::LaneGate(1),
                        dest: PatchDest::NodeIn { node_id: 1, port: 8 },
                    };
                    graph.cable_count = 3;
                    state.set_graph(graph, rows).unwrap();
                    let mut cv = CvFrame { run_v: 10.0, ..Default::default() };
                    cv.gate_v[0] = 10.0;
                    for _ in 0..64 { control_sample(state, rows, &cv, &bank); }
                    assert!(state.disorder_pool[0].energy() > 0.0, "the body must start ringing");
                    if bypass {
                        // Make a new Strike edge arrive only after pause/bypass.
                        cv.gate_v[0] = 0.0;
                        control_sample(state, rows, &cv, &bank);
                        graph.nodes[0].bypassed = true;
                        state.set_graph(graph, rows).unwrap();
                    } else {
                        cv.controls.values[0] = ControlValue {
                            target: ControlTarget::Patch { node: 1, parameter: 0 },
                            action: ControlAction::Reset,
                            ..Default::default()
                        };
                    }
                    cv.run_v = 0.0;
                    cv.gate_v[0] = 10.0;
                    cv.gate_v[1] = if held_reset { 10.0 } else { 0.0 };
                    control_sample(state, rows, &cv, &bank);
                    cv.controls = Default::default();
                    for _ in 0..32 {
                        control_sample(state, rows, &cv, &bank);
                        assert_eq!(state.disorder_pool[0].energy(), 0.0,
                            "pause must not excite a reset body: bypass={bypass}, reset={held_reset}");
                    }
                    if bypass {
                        graph.nodes[0].bypassed = false;
                        state.set_graph(graph, rows).unwrap();
                    }
                    // Re-enable while still paused, with both input levels held.
                    for _ in 0..4 { control_sample(state, rows, &cv, &bank); }
                    cv.run_v = 10.0;
                    if !held_reset {
                        for frame in 0..64 {
                            assert_eq!(control_sample(state, rows, &cv, &bank), [0.0; 2],
                                "held Strike must not become a new edge: bypass={bypass}, frame={frame}");
                            assert_eq!(state.disorder_pool[0].energy(), 0.0);
                        }
                    }
                    // A real tracker retrigger remains effective. With Reset
                    // held, test the first resumed sample: a deferred Reset edge
                    // would incorrectly swallow this new event.
                    cv.retrigger_mask = 1;
                    control_sample(state, rows, &cv, &bank);
                    assert!(state.disorder_pool[0].energy() > 0.0,
                        "a fresh retrigger must survive resume: bypass={bypass}, reset={held_reset}");
                    cv.retrigger_mask = 0;
                    let mut audible = 0.0;
                    for _ in 0..32 {
                        let output = control_sample(state, rows, &cv, &bank);
                        audible += output[0].abs() + output[1].abs();
                    }
                    assert!(audible > 1e-5, "the resumed instrument must remain playable");
                }
            }
        });
    }

    #[test]
    fn disorder_named_score_and_morph_change_live_coefficients_without_replacing_state() {
        use crate::disorder_resonator::DisorderParams;
        use leviathan_core::control::{ControlAction, ControlTarget, ControlValue};
        use leviathan_core::morph::{MorphBank, MorphEntry};
        use leviathan_core::morph_compiled::CompiledMorph;
        with_host(|state, rows| {
            let sample_bank = SampleBank::new();
            let params = DisorderParams { pickup_position: 0.2, ..Default::default() };
            let module = PatchModule::DisorderResonator { base_hz: 330.0, params };
            state.set_graph(controlled_graph(module), rows).unwrap();
            let coupling = ControlTarget::Patch { node: 41, parameter: 0xE01 };
            let gain = ControlTarget::Patch { node: 41, parameter: 0xEFF };
            let mut bank = MorphBank { active_a: 0, active_b: 1, ..Default::default() };
            bank.snapshots[1].entries[0] = MorphEntry { target: coupling, value: 0.75, depth: 1.0 };
            bank.snapshots[1].entries[1] = MorphEntry { target: gain, value: 0.25, depth: 1.0 };
            let plan = CompiledMorph::new(&bank);
            let mut reference = DisorderResonator::default();
            let mut audible = 0.0;
            for frame in 0..512 {
                let mut cv = CvFrame { run_v: 10.0, ..Default::default() };
                let score_coupling = if frame < 192 { 0.25 } else { 0.75 };
                cv.controls.values[0] = ControlValue { target: coupling, base_mix: 0.0, offset: score_coupling, ..Default::default() };
                cv.controls.values[1] = ControlValue { target: gain, base_mix: 0.0, offset: 0.5, ..Default::default() };
                if frame == 32 {
                    cv.controls.values[2] = ControlValue {
                        target: ControlTarget::Patch { node: 41, parameter: 0 }, action: ControlAction::Trigger,
                        ..Default::default()
                    };
                }
                let effective = DisorderParams { coupling: if frame < 192 { 0.5 } else { 0.75 }, ..params };
                let expected = reference.process(330.0, 48_000.0, frame == 32, 1.0, [0.0; 2], &effective)
                    .map(|sample| sample * 0.375);
                let actual = state.step_frame_with_loop_and_morph(&cv, 120.0, 48_000.0,
                    &mut [[0.0; 2]; NUM_LANES], [0.0; 2], &sample_bank, None, rows, &mut [], Some((&plan, 0.5)));
                assert_eq!(actual, expected, "named control/morph frame {frame}");
                audible += actual[0].abs();
            }
            assert!(audible > 0.001);
            assert_eq!(state.graph.nodes[0].module, module);
        });
    }

    #[test]
    fn disorder_node_removal_and_slot_reuse_do_not_transfer_old_energy() {
        use crate::disorder_resonator::DisorderParams;
        use leviathan_core::control::{ControlAction, ControlTarget, ControlValue};
        with_host(|state, rows| {
            let sample_bank = SampleBank::new();
            let params = DisorderParams { pickup_position: 0.2, ..Default::default() };
            let module = PatchModule::DisorderResonator { base_hz: 220.0, params };
            let mut graph = controlled_graph(module);
            graph.nodes[1] = graph.nodes[0];
            graph.nodes[1].id = 42;
            graph.node_count = 2;
            state.set_graph(graph, rows).unwrap();
            let mut surviving = DisorderResonator::default();
            for frame in 0..384 {
                let mut cv = CvFrame { run_v: 10.0, ..Default::default() };
                if frame == 0 {
                    for (index, node) in [41, 42].into_iter().enumerate() {
                        cv.controls.values[index] = ControlValue {
                            target: ControlTarget::Patch { node, parameter: 0 }, action: ControlAction::Trigger,
                            ..Default::default()
                        };
                    }
                }
                if frame == 128 {
                    graph.nodes[0] = graph.nodes[1];
                    graph.node_count = 1;
                    graph.cables[0].source = PatchSource::NodeOut { node_id: 42, port: 0 };
                    state.set_graph(graph, rows).unwrap();
                }
                if frame == 64 {
                    let before = *state.graph();
                    let mut rejected = graph;
                    rejected.nodes[2] = graph.nodes[1];
                    rejected.nodes[2].id = 43;
                    rejected.node_count = 3;
                    assert_eq!(state.set_graph(rejected, rows), Err(RuntimeError::Graph));
                    assert_eq!(state.graph(), &before, "capacity rejection must leave the active graph untouched");
                }
                if frame == 192 {
                    graph.nodes[1] = graph.nodes[0];
                    graph.nodes[1].id = 43;
                    graph.node_count = 2;
                    state.set_graph(graph, rows).unwrap();
                }
                let expected = surviving.process(220.0, 48_000.0, frame == 0, 1.0, [0.0; 2], &params);
                control_sample(state, rows, &cv, &sample_bank);
                let survivor = state.graph.node_index(42).unwrap();
                assert_eq!(state.cur_out[survivor].audio[0], expected, "survivor frame {frame}");
                if frame >= 192 {
                    let newcomer = state.graph.node_index(43).unwrap();
                    assert_eq!(state.cur_out[newcomer].audio[0], [0.0; 2]);
                    let snapshots = state.telemetry_snapshot().disorder_snapshots;
                    assert!(snapshots.iter().flatten().all(|snapshot| snapshot.node_id != 41));
                    assert!(snapshots.iter().flatten().any(|snapshot| snapshot.node_id == 43
                        && snapshot.energy.iter().all(|&energy| energy == 0.0)));
                }
            }
        });
    }

    #[test]
    fn coda_vowel_ports_match_core_distal_tap_envelope_and_slot_capacity() {
        use crate::coda_vowel::{CodaRhythm, CodaVowelParams, WhaleProfile};
        use leviathan_core::control::{ControlAction, ControlTarget, ControlValue};
        with_host(|state, rows| {
            let bank = SampleBank::new();
            for profile in [WhaleProfile::Ec1Corpus, WhaleProfile::Atwood, WhaleProfile::Pinchy] {
                for rate in [44_100.0, 48_000.0] {
                    let params = CodaVowelParams {
                        profile,
                        rhythm: CodaRhythm::SingleClick,
                        input_gain: 1.25,
                        stereo_spread: 0.4,
                        ..Default::default()
                    };
                    let module = PatchModule::CodaVowel { params };
                    let mut graph = percussion_graph(module, 1);
                    for (offset, (source, port)) in [
                        (PatchSource::LanePitch(0), 0),
                        (PatchSource::LaneAudio(1), 2),
                        (PatchSource::LaneVel(0), 3),
                        (PatchSource::AutomationZ, 4),
                        (PatchSource::AutomationRoll, 5),
                        (PatchSource::LanePitch(1), 6),
                        (PatchSource::TransportReset, 7),
                    ].into_iter().enumerate() {
                        graph.cables[offset + 2] = PatchCable {
                            source,
                            dest: PatchDest::NodeIn { node_id: 1, port },
                        };
                    }
                    graph.cables[9] = PatchCable {
                        source: PatchSource::NodeOut { node_id: 1, port: 2 },
                        dest: PatchDest::LanePitchMod(7),
                    };
                    graph.cable_count = 10;
                    state.set_graph(graph, rows).unwrap();
                    state.reset_transport(rows);

                    let mut ref_slot = core::mem::MaybeUninit::<CodaVowel>::uninit();
                    let reference = CodaVowel::init(&mut ref_slot);
                    let mut effective = params;
                    effective.vowel_morph = (params.vowel_morph + 2.0 * 0.1).clamp(0.0, 1.0);
                    effective.sac_length_cm = (params.sac_length_cm - 1.0 * 0.3).clamp(2.0, 5.0);
                    effective.time_stretch = (params.time_stretch - 0.5 * 0.8).clamp(1.0, 16.0);
                    let pitch_ratio = v_oct_to_hz(0.25) / 261.625_58;
                    let mut audible = 0.0_f32;

                    for frame in 0..512 {
                        let mut cv = CvFrame {
                            run_v: 10.0,
                            pitch_v: [0.25, -0.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
                            gate_v: [if (16..320).contains(&frame) { 10.0 } else { 0.0 }; NUM_LANES],
                            velocity_v: [7.5; NUM_LANES],
                            z_v: 2.0,
                            roll_v: -1.0,
                            retrigger_mask: if frame == 96 { 1 } else { 0 },
                            reset_v: if (192..208).contains(&frame) { 10.0 } else { 0.0 },
                            ..Default::default()
                        };
                        if frame == 384 || frame == 448 {
                            cv.controls.values[0] = ControlValue {
                                target: ControlTarget::Patch { node: 1, parameter: 0 },
                                action: if frame == 384 { ControlAction::Trigger } else { ControlAction::Reset },
                                ..Default::default()
                            };
                        }
                        let mut lanes = [[0.0; 2]; NUM_LANES];
                        if (128..144).contains(&frame) {
                            lanes[1] = [0.15, -0.25];
                        }
                        let (expected_stereo, expected_distal) = if frame == 192 || frame == 448 {
                            reference.reset();
                            ([0.0; 2], [0.0; 2])
                        } else {
                            let f = reference.process(
                                pitch_ratio,
                                rate,
                                matches!(frame, 16 | 96 | 384),
                                0.75,
                                lanes[1],
                                &effective,
                            );
                            (f.stereo, f.distal_sac)
                        };
                        let actual = state.step_frame(&cv, 120.0, rate, &mut lanes, [0.0; 2], &bank, None, rows);
                        assert_eq!(actual, expected_stereo.map(flush_denorm), "{profile:?}, {rate} Hz, frame {frame}");
                        assert_eq!(state.cur_out[0].audio[1], expected_distal.map(flush_denorm));
                        assert_eq!(state.pre_voice().pitch_add_voct[7], reference.envelope().clamp(0.0, 1.0) * 10.0);
                        if frame < 16 || frame >= 448 {
                            assert_eq!(actual, [0.0; 2]);
                        }
                        audible += actual[0].abs() + actual[1].abs();
                    }
                    assert!(audible > 0.01);
                }
            }
            // Exceeding MAX_CODA_VOWEL_SLOTS (2) must reject without mutating active graph.
            let mut cap_graph = controlled_graph(PatchModule::CodaVowel { params: CodaVowelParams::default() });
            cap_graph.nodes[1] = cap_graph.nodes[0];
            cap_graph.nodes[1].id = 42;
            cap_graph.node_count = 2;
            state.set_graph(cap_graph, rows).unwrap();
            let before = *state.graph();
            let mut rejected = cap_graph;
            rejected.nodes[2] = cap_graph.nodes[0];
            rejected.nodes[2].id = 43;
            rejected.node_count = 3;
            assert_eq!(state.set_graph(rejected, rows), Err(RuntimeError::Graph));
            assert_eq!(state.graph(), &before);
        });
    }

    #[test]
    fn droid_ports_render_all_sources_with_retriggers_resets_and_envelope_cv() {
        use crate::droid_graph::{Instrument, Params, Source};
        use leviathan_core::control::{ControlAction, ControlTarget, ControlValue};
        with_host(|state, rows| {
            let bank = SampleBank::new();
            for source in Source::ALL {
                let params = Params { source, ..Default::default() };
                let mut graph = percussion_graph(PatchModule::DroidGraph { params }, 1);
                for (offset, (source, port)) in [
                    (PatchSource::LanePitch(0), 0),
                    (PatchSource::LaneVel(0), 2),
                    (PatchSource::AutomationZ, 3),
                    (PatchSource::AutomationRoll, 4),
                    (PatchSource::AutomationFeedback, 5),
                    (PatchSource::LanePitch(1), 6),
                    (PatchSource::LanePitch(2), 7),
                    (PatchSource::LanePitch(3), 8),
                    (PatchSource::TransportReset, 9),
                ].into_iter().enumerate() {
                    graph.cables[offset + 2] = PatchCable {
                        source, dest: PatchDest::NodeIn { node_id: 1, port },
                    };
                }
                graph.cables[11] = PatchCable {
                    source: PatchSource::NodeOut { node_id: 1, port: 1 },
                    dest: PatchDest::LanePitchMod(7),
                };
                graph.cable_count = 12;
                state.set_graph(graph, rows).unwrap();
                state.reset_transport(rows);
                let mut reference = Instrument::default();
                let mut expected_params = params;
                for (value, cv) in expected_params.xyzw.iter_mut().zip([1.5, -1.0, 2.0, -2.0]) {
                    *value = (*value + cv * 0.1).clamp(0.0, 1.0);
                }
                let mut energy = 0.0;
                for frame in 0..3072 {
                    let gate = (128..2048).contains(&frame);
                    let mut cv = CvFrame {
                        run_v: 10.0,
                        pitch_v: [0.25, -2.0, 2.5, -2.5, 0.0, 0.0, 0.0, 0.0],
                        gate_v: [if gate { 10.0 } else { 0.0 }; NUM_LANES],
                        velocity_v: [6.0; NUM_LANES],
                        z_v: 1.5,
                        roll_v: -1.0,
                        feedback_v: 2.0,
                        retrigger_mask: if frame == 512 { 1 } else { 0 },
                        reset_v: if (768..832).contains(&frame) { 10.0 } else { 0.0 },
                        ..Default::default()
                    };
                    if frame == 1280 || frame == 1792 || frame == 2304 {
                        cv.controls.values[0] = ControlValue {
                            target: ControlTarget::Patch { node: 1, parameter: 0 },
                            action: if frame == 1280 { ControlAction::Reset } else { ControlAction::Trigger },
                            ..Default::default()
                        };
                    }
                    if frame == 768 || frame == 1280 { reference = Instrument::default(); }
                    let trigger = matches!(frame, 128 | 512 | 768 | 1280 | 1792 | 2304).then_some(0.6);
                    let expected = reference.step(v_oct_to_hz(0.25), 48_000.0, gate, trigger, expected_params, 0.5, -0.5);
                    let actual = control_sample(state, rows, &cv, &bank);
                    assert_eq!(actual, [expected; 2], "source {source:?}, frame {frame}");
                    assert_eq!(state.pre_voice().pitch_add_voct[7], reference.envelope() * 10.0);
                    assert!(actual[0].is_finite());
                    if frame < 128 { assert_eq!(actual, [0.0; 2]); }
                    energy += actual[0].abs();
                }
                if matches!(source, Source::Granular | Source::Imprint) {
                    assert_eq!(energy, 0.0, "unavailable memory must be silent");
                } else {
                    assert!(energy > 0.001, "silent source {source:?}");
                }
                assert_eq!(state.graph.nodes[0].module, PatchModule::DroidGraph { params });
            }
        });
    }

    #[test]
    fn droid_graph_edits_preserve_voice_state_and_composition_pause_freezes_it() {
        use crate::droid_graph::{Instrument, Params, Source};
        with_host(|state, rows| {
            let bank = SampleBank::new();
            let mut params = Params { source: Source::CoupledPhase, ..Default::default() };
            let mut graph = percussion_graph(PatchModule::DroidGraph { params }, 1);
            graph.nodes[0].run_mode = RunMode::Composition;
            state.set_graph(graph, rows).unwrap();
            let mut reference = Instrument::default();
            let mut cv = CvFrame { run_v: 10.0, gate_v: [10.0; NUM_LANES], ..Default::default() };
            for frame in 0..512 {
                if frame == 128 {
                    params.xyzw[1] = 0.8;
                    params.level = 0.4;
                    graph.nodes[1] = graph.nodes[0];
                    graph.nodes[1].module = PatchModule::DroidGraph { params };
                    graph.nodes[1].pos = [200.0, 100.0];
                    graph.nodes[0] = PatchGraph::default().nodes[0];
                    graph.nodes[0].id = 2;
                    graph.node_count = 2;
                    state.set_graph(graph, rows).unwrap();
                }
                let expected = reference.step(v_oct_to_hz(0.0), 48_000.0, true,
                    (frame == 0).then_some(1.0), params, 0.0, 0.0);
                assert_eq!(control_sample(state, rows, &cv, &bank), [expected; 2], "edit frame {frame}");
            }
            let index = state.graph.node_index(1).unwrap();
            let envelope = state.nodes[index].droid.envelope();
            cv.run_v = 0.0;
            for frame in 0..512 {
                let actual = control_sample(state, rows, &cv, &bank);
                assert_eq!(state.nodes[index].droid.envelope(), envelope);
                if frame >= 220 { assert_eq!(actual, [0.0; 2]); }
            }
            cv.run_v = 10.0;
            for frame in 0..256 {
                let expected = reference.step(v_oct_to_hz(0.0), 48_000.0, true, None, params, 0.0, 0.0);
                let actual = control_sample(state, rows, &cv, &bank);
                assert_eq!(state.cur_out[index].audio[0], [expected; 2], "resume frame {frame}");
                if frame >= 220 { assert_eq!(actual, [expected; 2]); }
            }
        });
    }

    #[test]
    fn native_parameter_overlays_reach_all_five_patch_engines_without_changing_base() {
        use leviathan_core::control::{ControlAction, ControlTarget, ControlValue};
        with_host(|state, rows| {
            let mut reference = PatchState::new(48_000.0);
            let mut reference_rows: std::vec::Vec<_> = (0..MAX_SEANCE_SLOTS * 2).map(|_| SeanceRow::default()).collect();
            let bank = SampleBank::new();
            let cases = [
                (PatchModule::AquiferSwarm { params: Default::default() }, 0x100, 261.6256,
                 PatchModule::AquiferSwarm { params: crate::aquifer_swarm::AquiferSwarmParams { base_hz: 261.6256, ..Default::default() } }),
                (PatchModule::DualAvOsc { params: Default::default() }, 0x201, 2.5,
                 PatchModule::DualAvOsc { params: crate::dual_av_osc::DualAvOscParams { ratio_b: 2.5, ..Default::default() } }),
                (PatchModule::MurzinAns { params: Default::default() }, 0x305, 0.1,
                 PatchModule::MurzinAns { params: crate::murzin_ans::AnsParams { lamp_drive: 0.1, ..Default::default() } }),
                (PatchModule::BesselMembrane { base_hz: 180.0, params: Default::default() }, 0x500, 0.08,
                 PatchModule::BesselMembrane { base_hz: 180.0, params: MembraneParams { decay: 0.08, ..Default::default() } }),
                (PatchModule::BeaterImpulse { base_hz: 55.0, params: Default::default() }, 0x604, 0.02,
                 PatchModule::BeaterImpulse { base_hz: 55.0, params: crate::beater_impulse::BeaterParams { pitch_sweep: 0.02, ..Default::default() } }),
            ];
            for (base, parameter, value, expected) in cases {
                state.set_graph(controlled_graph(base), rows).unwrap();
                state.reset_transport(rows);
                reference.set_graph(controlled_graph(expected), &mut reference_rows).unwrap();
                reference.reset_transport(&mut reference_rows);
                let mut cv = CvFrame { run_v: 10.0, ..Default::default() };
                cv.controls.values[0] = ControlValue { target: ControlTarget::Patch { node: 41, parameter }, base_mix: 0.0, offset: value, ..Default::default() };
                let mut energy = 0.0;
                for frame in 0..1024 {
                    let action = if frame == 0 { ControlAction::Trigger } else { ControlAction::None };
                    cv.controls.values[1] = ControlValue { target: ControlTarget::Patch { node: 41, parameter: 0 }, action, ..Default::default() };
                    let mut reference_cv = CvFrame { run_v: 10.0, ..Default::default() };
                    reference_cv.controls.values[0] = cv.controls.values[1];
                    let got = control_sample(state, rows, &cv, &bank);
                    let want = control_sample(&mut reference, &mut reference_rows, &reference_cv, &bank);
                    assert_eq!(got, want, "native parameter {parameter:#x}, frame {frame}");
                    assert!(got.iter().all(|sample| sample.is_finite()));
                    energy += got[0] * got[0] + got[1] * got[1];
                }
                assert!(energy > 1.0e-8, "parameter {parameter:#x} exercised a silent engine");
                assert_eq!(state.graph.nodes[0].module, base);
            }
        });
    }

    #[test]
    fn composition_pause_freezes_feedback_state_and_fades_only_external_audio() {
        with_host(|state, rows| {
            let mut reference = PatchState::new(48_000.0);
            let mut reference_rows: std::vec::Vec<_> = (0..MAX_SEANCE_SLOTS * 2).map(|_| SeanceRow::default()).collect();
            let mut graph = PatchGraph::preset_chladni_av_optical_loop();
            for node in &mut graph.nodes[..usize::from(graph.node_count)] { node.run_mode = RunMode::Composition; }
            state.set_graph(graph, rows).unwrap();
            reference.set_graph(graph, &mut reference_rows).unwrap();
            let bank = SampleBank::new();
            let running = CvFrame { run_v: 10.0, ..Default::default() };
            for _ in 0..1000 {
                assert_eq!(control_sample(state, rows, &running, &bank), control_sample(&mut reference, &mut reference_rows, &running, &bank));
            }
            let before = state.cur_out;
            for frame in 0..512 {
                let paused = control_sample(state, rows, &CvFrame::default(), &bank);
                if frame > 200 { assert_eq!(paused, [0.0; 2]); }
                for node in 0..usize::from(graph.node_count) {
                    assert_eq!(state.cur_out[node].audio, before[node].audio);
                    assert_eq!(state.cur_out[node].bus, before[node].bus);
                }
            }
            // The graph itself takes exactly the same next steps, including delayed wires.
            for frame in 0..512 {
                let actual = control_sample(state, rows, &running, &bank);
                let expected = control_sample(&mut reference, &mut reference_rows, &running, &bank);
                for node in 0..usize::from(graph.node_count) {
                    assert_eq!(state.cur_out[node].audio, reference.cur_out[node].audio);
                    assert_eq!(state.cur_out[node].bus, reference.cur_out[node].bus);
                }
                if frame > 200 { assert_eq!(actual, expected); }
            }
        });
    }

    #[test]
    fn runtime_gain_return_preserves_voice_history_and_free_mode_advances_while_paused() {
        use leviathan_core::control::{ControlTarget, ControlValue};
        with_host(|state, rows| {
            let mut reference = PatchState::new(48_000.0);
            let mut reference_rows: std::vec::Vec<_> = (0..MAX_SEANCE_SLOTS * 2).map(|_| SeanceRow::default()).collect();
            let graph = controlled_graph(PatchModule::DualAvOsc { params: Default::default() });
            state.set_graph(graph, rows).unwrap();
            reference.set_graph(graph, &mut reference_rows).unwrap();
            let bank = SampleBank::new();
            let mut cv = CvFrame::default(); // Free advances even with transport stopped.
            let mut energy = 0.0;
            for frame in 0..2048 {
                cv.controls.values[0] = if (512..1024).contains(&frame) {
                    ControlValue { target: ControlTarget::Patch { node: 41, parameter: 0x2FF }, base_mix: 0.0, offset: 0.0, ..Default::default() }
                } else { ControlValue::default() };
                let actual = control_sample(state, rows, &cv, &bank);
                let expected = control_sample(&mut reference, &mut reference_rows, &CvFrame::default(), &bank);
                if (512..1024).contains(&frame) { assert_eq!(actual, [0.0; 2]); }
                else { assert_eq!(actual, expected); }
                energy += expected[0].abs();
            }
            assert!(energy > 0.1);
            assert_eq!(state.graph.nodes[0].module, graph.nodes[0].module);
        });
    }

    #[test]
    fn reset_action_affects_only_the_target_node_and_is_not_repeated() {
        use leviathan_core::control::{ControlAction, ControlTarget, ControlValue};
        with_host(|state, rows| {
            let mut graph = controlled_graph(PatchModule::DualAvOsc { params: Default::default() });
            graph.nodes[1] = graph.nodes[0]; graph.nodes[1].id = 42; graph.node_count = 2;
            state.set_graph(graph, rows).unwrap();
            let mut reference = PatchState::new(48_000.0);
            let mut reference_rows: std::vec::Vec<_> = (0..MAX_SEANCE_SLOTS * 2).map(|_| SeanceRow::default()).collect();
            reference.set_graph(graph, &mut reference_rows).unwrap();
            let bank = SampleBank::new();
            let mut cv = CvFrame::default();
            for _ in 0..600 {
                control_sample(state, rows, &cv, &bank);
                control_sample(&mut reference, &mut reference_rows, &cv, &bank);
            }
            cv.controls.values[0] = ControlValue { target: ControlTarget::Patch { node: 41, parameter: 0 }, action: ControlAction::Reset, ..Default::default() };
            control_sample(state, rows, &cv, &bank);
            control_sample(&mut reference, &mut reference_rows, &CvFrame::default(), &bank);
            assert_ne!(state.cur_out[0].audio, reference.cur_out[0].audio);
            assert_eq!(state.cur_out[1].audio, reference.cur_out[1].audio);
            cv.controls.values[0] = ControlValue::default();
            let after_reset = state.cur_out[0].audio;
            control_sample(state, rows, &cv, &bank);
            assert_ne!(state.cur_out[0].audio, after_reset);
        });
    }


    #[test]
    fn composition_source_fades_when_routed_through_a_free_processor() {
        with_host(|state, rows| {
            let mut graph = controlled_graph(PatchModule::DualAvOsc { params: Default::default() });
            graph.nodes[0].run_mode = RunMode::Composition;
            graph.nodes[1] = graph.nodes[0];
            graph.nodes[1].id = 42;
            graph.nodes[1].run_mode = RunMode::Free;
            graph.nodes[1].module = PatchModule::DacStage {
                profile: ConverterProfile::Bypass, clock_hold: 0.0, drive: 1.0,
            };
            graph.node_count = 2;
            graph.cables[0].dest = PatchDest::NodeIn { node_id: 42, port: 0 };
            graph.cables[1] = PatchCable { source: PatchSource::NodeOut { node_id: 42, port: 0 }, dest: PatchDest::MasterAuxReturn };
            graph.cable_count = 2;
            state.set_graph(graph, rows).unwrap();
            let bank = SampleBank::new();
            let running = CvFrame { run_v: 10.0, ..Default::default() };
            let mut energy = 0.0;
            for _ in 0..1024 {
                let sample = control_sample(state, rows, &running, &bank);
                energy += sample[0].abs();
            }
            assert!(energy > 0.1);
            let held = state.cur_out[0].audio;
            assert!(held[0].iter().any(|sample| sample.abs() > 1.0e-6));
            for frame in 0..512 {
                let sample = control_sample(state, rows, &CvFrame::default(), &bank);
                assert_eq!(state.cur_out[0].audio, held, "the Composition source advanced while paused");
                if frame > 200 { assert_eq!(sample, [0.0; 2], "Free processing received an unfaded frozen signal"); }
            }
        });
    }

    #[test]
    fn pickup_looper_records_overdubs_retriggers_and_survives_unrelated_graph_edits() {
        use leviathan_core::control::{ControlAction, ControlTarget, ControlValue};
        with_host(|state, rows| {
            let mut graph = PatchGraph::default();
            graph.aux_gain = 1.0;
            graph.nodes[0] = PatchNodeDef {
                id: 71,
                pos: [0.0, 0.0],
                bypassed: false,
                run_mode: RunMode::Free,
                module: PatchModule::PickupLooper { feedback: 1.0, beats: 1.0, gain: 1.0 },
            };
            graph.node_count = 1;
            graph.cables[0] = PatchCable { source: PatchSource::LaneAudio(0), dest: PatchDest::NodeIn { node_id: 71, port: 0 } };
            graph.cables[1] = PatchCable { source: PatchSource::LaneGate(0), dest: PatchDest::NodeIn { node_id: 71, port: 1 } };
            graph.cables[2] = PatchCable { source: PatchSource::LaneGate(1), dest: PatchDest::NodeIn { node_id: 71, port: 2 } };
            graph.cables[3] = PatchCable { source: PatchSource::NodeOut { node_id: 71, port: 0 }, dest: PatchDest::MasterAuxReturn };
            graph.cable_count = 4;
            state.set_graph(graph, rows).unwrap();

            // At 120 BPM & 8000 Hz, 1 beat = 4000 frames. Use a small custom storage (4 frames per slot)
            // so length clamps cleanly to 4 frames for exact frame-by-frame assertions.
            let mut loop_storage = [[0.0_f32; 2]; MAX_PICKUP_SLOTS * 4];
            let bank = SampleBank::new();

            // Pass 1: Record 4 distinct frames with feedback = 1.0
            for i in 0..4 {
                let mut lanes = [[0.0; 2]; NUM_LANES];
                lanes[0] = [(i + 1) as f32 * 0.1, -(i + 1) as f32 * 0.1];
                let mut cv = CvFrame { bpm: 120.0, run_v: 10.0, ..Default::default() };
                cv.gate_v[0] = 5.0; // Record high
                let out = state.step_frame_with_loop(&cv, cv.bpm, 8000.0, &mut lanes, [0.0; 2], &bank, None, rows, &mut loop_storage);
                assert!((out[0] - (i + 1) as f32 * 0.1).abs() < 1e-6);
            }

            // Pass 2: Release Record gate — playback repeats captured loop continuously
            for i in 0..4 {
                let mut lanes = [[0.0; 2]; NUM_LANES];
                let cv = CvFrame { bpm: 120.0, run_v: 10.0, ..Default::default() };
                let out = state.step_frame_with_loop(&cv, cv.bpm, 8000.0, &mut lanes, [0.0; 2], &bank, None, rows, &mut loop_storage);
                assert!((out[0] - (i + 1) as f32 * 0.1).abs() < 1e-6, "playback frame {i}");
            }

            // Add an unrelated node to the graph — captured loop must survive intact!
            graph.nodes[1] = PatchNodeDef {
                id: 72,
                pos: [100.0, 0.0],
                bypassed: false,
                run_mode: RunMode::Free,
                module: PatchModule::DacStage { profile: ConverterProfile::Bypass, clock_hold: 0.0, drive: 1.0 },
            };
            graph.node_count = 2;
            state.set_graph(graph, rows).unwrap();
            state.clear_pending_loops(&mut loop_storage);

            // Advance 2 frames, then pulse Trig to retrigger back to index 0
            let mut lanes = [[0.0; 2]; NUM_LANES];
            let cv_play = CvFrame { bpm: 120.0, run_v: 10.0, ..Default::default() };
            let f0 = state.step_frame_with_loop(&cv_play, cv_play.bpm, 8000.0, &mut lanes, [0.0; 2], &bank, None, rows, &mut loop_storage);
            let f1 = state.step_frame_with_loop(&cv_play, cv_play.bpm, 8000.0, &mut lanes, [0.0; 2], &bank, None, rows, &mut loop_storage);
            assert!((f0[0] - 0.1).abs() < 1e-6 && (f1[0] - 0.2).abs() < 1e-6);

            let mut cv_trig = CvFrame { bpm: 120.0, run_v: 10.0, ..Default::default() };
            cv_trig.gate_v[1] = 5.0; // Rising Trig
            let retrig = state.step_frame_with_loop(&cv_trig, cv_trig.bpm, 8000.0, &mut lanes, [0.0; 2], &bank, None, rows, &mut loop_storage);
            assert!((retrig[0] - 0.1).abs() < 1e-6, "Trig must restart playback at index 0");

            // Overdub frame index 1 with feedback=0.5 via ControlTarget::Patch overlay
            let mut cv_overdub = CvFrame { bpm: 120.0, run_v: 10.0, ..Default::default() };
            cv_overdub.gate_v[0] = 5.0;
            cv_overdub.controls.values[0] = ControlValue {
                target: ControlTarget::Patch { node: 71, parameter: crate::control::PICKUP_LOOPER_FEEDBACK },
                base_mix: 0.0,
                offset: 0.5,
                ..Default::default()
            };
            lanes[0] = [1.0, -1.0];
            let layered = state.step_frame_with_loop(&cv_overdub, cv_overdub.bpm, 8000.0, &mut lanes, [0.0; 2], &bank, None, rows, &mut loop_storage);
            // old=0.2 * 0.5 + in=1.0 * 0.5 = 0.6
            assert!((layered[0] - 0.6).abs() < 1e-6, "in-phase overdub expected 0.6, got {}", layered[0]);

            // ControlAction::Reset clears the captured loop buffer
            let mut cv_reset = CvFrame { bpm: 120.0, run_v: 10.0, ..Default::default() };
            cv_reset.controls.values[0] = ControlValue {
                target: ControlTarget::Patch { node: 71, parameter: 0 },
                action: ControlAction::Reset,
                ..Default::default()
            };
            lanes[0] = [0.0, 0.0];
            let cleared = state.step_frame_with_loop(&cv_reset, cv_reset.bpm, 8000.0, &mut lanes, [0.0; 2], &bank, None, rows, &mut loop_storage);
            assert_eq!(cleared, [0.0, 0.0]);
        });
    }

    #[test]
    fn pickup_looper_respects_bpm_sync_and_slot_capacity() {
        let mut graph = PatchGraph::default();
        for i in 0..=MAX_PICKUP_SLOTS {
            graph.nodes[i] = PatchNodeDef {
                id: (i + 1) as u16,
                pos: [0.0, 0.0],
                bypassed: false,
                run_mode: RunMode::Free,
                module: PatchModule::PickupLooper { feedback: 0.5, beats: 2.0, gain: 1.0 },
            };
        }
        graph.node_count = (MAX_PICKUP_SLOTS + 1) as u8;
        assert!(!graph.compile());
        assert_eq!(graph.compile_error, Some(GraphError::ProcessorCapacity));
    }

    fn pickup_test_graph() -> PatchGraph {
        let mut graph = PatchGraph::default();
        graph.aux_gain = 1.0;
        graph.nodes[0] = PatchNodeDef {
            id: 71, pos: [0.0; 2], bypassed: false, run_mode: RunMode::Free,
            module: PatchModule::PickupLooper { feedback: 1.0, beats: 1.0, gain: 1.0 },
        };
        graph.node_count = 1;
        graph.cables[0] = PatchCable { source: PatchSource::LaneAudio(0), dest: PatchDest::NodeIn { node_id: 71, port: 0 } };
        graph.cables[1] = PatchCable { source: PatchSource::LaneGate(0), dest: PatchDest::NodeIn { node_id: 71, port: 1 } };
        graph.cables[2] = PatchCable { source: PatchSource::LaneGate(1), dest: PatchDest::NodeIn { node_id: 71, port: 2 } };
        graph.cables[3] = PatchCable { source: PatchSource::NodeOut { node_id: 71, port: 0 }, dest: PatchDest::MasterAuxReturn };
        graph.cable_count = 4;
        graph
    }

    #[test]
    fn pickup_tempo_corrections_preserve_phase_and_explicit_beat_edits_restart() {
        with_host(|state, rows| {
            let mut graph = pickup_test_graph();
            state.set_graph(graph, rows).unwrap();
            let bank = SampleBank::new();
            let mut storage = vec![[0.0; 2]; MAX_PICKUP_SLOTS * 8000];
            let mut cv = CvFrame { bpm: 120.0, run_v: 10.0, ..Default::default() };
            cv.gate_v[0] = 5.0;
            let mut lanes = [[0.0; 2]; NUM_LANES];
            for frame in 0..4000 {
                lanes[0] = [0.05 + frame as f32 * 0.0001; 2];
                state.step_frame_with_loop(&cv, cv.bpm, 8000.0, &mut lanes, [0.0; 2], &bank, None, rows, &mut storage);
            }
            cv.gate_v[0] = 0.0;
            for _ in 0..1000 {
                state.step_frame_with_loop(&cv, cv.bpm, 8000.0, &mut lanes, [0.0; 2], &bank, None, rows, &mut storage);
            }
            // Each correction is smaller than 0.1 BPM, like clock/phase tracking.
            for frame in 0..100 {
                cv.bpm = if frame % 2 == 0 { 120.1 } else { 120.0 };
                let out = state.step_frame_with_loop(&cv, cv.bpm, 8000.0, &mut lanes, [0.0; 2], &bank, None, rows, &mut storage);
                let expected = 0.15 + frame as f32 * 0.0001;
                assert!((out[0] - expected).abs() < 0.00025, "clock correction restarted or walked loop phase: {out:?}");
            }
            graph.nodes[0].module = PatchModule::PickupLooper { feedback: 1.0, beats: 2.0, gain: 1.0 };
            state.set_graph(graph, rows).unwrap();
            let out = state.step_frame_with_loop(&cv, cv.bpm, 8000.0, &mut lanes, [0.0; 2], &bank, None, rows, &mut storage);
            assert!((out[0] - 0.05).abs() < 1e-6, "explicit beat-length edit must still re-anchor");
        });
    }

    #[test]
    fn pickup_all_retrigger_routes_keep_held_overdub_in_phase() {
        use leviathan_core::control::{ControlAction, ControlTarget, ControlValue};
        for route in 0..3 {
            with_host(move |state, rows| {
                state.set_graph(pickup_test_graph(), rows).unwrap();
                let bank = SampleBank::new();
                let mut storage = [[0.0; 2]; MAX_PICKUP_SLOTS * 4];
                let mut cv = CvFrame { bpm: 120.0, run_v: 10.0, ..Default::default() };
                cv.gate_v[0] = 5.0;
                // Route 1 exercises a note onset while the trigger gate stays high.
                if route == 1 { cv.gate_v[1] = 5.0; }
                let mut lanes = [[0.0; 2]; NUM_LANES];
                for value in [0.1, 0.2, 0.3, 0.4, 0.5] {
                    lanes[0] = [value, -value];
                    state.step_frame_with_loop(&cv, cv.bpm, 8000.0, &mut lanes, [0.0; 2], &bank, None, rows, &mut storage);
                }
                match route {
                    0 => cv.gate_v[1] = 5.0,
                    1 => cv.retrigger_mask = 1 << 1,
                    _ => cv.controls.values[0] = ControlValue {
                        target: ControlTarget::Patch { node: 71, parameter: 0 },
                        action: ControlAction::Trigger, ..Default::default()
                    },
                }
                lanes[0] = [0.9, -0.9];
                let out = state.step_frame_with_loop(&cv, cv.bpm, 8000.0, &mut lanes, [0.0; 2], &bank, None, rows, &mut storage);
                assert_eq!(out, [0.9, -0.9], "route {route} separated read/write heads");
                assert_eq!(storage[0], out);
                cv.retrigger_mask = 0;
                cv.controls = Default::default();
                lanes[0] = [0.8, -0.8];
                let next = state.step_frame_with_loop(&cv, cv.bpm, 8000.0, &mut lanes, [0.0; 2], &bank, None, rows, &mut storage);
                assert_eq!(next, [0.8, -0.8], "route {route} did not retain overdub alignment");
            });
        }
    }

}
