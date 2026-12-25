// SPDX-License-Identifier: BSD-3-Clause
//! Modular Patch Studio data model and deterministic graph compiler.
//! The runtime consumes compiled delayed_cables flags explicitly; execution
//! order never implicitly selects which feedback cable receives a delay.
use crate::beater_impulse::{BeaterParams, BeaterPreset};
use crate::bessel_membrane::{MembraneParams, MembranePreset};
use crate::dual_av_osc::{DualAvOscParams, DualAvOscPreset};
use crate::coda_vowel::CodaVowelParams;
use crate::disorder_resonator::DisorderParams;
use crate::murzin_ans::{AnsParams, AnsPreset};
use crate::aquifer_swarm::{AquiferPreset, AquiferSwarmParams, SwarmSnapshot};
use crate::bytebus_lab::{
    AdapterParams, ClockSource, ConverterParams, CounterRunMode, LatticeJumpMode, Lookup2Family,
    LookupFamily, NamagiriParams, SwitchMode,
};
use crate::crt_speaker::CrtModel;
use crate::dac::{ConverterProfile, CzRange};
use crate::genesis_board::BoardModel;
use crate::genesis_dac::PcmMode;
use crate::k2000::K2000Preset;
use crate::patch_delay::DelayParams;
use crate::seance::{CrossMode, FftSize, MAX_FREEZE_SLOTS};
use leviathan_core::NUM_LANES;

pub const MAX_PATCH_NODES: usize = 16;
pub const MAX_PATCH_CABLES: usize = 48;
pub const MAX_SEANCE_SLOTS: usize = 2;
pub const MAX_K2000_SLOTS: usize = 2;
pub const MAX_ES5505_SLOTS: usize = 2;
pub const MAX_CRT_SLOTS: usize = 2;
/// Bypassed membranes retain a slot so state stays tied to a stable node ID.
pub const MAX_MEMBRANE_SLOTS: usize = 4;
/// Up to four Murzin ANS Photosynth optical glass plates per patch.
pub const MAX_ANS_SLOTS: usize = 4;
/// Up to two Kurzweil K2600 KB3 tonewheel organs per patch.
pub const MAX_KB3_SLOTS: usize = 2;
/// Up to two 3D Pulsar-Swarm & Underground Aquifer synthesizers per patch.
pub const MAX_SWARM_SLOTS: usize = 2;
/// Up to two synced overdub pickup loopers per patch.
pub const MAX_PICKUP_SLOTS: usize = 2;
/// Independent stereo delay lines, including bypassed nodes.
pub const MAX_DELAY_SLOTS: usize = 4;
/// Two independent eight-voice ESQ-1-inspired engines, owned by the patch host.
/// Bypassed nodes retain their slots so admission never depends on bypass state.
pub const MAX_ESQ1_SLOTS: usize = 2;
pub const MAX_CZ5000_SLOTS: usize = 2;
pub const MAX_CHORUS_SLOTS: usize = 4;
/// Two independent 32-site disordered resonators, including bypassed nodes.
pub const MAX_DISORDER_SLOTS: usize = 2;
pub const MAX_ION_FILTER_SLOTS: usize = 4;
/// Dedicated stereo analysis banks, including bypassed nodes.
pub const MAX_AGGREGATE_SLOTS: usize = 2;
/// Up to two 8x time-stretched sperm whale coda vowel + spermaceti IPI waveguides per patch.
pub const MAX_CODA_VOWEL_SLOTS: usize = 2;
/// Third-party plugins in one patch, including bypassed ones.
pub const MAX_PLUGIN_SLOTS: usize = 8;
/// Bounded editor coordinates keep saved layouts renderable on every host.
pub const MAX_PATCH_POSITION: f32 = 1_000_000.0;
/// Maximum frames recorded by `OtisCapture` on the host before slot commit (`8` beats at 120 BPM @ 48k = 192,000 frames).
pub const OTIS_CAPTURE_MAX_FRAMES: usize = 192_000;

/// Port signal domain for visual color-coding and type-safe patching.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignalKind {
    Audio,
    Cv,
    Gate,
    ByteBus,
}

/// Source endpoint on a patch cable (either from the Tracker Left Rail or a Patchbay Node).
#[derive(Hash, Clone, Copy, Debug, PartialEq, Eq)]
pub enum PatchSource {
    LaneAudio(u8),
    LanePitch(u8),
    LaneGate(u8),
    LaneVel(u8),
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

/// Destination endpoint on a patch cable (either a Patchbay Node input or Tracker/Mix Right Rail).
#[derive(Hash, Clone, Copy, Debug, PartialEq, Eq)]
pub enum PatchDest {
    NodeIn { node_id: u16, port: u8 },
    LaneAudioReturn(u8),
    LanePitchMod(u8),
    LaneGateOverride(u8),
    LaneByteBus(u8),
    MasterAuxReturn,
}

#[derive(Hash, Clone, Copy, Debug, PartialEq, Eq)]
pub struct PatchCable {
    pub source: PatchSource,
    pub dest: PatchDest,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OtisCaptureSource {
    #[default]
    ExternalIn,
    KitOut,
    InPlusKit,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LaneReturnMode {
    #[default]
    Auto,
    Sum,
    Replace,
}

pub const SEANCE_RELEASE_MS: f32 = 50.0;

/// Compact inline expander slot configuration inside a `SeanceRow` patchbay module.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SeanceSlotConfig {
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
        mode: CrossMode,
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

impl Default for SeanceSlotConfig {
    fn default() -> Self {
        Self::Off
    }
}

/// UTF-8 label stored inline so graph changes remain allocation-free.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProbeName {
    bytes: [u8; 48],
    len: u8,
}

impl ProbeName {
    pub const MAX_BYTES: usize = 48;

    pub fn new(name: &str) -> Option<Self> {
        if name.len() > Self::MAX_BYTES || name.trim().is_empty() || name.chars().any(char::is_control) {
            return None;
        }
        let mut bytes = [0; Self::MAX_BYTES];
        bytes[..name.len()].copy_from_slice(name.as_bytes());
        Some(Self { bytes, len: name.len() as u8 })
    }

    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..usize::from(self.len)]).unwrap_or("Probe")
    }
}

impl Default for ProbeName {
    fn default() -> Self {
        Self::new("Probe").expect("valid default probe name")
    }
}

/// Saved module catalog, including variants that remain editable draft nodes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PatchModule {
    Probe { name: ProbeName },
    Drive { params: crate::drive::Params },
    Vca { gain_db: f32, exponential: bool },
    Mixer { levels: [f32; 4], pans: [f32; 4] },
    // --- SeanceLab Spectral Suite (Core + 4 inline expander slots) ---
    Seance {
        size: FftSize,
        seed: u16,
        mix: f32,
        slots: [SeanceSlotConfig; 4],
        release_ms: f32,
    },
    // --- ByteBusLab 15-Module Suite ---
    BbRegister {
        seed: u8,
        source: ClockSource,
        rate_hz: f32,
    },
    BbConverter {
        params: ConverterParams,
    },
    BbAdapter {
        params: AdapterParams,
        source: ClockSource,
        rate_hz: f32,
    },
    BbLookup {
        family: LookupFamily,
        shape: f32,
        phase: f32,
        seed: u8,
        jump_bit: u8,
    },
    BbLookup2 {
        family: Lookup2Family,
        shape: f32,
        b_word: u8,
    },
    BbSwitch {
        mode: SwitchMode,
        sel_bit: u8,
        b_word: u8,
        c_word: u8,
    },
    BbCounter {
        mode: CounterRunMode,
        inc: u8,
        modulus: u16,
        seed: u8,
        source: ClockSource,
        rate_hz: f32,
    },
    BbCounter2 {
        n: u8,
        d: u8,
        seed: u8,
        source: ClockSource,
        rate_hz: f32,
    },
    BbPipeline {
        delay: u8,
        spread: u8,
        loop_on: bool,
        source: ClockSource,
        rate_hz: f32,
    },
    BbFan {
        length: u8,
        count_down: bool,
        seed: u8,
        hold_unselected: bool,
        glitch: bool,
        source: ClockSource,
        rate_hz: f32,
    },
    BbLattice {
        steps: [f32; 16],
        jump_mode: LatticeJumpMode,
        dir_h_down: bool,
        dir_v_down: bool,
        slew_a_s: f32,
        slew_b_s: f32,
        seed: u8,
        source: ClockSource,
        rate_hz: f32,
    },
    BbParallelSum {
        mask: u8,
        xnor_sense: bool,
        threshold_v: f32,
        weights: [f32; 8],
        hot: bool,
        seed: u8,
        source: ClockSource,
        rate_hz: f32,
    },
    BbWheel {
        loop_length: u8,
        offset: u8,
        stride: u8,
        seed: u8,
        source: ClockSource,
        rate_hz: f32,
    },
    BbRoulette {
        f_max_hz: f32,
        filter_kohm: f32,
        cap_scale: f32,
    },
    /// Root MIDI note and the line a Flaw gate flips.
    BbShield { root: u8, flaw: u8 },
    BbSigil { path: u8, reverse: bool },
    BbWatchtower { table: u8, offset: u8 },
    BbDream { auto: bool },
    Kinetic { params: crate::kinetic::Params },
    DoubleHelix { params: crate::helix::Params },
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
        params: NamagiriParams,
        source: ClockSource,
        rate_hz: f32,
    },
    // --- Standalone Synthesizers & Hardware Processors Wired Live ---
    K2000Vast {
        preset: K2000Preset,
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
        mode: PcmMode,
    },
    GenesisBoard {
        model: BoardModel,
    },
    CrtSpeaker {
        model: CrtModel,
    },
    DacStage {
        profile: ConverterProfile,
        clock_hold: f32,
        drive: f32,
    },
    OtisCapture {
        slot: u8, // 0..7 (`Slot 1..=8`)
        beats: f32,
        source: OtisCaptureSource,
        gain: f32,
        arm_latch: u32, // incremented by UI button to trigger one-shot arm
    },
    /// Modal membrane approximation with separate center and rim pickups.
    BesselMembrane {
        base_hz: f32,
        params: MembraneParams,
    },
    BeaterImpulse {
        base_hz: f32,
        params: BeaterParams,
    },
    /// Dual A/V Oscillator with closed-loop 2D Chladni/Hydra optical feedback plate.
    DualAvOsc {
        params: DualAvOscParams,
    },
    /// Evgeny Murzin 1957 Soviet ANS Photosynth (72-partial optical wheel & drawable mastic plate).
    MurzinAns {
        params: AnsParams,
    },
    /// Kurzweil K2600 KB3 79-wheel electromagnetic organ tonewheel bank.
    K2600Kb3 {
        drawbars: [u8; 9],
        percussion: bool,
        percussion_high: bool,
        percussion_fast: bool,
        keyclick: u8,
        gain: f32,
    },
    /// 3D Particle-Physics Pulsar Swarm & Underground Cistern with Binaural Probes (25 Non-Western Tunings).
    AquiferSwarm {
        params: AquiferSwarmParams,
    },
    /// Leviathan Droid graph source, shaper, filter, and held-gate envelope.
    DroidGraph {
        params: crate::droid_graph::Params,
    },
    /// ESQ-1-inspired polyphonic voice. External stereo audio is averaged to
    /// mono before the voice filter; the result uses the patch's stereo pan.
    Esq1Voice {
        patch: crate::esq1::Esq1Patch,
        wave_scan_mode: bool,
        /// Opt in to ByteBus B6/B7 overriding authored Sync/AM flags.
        bytebus_modes: bool,
        /// Saved Wheel, Pedal and Pressure sources, each in 0..=1.
        performance: [f32; 3],
    },
    /// Twin native uPD933 cores with independent full eight-stage tone patches.
    Cz5000 {
        tone_a: crate::cz_env::CzTonePatch,
        tone_b: crate::cz_env::CzTonePatch,
        perf: crate::cz5000::Cz5000PerfRegs,
    },
    /// Independent-channel BBD-inspired fractional-delay chorus.
    Mn3209Chorus {
        params: crate::mn3209_chorus::Mn3209Params,
    },
    Cathedral { params: crate::cartridge::cathedral::Params },
    Waveset { params: crate::waveset::Params },
    Tau { params: crate::aggregate::tau::Params },
    /// Each of 32 stereo bands can morph between two assigned renderers.
    Aggregate { params: crate::aggregate::Params },
    /// A seeded graph of 32 resonators with independent stereo excitation paths.
    DisorderResonator {
        base_hz: f32,
        params: DisorderParams,
    },
    /// Pitch-locked dynamic stochastic oscillator.
    Gendyn { params: [f32; 8] },
    /// Eight pumped cores that hold a byte in their phases.
    Parametron { params: crate::parametron::Params },
    /// Time-stretched sperm whale Kirchhoff air-sac shunt, spermaceti IPI waveguide & Zimmer beam.
    CodaVowel {
        params: CodaVowelParams,
    },
    /// Synced, overdub-capable loop: records the audio on its input for a
    /// fixed number of beats, then plays and layers it. The loop buffer is
    /// caller-owned; the node keeps only the read/write heads.
    PickupLooper {
        feedback: f32,
        beats: f32,
        gain: f32,
    },
    Delay {
        params: DelayParams,
    },
    /// A third-party plugin run by the host. Which plugin, and its settings,
    /// are the host's business: this crate only trades one frame with it.
    Plugin,
    Esq1Osc { patch: crate::esq1::Esq1Patch, sources: [u8; 2] },
    Esq1Filter { cutoff_hz: f32, resonance: f32 },
    Esq1Envelope { env: crate::esq1::EnvRegs, reset: bool },
    Esq1Lfo { regs: crate::esq1::LfoRegs },
    Esq1Dca { level: f32, pan: f32 },
    /// The Ion's filter: 20 types, including combs and vocal formants.
    IonFilter {
        kind: crate::ion::IonFilterType,
        cutoff_hz: f32,
        resonance: f32,
    },
    /// The Ion's three-oscillator bank, with sync and FM between its oscillators.
    IonOsc {
        oscs: [crate::ion::IonOscParams; 3],
        sync: crate::ion::IonSyncMode,
        fm: crate::ion::IonFmAlg,
        fm_amt: f32,
        drift: f32,
    },
    /// The Ion's drive stage: compressor, limiter, overdrives, distortion and fuzz.
    IonDrive {
        kind: crate::ion::IonDriveType,
        level: f32,
        output: f32,
    },
    /// The Ion's five-stage curved envelope.
    IonEnvelope {
        env: crate::ion::IonAdssrParams,
    },
    /// The Ion's LFO, with its eight quadrature shapes on separate outputs.
    IonLfo {
        rate_hz: f32,
    },
}

impl PatchModule {
    /// The saved parameter contract is checked before an audio host sees it.
    /// Processor clamps are a final safeguard, not silent project conversion.
    pub fn valid_parameters(&self) -> bool {
        use PatchModule::*;
        let range = |x: f32, lo: f32, hi: f32| x.is_finite() && (lo..=hi).contains(&x);
        let unit = |x| range(x, 0.0, 1.0);
        let clock = |hz| range(hz, 0.125, 2048.0);
        match *self {
            Self::Probe { .. } => true,
            Self::Drive { params } => params.is_valid(),
            Self::Esq1Voice { patch, performance, .. } => {
                patch.is_valid() && performance.iter().all(|&value| unit(value))
            },
            Self::Cz5000 { tone_a, tone_b, perf } => {
                crate::cz5000::valid_tone(&tone_a) && crate::cz5000::valid_tone(&tone_b) && perf.is_valid()
            },
            Self::Mn3209Chorus { params } => params.is_valid(),
            Self::Esq1Osc { patch, sources } => patch.is_valid() && sources.iter().all(|&s| s < 16),
            Self::Esq1Filter { cutoff_hz, resonance } => range(cutoff_hz, 20.0, 20_000.0) && unit(resonance),
            Self::Esq1Envelope { env, .. } => {
                [env.l1, env.l2, env.l3].iter().all(|x| (-63..=63).contains(x))
                    && [env.r1, env.r2, env.r3, env.r4, env.lvl_vel].iter().all(|&x| x <= 63)
            }
            Self::Esq1Lfo { regs } => [regs.freq, regs.l1, regs.l2, regs.delay].iter().all(|&x| x <= 63) && regs.cfg & 15 == 0,
            Self::Esq1Dca { level, pan } => unit(level) && range(pan, -1.0, 1.0),
            Self::IonFilter { kind, cutoff_hz, resonance } => {
                kind != crate::ion::IonFilterType::Bypass && range(cutoff_hz, 20.0, 20_000.0) && unit(resonance)
            }
            Self::IonOsc { oscs, fm_amt, drift, .. } => {
                oscs.iter().all(crate::ion_patch::valid_osc) && unit(fm_amt) && unit(drift)
            }
            Self::IonDrive { level, output, .. } => unit(level) && unit(output),
            Self::IonEnvelope { env } => crate::ion_patch::valid_env(&env),
            Self::IonLfo { rate_hz } => range(rate_hz, 0.01, 1000.0),
            Self::Cathedral { params } => params.is_valid(),
            Self::Waveset { params } => params.is_valid(),
            Self::Tau { params } => params.is_valid(),
            Self::Aggregate { params } => params.is_valid(),
            Self::DisorderResonator { base_hz, params } => {
                range(base_hz, 20.0, 2000.0) && params.is_valid()
            },
            Self::Gendyn { params } => params.into_iter().all(unit),
            Self::Parametron { params } => params.is_valid(),
            Self::Plugin => true,
            Self::CodaVowel { params } => params.is_valid(),
            Self::Vca { gain_db, .. } => (-60.0..=24.0).contains(&gain_db),
            Self::Mixer { levels, pans } => {
                levels.into_iter().all(unit) && pans.into_iter().all(|pan| (-1.0..=1.0).contains(&pan))
            }
            Seance {
                seed, mix, slots, release_ms, ..
            } => {
                seed < 1000
                    && range(release_ms, 5.0, 500.0)
                    && unit(mix)
                    && slots.iter().all(|slot| match *slot {
                        SeanceSlotConfig::Off => true,
                        SeanceSlotConfig::Freeze { drift, .. } => unit(drift),
                        SeanceSlotConfig::Scramble {
                            range_semitones,
                            hold_frames,
                            phase_diffuse,
                        } => {
                            range(range_semitones, 0.0, 12.0)
                                && (1..=64).contains(&hold_frames)
                                && unit(phase_diffuse)
                        }
                        SeanceSlotConfig::Cross { depth, smooth, .. } => {
                            unit(depth) && unit(smooth)
                        }
                        SeanceSlotConfig::Wipe { wipe, soft } => {
                            range(wipe, -1.0, 1.0) && unit(soft)
                        }
                        SeanceSlotConfig::Bridge {
                            thresh_dbfs,
                            hyst_db,
                            slew_ms,
                        } => {
                            range(thresh_dbfs, -72.0, 0.0)
                                && range(hyst_db, 0.0, 24.0)
                                && range(slew_ms, 0.0, 250.0)
                        }
                    })
            }
            BbRegister { rate_hz, .. } => clock(rate_hz),
            BbCounter {
                modulus, rate_hz, ..
            } => (2..=256).contains(&modulus) && clock(rate_hz),
            BbCounter2 { n, d, rate_hz, .. } => {
                (1..=16).contains(&n) && (1..=64).contains(&d) && clock(rate_hz)
            }
            BbPipeline {
                delay,
                spread,
                rate_hz,
                ..
            } => (1..=64).contains(&delay) && spread <= 8 && clock(rate_hz),
            BbFan {
                length,
                seed,
                rate_hz,
                ..
            } => (1..=32).contains(&length) && seed < 32 && clock(rate_hz),
            BbWheel {
                loop_length,
                offset,
                stride,
                rate_hz,
                ..
            } => loop_length <= 24 && offset < 24 && (1..=3).contains(&stride) && clock(rate_hz),
            BbConverter { params: p } => {
                range(p.adc_gain, -4.0, 4.0)
                    && range(p.adc_offset_v, -10.0, 10.0)
                    && range(p.dac_gain, -4.0, 4.0)
                    && range(p.dac_offset_v, -10.0, 10.0)
            }
            BbAdapter {
                params: p, rate_hz, ..
            } => range(p.cz_track_pct, -50.0, 50.0) && clock(rate_hz),
            BbLookup {
                shape,
                phase,
                jump_bit,
                ..
            } => range(shape, 0.0, 64.0) && range(phase, -1.0, 1.0) && jump_bit < 8,
            BbLookup2 { shape, .. } => range(shape, 0.0, 64.0),
            BbSwitch { sel_bit, .. } => sel_bit < 8,
            BbLattice {
                steps,
                slew_a_s,
                slew_b_s,
                rate_hz,
                ..
            } => {
                steps.iter().all(|&x| range(x, -10.0, 10.0))
                    && range(slew_a_s, 0.0005, 0.5)
                    && range(slew_b_s, 0.0005, 0.5)
                    && clock(rate_hz)
            }
            BbParallelSum {
                threshold_v,
                weights,
                rate_hz,
                ..
            } => {
                weights.iter().all(|&x| range(x, -1.0, 1.0))
                    && range(threshold_v, -5.0, 5.0)
                    && clock(rate_hz)
            }
            BbRoulette {
                f_max_hz,
                filter_kohm,
                cap_scale,
            } => {
                range(f_max_hz, 1.0, 20_000.0)
                    && range(filter_kohm, 0.0, 100.0)
                    && range(cap_scale, 0.1, 10.0)
            }
            BbShield { root, flaw } => (24..=72).contains(&root) && flaw < crate::shield::FLAWS,
            BbSigil { path, .. } => path < 8,
            BbWatchtower { table, offset } => table < 4 && offset < 156,
            BbDream { .. } => true,
            Kinetic { params } => params.is_valid(),
            DoubleHelix { params } => params.is_valid(),
            BbYarrow { mode, .. } => mode <= 2,
            BbKamea {
                order,
                scan,
                offset,
                morph,
                gain,
                ..
            } => {
                (3..=9).contains(&order) && unit(scan) && unit(offset) && unit(morph) && unit(gain)
            }
            BbNamagiri {
                params: p, rate_hz, ..
            } => {
                range(p.radius, 0.0, 0.97)
                    && unit(p.angle_turns)
                    && (1..=32).contains(&p.depth)
                    && p.root_midi <= 127
                    && (1..=96).contains(&p.span_semi)
                    && unit(p.thresh)
                    && range(p.settle_v, 0.001, 10.0)
                    && clock(rate_hz)
            }
            K2000Vast {
                portamento_keys_s,
                gain,
                ..
            } => range(portamento_keys_s, 0.0, 3000.0) && range(gain, 0.0, 2.0),
            Es5505Chip {
                bank,
                clock_scale,
                cutoff,
                gain,
                ..
            } => bank < 4 && range(clock_scale, 0.25, 2.0) && unit(cutoff) && range(gain, 0.0, 3.0),
            PvxVoice {
                wave_mix,
                cutoff,
                resonance,
                drive,
                decay,
                ..
            } => [wave_mix, cutoff, resonance, drive, decay]
                .into_iter()
                .all(unit),
            DacStage {
                profile,
                clock_hold,
                drive,
            } => {
                unit(clock_hold)
                    && range(drive, 0.1, 8.0)
                    && match profile {
                        ConverterProfile::CzProvisional { track, .. } => unit(track),
                        ConverterProfile::R2rOffset { skew } => unit(skew),
                        ConverterProfile::LinearSigned { bits } => (4..=16).contains(&bits),
                        _ => true,
                    }
            }
            GenesisPcmDac {
                mode: PcmMode::Pcm8 {
                    rate_hz, jitter, ..
                },
            } => range(rate_hz, 2000.0, 32000.0) && unit(jitter),
            OtisCapture {
                beats, gain, slot, ..
            } => slot < 8 && range(beats, 0.5, 16.0) && range(gain, 0.0, 2.0),
            BesselMembrane { base_hz, params } => range(base_hz, 22.0, 1800.0) && params.is_valid(),
            BeaterImpulse { base_hz, params } => range(base_hz, 24.0, 3200.0) && params.is_valid(),
            DualAvOsc { params } => params.is_valid(),
            MurzinAns { params } => params.is_valid(),
            K2600Kb3 {
                drawbars,
                keyclick,
                gain,
                ..
            } => drawbars.iter().all(|&d| d <= 8) && keyclick <= 127 && range(gain, 0.1, 2.0),
            AquiferSwarm { params } => params.is_valid(),
            DroidGraph { params } => {
                params.xyzw.iter().all(|&value| unit(value))
                    && unit(params.neural_mix)
                    && unit(params.depth)
                    && range(params.attack, 0.001, 0.301)
                    && range(params.release, 0.005, 2.005)
                    && unit(params.level)
                    && usize::from(params.memory_bank) < crate::droid_memory_bank::BANKS
            }
            Delay { params } => params.is_valid(),
            PickupLooper { feedback, beats, gain } => {
                unit(feedback) && range(beats, 1.0, 16.0) && range(gain, 0.0, 2.0)
            }
            GenesisPcmDac { .. } | GenesisBoard { .. } | CrtSpeaker { .. } => true,
        }
    }
    pub const fn badge(&self) -> &'static str {
        match self {
            Self::Probe { .. } => "PROBE",
            Self::Drive { .. } => "DRIVE",
            Self::Vca { .. } => "VCA",
            Self::Mixer { .. } => "MIXER",
            Self::Seance { .. } => "SEANCE",
            Self::BbRegister { .. } => "REG",
            Self::BbConverter { .. } => "CONV",
            Self::BbAdapter { .. } => "ADAPT",
            Self::BbLookup { .. } => "LKUP",
            Self::BbLookup2 { .. } => "LKUP2",
            Self::BbSwitch { .. } => "SWCH",
            Self::BbCounter { .. } => "CNT",
            Self::BbCounter2 { .. } => "CNT2",
            Self::BbPipeline { .. } => "PIPE",
            Self::BbFan { .. } => "FAN32",
            Self::BbLattice { .. } => "LAT4X4",
            Self::BbParallelSum { .. } => "PSUM",
            Self::BbWheel { .. } => "WHEEL",
            Self::BbRoulette { .. } => "ROUL",
            Self::BbShield { .. } => "SHLD",
            Self::BbSigil { .. } => "SGIL",
            Self::BbWatchtower { .. } => "WTCH",
            Self::BbDream { .. } => "DREM",
            Self::Kinetic { .. } => "KINE",
            Self::DoubleHelix { .. } => "HLIX",
            Self::BbYarrow { .. } => "YARR",
            Self::BbKamea { .. } => "KAMA",
            Self::BbNamagiri { .. } => "NAMA",
            Self::K2000Vast { .. } => "K2000",
            Self::Es5505Chip { .. } => "ES5505",
            Self::PvxVoice { .. } => "PVX-IN",
            Self::GenesisPcmDac { .. } => "GENDAC",
            Self::GenesisBoard { .. } => "GENBRD",
            Self::CrtSpeaker { .. } => "CRTTV",
            Self::DacStage { .. } => "DACSTG",
            Self::OtisCapture { .. } => "OTCAP",
            Self::BesselMembrane { .. } => "BESSEL",
            Self::BeaterImpulse { .. } => "BEATER",
            Self::DualAvOsc { .. } => "AVOSC",
            Self::MurzinAns { .. } => "ANS",
            Self::K2600Kb3 { .. } => "KB3",
            Self::AquiferSwarm { .. } => "SWARM",
            Self::DroidGraph { .. } => "DROID",
            Self::Esq1Voice { .. } => "ESQ1",
            Self::Cz5000 { .. } => "CZ5K",
            Self::Mn3209Chorus { .. } => "BBD",
            Self::Cathedral { .. } => "CATH",
            Self::Waveset { .. } => "WSET",
            Self::Tau { .. } => "TAU",
            Self::Aggregate { .. } => "AGG32",
            Self::DisorderResonator { .. } => "DISORDER",
            Self::Gendyn { .. } => "GEND",
            Self::Parametron { .. } => "PMTRN",
            Self::CodaVowel { .. } => "CODA",
            Self::PickupLooper { .. } => "LOOP",
            Self::Delay { .. } => "DELAY",
            Self::Plugin => "PLUGIN",
            Self::Esq1Osc { .. } => "ESQOSC",
            Self::Esq1Filter { .. } => "ESQVCF",
            Self::Esq1Envelope { .. } => "ESQENV",
            Self::Esq1Lfo { .. } => "ESQLFO",
            Self::Esq1Dca { .. } => "ESQDCA",
            Self::IonFilter { .. } => "IONVCF",
            Self::IonOsc { .. } => "IONOSC",
            Self::IonDrive { .. } => "IONDRV",
            Self::IonEnvelope { .. } => "IONENV",
            Self::IonLfo { .. } => "IONLFO",
        }
    }

    pub const fn title(&self) -> &'static str {
        match self {
            Self::Probe { .. } => "Probe",
            Self::Drive { .. } => "Drive",
            Self::Vca { .. } => "VCA / Gain",
            Self::Mixer { .. } => "Stereo Mixer",
            Self::Seance { .. } => "Séance STFT + Expanders",
            Self::BbRegister { .. } => "Clocked Register",
            Self::BbConverter { .. } => "ADC / DAC Converter",
            Self::BbAdapter { .. } => "Format & Bit Adapter",
            Self::BbLookup { .. } => "Lookup (10 Families)",
            Self::BbLookup2 { .. } => "Lookup2 (Logic/Math/Walsh)",
            Self::BbSwitch { .. } => "Switch (Select/Bits/Mix)",
            Self::BbCounter { .. } => "Counter (Loop/1-Shot/Pend)",
            Self::BbCounter2 { .. } => "Counter 2 (N/D Polymeter)",
            Self::BbPipeline { .. } => "Pipeline (Delay/Spread)",
            Self::BbFan { .. } => "Fan (32-Way Router)",
            Self::BbLattice { .. } => "Lattice (4x4 XY Bindubba)",
            Self::BbParallelSum { .. } => "Parallel Sum (8-Tap FIR)",
            Self::BbWheel { .. } => "Wheel (24-Stage Pseudo)",
            Self::BbRoulette { .. } => "Roulette (PLL Coast VCO)",
            Self::BbShield { .. } => "Shield (geomancy)",
            Self::BbSigil { .. } => "Sigil Reader",
            Self::BbWatchtower { .. } => "Enochian Watchtower",
            Self::BbDream { .. } => "Namagiri Dream",
            Self::Kinetic { .. } => "Kinetic Sculpture",
            Self::DoubleHelix { .. } => "Double Helix",
            Self::BbYarrow { .. } => "Yarrow (six lines)",
            Self::BbKamea { .. } => "Kamea (magic square)",
            Self::BbNamagiri { .. } => "Namagiri (Ramanujan CF)",
            Self::K2000Vast { .. } => "K2000 31-Alg V.A.S.T.",
            Self::Es5505Chip { .. } => "ES5505 Register Chip",
            Self::PvxVoice { .. } => "PVX Ext-Audio Filter Voice",
            Self::GenesisPcmDac { .. } => "Genesis Host PCM DAC",
            Self::GenesisBoard { .. } => "Genesis Board (VA2/VA6/M2)",
            Self::CrtSpeaker { .. } => "CRT TV Speaker (13\"/20\")",
            Self::DacStage { .. } => "DAC Stage (YM/CZ/Linear)",
            Self::OtisCapture { .. } => "Otis Capture (Kit Looper)",
            Self::BesselMembrane { .. } => "Bessel Modal Membrane + Shell",
            Self::BeaterImpulse { .. } => "Beater-Algebra Transient Impulse",
            Self::DualAvOsc { .. } => "Fischinger Chladni Dual A/V Osc",
            Self::MurzinAns { .. } => "Murzin ANS Optical Photosynth",
            Self::K2600Kb3 { .. } => "K2600 KB3 Tonewheel Organ",
            Self::AquiferSwarm { .. } => "3D Aquifer Pulsar Swarm + Probes",
            Self::DroidGraph { .. } => "Leviathan Droid Graph Synth",
            Self::Esq1Voice { .. } => "ESQ-1 Hybrid Synth",
            Self::Cz5000 { .. } => "CZ-5000 Twin uPD933 + Chorus",
            Self::Mn3209Chorus { .. } => "MN3209-inspired Stereo Chorus",
            Self::Cathedral { .. } => "Cathedral · FX Cartridge",
            Self::Waveset { .. } => "Waveset",
            Self::Tau { .. } => "Tau Transform",
            Self::Aggregate { .. } => "Aggregate Synthesis",
            Self::DisorderResonator { .. } => "Disordered Resonator Network",
            Self::Gendyn { .. } => "GENDYN Stochastic Oscillator",
            Self::Parametron { .. } => "Parametron Ring",
            Self::CodaVowel { .. } => "Coda Vowel + Spermaceti IPI",
            Self::PickupLooper { .. } => "Pickup Looper",
            Self::Delay { .. } => "Delay",
            Self::Plugin => "Plugin",
            Self::Esq1Osc { .. } => "ESQ-1 Oscillators + DCA 1–3",
            Self::Esq1Filter { .. } => "ESQ-1 Filter",
            Self::Esq1Envelope { .. } => "ESQ-1 Envelope",
            Self::Esq1Lfo { .. } => "ESQ-1 LFO",
            Self::Esq1Dca { .. } => "ESQ-1 DCA4 + Pan",
            Self::IonFilter { .. } => "Ion Filter",
            Self::IonOsc { .. } => "Ion Oscillators",
            Self::IonDrive { .. } => "Ion Drive",
            Self::IonEnvelope { .. } => "Ion Envelope",
            Self::IonLfo { .. } => "Ion LFO",
        }
    }

    /// True if this node's `ByteBus` output is clocked/latching and therefore safe to break a cycle
    /// via 1-sample wire delay (matching Rack's 1-sample cable hop for feedback loops).
    pub const fn is_latching_bus_sender(&self) -> bool {
        matches!(
            self,
            Self::Seance { .. }
                | Self::BbRegister { .. }
                | Self::BbAdapter { .. }
                | Self::BbCounter { .. }
                | Self::BbCounter2 { .. }
                | Self::BbPipeline { .. }
                | Self::BbLattice { .. }
                | Self::BbParallelSum { .. }
                | Self::BbWheel { .. }
                | Self::BbRoulette { .. }
                | Self::BbShield { .. }
                | Self::BbSigil { .. }
                | Self::BbWatchtower { .. }
                | Self::BbDream { .. }
                | Self::Kinetic { .. }
                | Self::DoubleHelix { .. }
                | Self::BbYarrow { .. }
                | Self::BbKamea { .. }
                | Self::BbNamagiri { .. }
                | Self::DualAvOsc { .. }
                | Self::Parametron { .. }
                | Self::MurzinAns { .. }
                | Self::AquiferSwarm { .. }
        )
    }

    pub const fn input_ports(&self) -> &'static [(&'static str, SignalKind)] {
        match self {
            Self::Probe { .. } => &[("Stereo in", SignalKind::Audio)],
            Self::Drive { .. } => &[("Stereo in", SignalKind::Audio), ("Drive CV", SignalKind::Cv)],
            Self::Vca { .. } => &[("Stereo in", SignalKind::Audio), ("Gain CV", SignalKind::Cv)],
            Self::Mixer { .. } => &[
                ("Stereo 1", SignalKind::Audio),
                ("Stereo 2", SignalKind::Audio),
                ("Stereo 3", SignalKind::Audio),
                ("Stereo 4", SignalKind::Audio),
            ],
            Self::Seance { .. } => &[
                ("In A", SignalKind::Audio),
                ("Ref B", SignalKind::Audio),
                ("Reset", SignalKind::Gate),
                ("Mask", SignalKind::ByteBus),
                ("Freeze", SignalKind::Gate),
            ],
            Self::BbRegister { .. } => &[
                ("Bus In", SignalKind::ByteBus),
                ("Clock", SignalKind::Gate),
                ("Reset", SignalKind::Gate),
            ],
            Self::BbConverter { .. } => &[
                ("Mono (L+R)/2", SignalKind::Audio),
                ("Bus In", SignalKind::ByteBus),
                ("Clock", SignalKind::Gate),
            ],
            Self::BbAdapter { .. } => &[
                ("Bus In", SignalKind::ByteBus),
                ("Clock", SignalKind::Gate),
                ("Reset", SignalKind::Gate),
            ],
            Self::BbLookup { .. } => &[
                ("Bus In", SignalKind::ByteBus),
                ("Mono (L+R)/2", SignalKind::Audio),
                ("Jump", SignalKind::Gate),
                ("Shape CV", SignalKind::Cv),
            ],
            Self::BbLookup2 { .. } => &[
                ("Bus A", SignalKind::ByteBus),
                ("Bus B", SignalKind::ByteBus),
                ("Shape CV", SignalKind::Cv),
            ],
            Self::BbSwitch { .. } => &[
                ("Bus A", SignalKind::ByteBus),
                ("Bus B", SignalKind::ByteBus),
                ("Bus C", SignalKind::ByteBus),
            ],
            Self::BbCounter { .. } => &[
                ("Inc Bus", SignalKind::ByteBus),
                ("Clock", SignalKind::Gate),
                ("Reset", SignalKind::Gate),
            ],
            Self::BbCounter2 { .. } => &[
                ("Ratio Bus", SignalKind::ByteBus),
                ("Clock", SignalKind::Gate),
                ("Reset", SignalKind::Gate),
            ],
            Self::BbPipeline { .. } => &[
                ("Bus In", SignalKind::ByteBus),
                ("Loop", SignalKind::Gate),
                ("Clock", SignalKind::Gate),
                ("Reset", SignalKind::Gate),
            ],
            Self::BbFan { .. } => &[
                ("Com (L+R)/2", SignalKind::Audio),
                ("Addr Bus", SignalKind::ByteBus),
                ("Clock", SignalKind::Gate),
                ("Reset", SignalKind::Gate),
            ],
            Self::BbLattice { .. } => &[
                ("H Clk", SignalKind::Gate),
                ("V Clk", SignalKind::Gate),
                ("Jump H", SignalKind::Gate),
                ("Jump V", SignalKind::Gate),
                ("Bus Jmp", SignalKind::ByteBus),
                ("Reset", SignalKind::Gate),
            ],
            Self::BbParallelSum { .. } => &[
                ("Inject (L+R)/2", SignalKind::Audio),
                ("Mask Bus", SignalKind::ByteBus),
                ("Clock", SignalKind::Gate),
                ("Reset", SignalKind::Gate),
            ],
            Self::BbWheel { .. } => &[
                ("Capture", SignalKind::Gate),
                ("Clock", SignalKind::Gate),
                ("Reset", SignalKind::Gate),
            ],
            Self::BbRoulette { .. } => &[
                ("Track (L+R)/2", SignalKind::Audio),
                ("Spin Gate", SignalKind::Gate),
                ("Div Clk", SignalKind::Gate),
                ("Range CV", SignalKind::Cv),
                ("Reset", SignalKind::Gate),
            ],
            Self::BbShield { .. } => &[
                ("Mothers 1-2", SignalKind::ByteBus), ("Mothers 3-4", SignalKind::ByteBus),
                ("Point", SignalKind::Gate), ("Clock", SignalKind::Gate),
                ("Cast", SignalKind::Gate), ("Flaw", SignalKind::Gate),
                ("Reset", SignalKind::Gate),
            ],
            Self::BbSigil { .. } | Self::BbWatchtower { .. } => &[
                ("Word", SignalKind::ByteBus), ("Seed V/Oct", SignalKind::Cv),
                ("Clock", SignalKind::Gate), ("Reset", SignalKind::Gate),
            ],
            Self::BbDream { .. } => &[
                ("V/Oct", SignalKind::Cv), ("Clock", SignalKind::Gate),
                ("Sleep", SignalKind::Gate), ("Recall", SignalKind::Gate),
                ("Forget", SignalKind::Gate),
            ],
            Self::Kinetic { .. } => &[
                ("Clock", SignalKind::Gate), ("Reset", SignalKind::Gate),
                ("Drive", SignalKind::Cv), ("Coupling", SignalKind::Cv),
                ("Damping", SignalKind::Cv), ("Transpose", SignalKind::Cv),
            ],
            Self::DoubleHelix { .. } => &[
                ("Clock", SignalKind::Gate), ("Reset", SignalKind::Gate),
                ("Winding", SignalKind::Cv), ("Rotation", SignalKind::Cv),
                ("Reach", SignalKind::Cv), ("Transpose", SignalKind::Cv),
            ],
            Self::BbYarrow { .. } => &[("Cast", SignalKind::Gate), ("Reset", SignalKind::Gate)],
            Self::BbKamea { .. } => &[
                ("Present", SignalKind::ByteBus),
                ("Future", SignalKind::ByteBus),
                ("V/Oct", SignalKind::Cv),
                ("Delta", SignalKind::Cv),
                ("Scan", SignalKind::Cv),
                ("Level", SignalKind::Cv),
            ],
            Self::BbNamagiri { .. } => &[
                ("Clock", SignalKind::Gate),
                ("Reset", SignalKind::Gate),
                ("Step Bus", SignalKind::ByteBus),
                ("Angle CV", SignalKind::Cv),
            ],
            Self::K2000Vast { .. } => &[
                ("V/Oct", SignalKind::Cv),
                ("Gate", SignalKind::Gate),
                ("Vel", SignalKind::Cv),
                ("Audio In", SignalKind::Audio),
                ("Mod CV", SignalKind::Cv),
                ("ByteBus", SignalKind::ByteBus),
            ],
            Self::Es5505Chip { .. } => &[
                ("V/Oct", SignalKind::Cv),
                ("Gate", SignalKind::Gate),
                ("Vel", SignalKind::Cv),
                ("Patch Bus", SignalKind::ByteBus),
            ],
            Self::PvxVoice { .. } => &[
                ("V/Oct", SignalKind::Cv),
                ("Gate", SignalKind::Gate),
                ("Vel", SignalKind::Cv),
                ("Ext Audio", SignalKind::Audio),
                ("Cut CV", SignalKind::Cv),
            ],
            Self::GenesisPcmDac { .. }
            | Self::GenesisBoard { .. }
            | Self::CrtSpeaker { .. }
            | Self::DacStage { .. } => &[("Audio In", SignalKind::Audio)],
            Self::OtisCapture { .. } => &[
                ("Audio In", SignalKind::Audio),
                ("Arm", SignalKind::Gate),
                ("Clock", SignalKind::Gate),
            ],
            Self::BesselMembrane { .. } => &[
                ("Excite In", SignalKind::Audio),
                ("Trig", SignalKind::Gate),
                ("V/Oct", SignalKind::Cv),
                ("Strike R", SignalKind::Cv),
                ("Air / Glide", SignalKind::Cv),
            ],
            Self::BeaterImpulse { .. } => &[
                ("Trig", SignalKind::Gate),
                ("V/Oct", SignalKind::Cv),
                ("Vel / Idx", SignalKind::Cv),
                ("Algebra CV", SignalKind::Cv),
                ("ByteBus", SignalKind::ByteBus),
            ],
            Self::DualAvOsc { .. } => &[
                ("Excite In", SignalKind::Audio),
                ("V/Oct A", SignalKind::Cv),
                ("V/Oct B", SignalKind::Cv),
                ("Mode M/N", SignalKind::Cv),
                ("Optic FB", SignalKind::Cv),
                ("Field Bus", SignalKind::ByteBus),
            ],
            Self::MurzinAns { .. } => &[
                ("Lamp In", SignalKind::Audio),
                ("V/Oct", SignalKind::Cv),
                ("Scan CV", SignalKind::Cv),
                ("Speed CV", SignalKind::Cv),
                ("Slew CV", SignalKind::Cv),
                ("Field Bus", SignalKind::ByteBus),
            ],
            Self::K2600Kb3 { .. } => &[
                ("V/Oct", SignalKind::Cv),
                ("Gate", SignalKind::Gate),
                ("Drawbar CV", SignalKind::Cv),
                ("Field Bus", SignalKind::ByteBus),
            ],
            Self::AquiferSwarm { .. } => &[
                ("Cistern In", SignalKind::Audio),
                ("V/Oct", SignalKind::Cv),
                ("Locus CV", SignalKind::Cv),
                ("Duty CV", SignalKind::Cv),
                ("Swarm CV", SignalKind::Cv),
                ("Field Bus", SignalKind::ByteBus),
            ],
            Self::DroidGraph { .. } => &[
                ("V/Oct", SignalKind::Cv),
                ("Gate", SignalKind::Gate),
                ("Velocity", SignalKind::Cv),
                ("X CV", SignalKind::Cv),
                ("Y CV", SignalKind::Cv),
                ("Z CV", SignalKind::Cv),
                ("W CV", SignalKind::Cv),
                ("Phase CV", SignalKind::Cv),
                ("Amp CV", SignalKind::Cv),
                ("Reset", SignalKind::Gate),
            ],
            Self::Delay { .. } => &[("In", SignalKind::Audio), ("Send CV", SignalKind::Cv)],
            Self::Plugin => &[
                ("In", SignalKind::Audio),
                ("Mod CV", SignalKind::Cv),
                ("V/Oct", SignalKind::Cv),
                ("Gate", SignalKind::Gate),
                ("Vel", SignalKind::Cv),
            ],
            Self::Cz5000 { .. } => &[
                ("Gate", SignalKind::Gate),
                ("V/Oct", SignalKind::Cv),
                ("DCW CV", SignalKind::Cv),
                ("Upper V/Oct", SignalKind::Cv),
                ("Chorus CV", SignalKind::Cv),
                ("ByteBus", SignalKind::ByteBus),
            ],
            Self::Mn3209Chorus { .. } => &[
                ("Audio In", SignalKind::Audio),
                ("Depth CV", SignalKind::Cv),
                ("Rate CV", SignalKind::Cv),
            ],
            Self::Esq1Osc { .. } => &[("Pitch V/Oct", SignalKind::Cv), ("Reset", SignalKind::Gate), ("Mod A", SignalKind::Cv), ("Mod B", SignalKind::Cv)],
            Self::Esq1Filter { .. } => &[("Stereo in", SignalKind::Audio), ("Cutoff V/Oct", SignalKind::Cv), ("Resonance CV", SignalKind::Cv)],
            Self::Esq1Envelope { .. } => &[("Gate", SignalKind::Gate), ("Velocity CV", SignalKind::Cv), ("Key V/Oct", SignalKind::Cv)],
            Self::Esq1Lfo { .. } => &[("Trigger", SignalKind::Gate), ("Rate V/Oct", SignalKind::Cv), ("Depth CV", SignalKind::Cv)],
            Self::Esq1Dca { .. } => &[("Stereo in", SignalKind::Audio), ("Envelope CV", SignalKind::Cv), ("Pan CV", SignalKind::Cv)],
            Self::IonFilter { .. } => &[
                ("Audio In", SignalKind::Audio),
                ("Cutoff V/Oct", SignalKind::Cv),
                ("Resonance CV", SignalKind::Cv),
            ],
            Self::IonOsc { .. } => &[
                ("V/Oct", SignalKind::Cv),
                ("FM CV", SignalKind::Cv),
                ("Shape CV", SignalKind::Cv),
            ],
            Self::IonDrive { .. } => &[("Stereo in", SignalKind::Audio), ("Drive CV", SignalKind::Cv)],
            Self::IonEnvelope { .. } => &[("Gate", SignalKind::Gate), ("Velocity CV", SignalKind::Cv)],
            Self::IonLfo { .. } => &[("Rate V/Oct", SignalKind::Cv), ("Reset", SignalKind::Gate)],
            Self::Cathedral { .. } => &[
                ("Stereo in", SignalKind::Audio), ("FX return", SignalKind::Audio),
                ("Root V/Oct", SignalKind::Cv), ("Decay CV", SignalKind::Cv),
                ("Diffusion CV", SignalKind::Cv), ("Program", SignalKind::ByteBus),
                ("Shimmer CV", SignalKind::Cv), ("Freeze", SignalKind::Gate),
                ("Strike", SignalKind::Gate),
            ],
            Self::Waveset { .. } | Self::Tau { .. } => &[
                ("A L/R", SignalKind::Audio), ("B L/R", SignalKind::Audio),
                ("Pitch V/Oct", SignalKind::Cv), ("Morph CV", SignalKind::Cv),
                ("Hold", SignalKind::Gate), ("Select", SignalKind::ByteBus),
            ],
            Self::Aggregate { .. } => &[
                ("Analyze L/R", SignalKind::Audio),
                ("Material L/R", SignalKind::Audio),
                ("Pitch V/Oct", SignalKind::Cv),
                ("Morph CV", SignalKind::Cv),
                ("Hold", SignalKind::Gate),
                ("Octaves", SignalKind::ByteBus),
            ],
            Self::DisorderResonator { .. } => &[
                ("V/Oct", SignalKind::Cv),
                ("Strike", SignalKind::Gate),
                ("Excite L/R", SignalKind::Audio),
                ("Strength", SignalKind::Cv),
                ("Coupling CV", SignalKind::Cv),
                ("Disorder CV", SignalKind::Cv),
                ("Excite position", SignalKind::Cv),
                ("Pickup position", SignalKind::Cv),
                ("Reset", SignalKind::Gate),
            ],
            Self::Parametron { .. } => &[
                ("Excite In", SignalKind::Audio),
                ("Quench", SignalKind::Gate),
                ("V/Oct", SignalKind::Cv),
                ("Drive CV", SignalKind::Cv),
                ("Vote CV", SignalKind::Cv),
                ("ByteBus", SignalKind::ByteBus),
            ],
            Self::Gendyn { .. } => &[
                ("Pitch V/Oct", SignalKind::Cv),
                ("Gate", SignalKind::Gate),
                ("Amp walk CV", SignalKind::Cv),
                ("Time walk CV", SignalKind::Cv),
                ("Hold", SignalKind::Gate),
                ("ByteBus", SignalKind::ByteBus),
                ("Reset", SignalKind::Gate),
            ],
            Self::CodaVowel { .. } => &[
                ("V/Oct", SignalKind::Cv),
                ("Strike", SignalKind::Gate),
                ("Excite L/R", SignalKind::Audio),
                ("Velocity", SignalKind::Cv),
                ("Vowel CV", SignalKind::Cv),
                ("Sac Len CV", SignalKind::Cv),
                ("Stretch CV", SignalKind::Cv),
                ("Reset", SignalKind::Gate),
                ("Off-Axis CV", SignalKind::Cv),
            ],
            Self::Esq1Voice { .. } => &[
                ("Ext Audio", SignalKind::Audio),
                ("Gate", SignalKind::Gate),
                ("V/Oct", SignalKind::Cv),
                ("Cutoff CV", SignalKind::Cv),
                ("Sync / Wave", SignalKind::Cv),
                ("ByteBus", SignalKind::ByteBus),
            ],
            Self::PickupLooper { .. } => &[
                ("In", SignalKind::Audio),
                ("Record", SignalKind::Gate),
                ("Trig", SignalKind::Gate),
            ],
        }
    }

    pub const fn output_ports(&self) -> &'static [(&'static str, SignalKind)] {
        match self {
            Self::Probe { .. } | Self::Drive { .. } | Self::Vca { .. } | Self::Mixer { .. } =>
                &[("Stereo out", SignalKind::Audio)],
            Self::Seance { .. } => &[
                ("Audio", SignalKind::Audio),
                ("Act Bus", SignalKind::ByteBus),
            ],
            Self::BbRegister { .. } | Self::BbSwitch { .. } | Self::BbPipeline { .. } => {
                &[("Bus Out", SignalKind::ByteBus)]
            }
            Self::BbConverter { .. } => &[
                ("ADC Bus", SignalKind::ByteBus),
                ("DAC Out", SignalKind::Audio),
            ],
            Self::BbAdapter { .. } => &[
                ("Bus Out", SignalKind::ByteBus),
                ("Bipolar", SignalKind::Audio),
                ("Level CV", SignalKind::Cv),
                ("Trig", SignalKind::Gate),
            ],
            Self::BbLookup { .. } | Self::BbLookup2 { .. } => &[
                ("Bus Out", SignalKind::ByteBus),
                ("Audio", SignalKind::Audio),
            ],
            Self::BbCounter { .. } | Self::BbCounter2 { .. } => &[
                ("Bus Out", SignalKind::ByteBus),
                ("Carry", SignalKind::Gate),
            ],
            Self::BbFan { .. } => &[
                ("Bus Out", SignalKind::ByteBus),
                ("Com Out", SignalKind::Audio),
                ("EOC", SignalKind::Gate),
            ],
            Self::BbLattice { .. } => &[
                ("CV Out", SignalKind::Cv),
                ("Inv CV", SignalKind::Cv),
                ("Slew A", SignalKind::Cv),
                ("Slew B", SignalKind::Cv),
                ("Bus Out", SignalKind::ByteBus),
            ],
            Self::BbParallelSum { .. } => &[
                ("Audio", SignalKind::Audio),
                ("CV Out", SignalKind::Cv),
                ("Bus Out", SignalKind::ByteBus),
                ("Gate", SignalKind::Gate),
            ],
            Self::BbWheel { .. } => &[
                ("Loop Bus", SignalKind::ByteBus),
                ("Free Bus", SignalKind::ByteBus),
                ("U DAC", SignalKind::Audio),
                ("G Bell", SignalKind::Cv),
                ("Loop Gate", SignalKind::Gate),
            ],
            Self::BbRoulette { .. } => &[
                ("Lo Bus", SignalKind::ByteBus),
                ("Hi Bus", SignalKind::ByteBus),
                ("Result", SignalKind::ByteBus),
                ("VCO Out", SignalKind::Audio),
            ],
            Self::BbShield { .. } => &[
                ("Taps", SignalKind::Gate), ("V/Oct", SignalKind::Cv),
                ("Root V/Oct", SignalKind::Cv), ("Figure", SignalKind::ByteBus),
                ("Judge", SignalKind::ByteBus), ("Botch", SignalKind::Gate),
                ("Start", SignalKind::Gate),
            ],
            Self::BbSigil { .. } => &[
                ("Loop V/Oct", SignalKind::Cv), ("Letter", SignalKind::ByteBus),
                ("Loop address", SignalKind::ByteBus), ("Start", SignalKind::Gate),
                ("Cell", SignalKind::ByteBus), ("Word + letter", SignalKind::ByteBus),
            ],
            Self::BbWatchtower { .. } => &[
                ("Loop V/Oct", SignalKind::Cv), ("Letter", SignalKind::ByteBus),
                ("Loop address", SignalKind::ByteBus), ("Start", SignalKind::Gate),
            ],
            Self::BbDream { .. } => &[
                ("Dream", SignalKind::Cv), ("Playing", SignalKind::Gate),
            ],
            Self::Kinetic { .. } => &[
                ("Mix", SignalKind::Audio), ("Pitch", SignalKind::Cv),
                ("Gate", SignalKind::Gate), ("Velocity", SignalKind::Cv),
                ("Blade", SignalKind::ByteBus),
            ],
            Self::DoubleHelix { .. } => &[
                ("Mix", SignalKind::Audio),
                ("Pitch A", SignalKind::Cv), ("Gate A", SignalKind::Gate), ("Width A", SignalKind::Cv),
                ("Pitch B", SignalKind::Cv), ("Gate B", SignalKind::Gate), ("Width B", SignalKind::Cv),
                ("Cursor", SignalKind::ByteBus), ("Tick", SignalKind::Gate),
            ],
            Self::BbYarrow { .. } => &[
                ("Present", SignalKind::ByteBus),
                ("Future", SignalKind::ByteBus),
                ("Change", SignalKind::ByteBus),
                ("Moving", SignalKind::Gate),
            ],
            Self::BbKamea { .. } => &[
                ("Mix", SignalKind::Audio),
                ("A", SignalKind::Audio),
                ("B", SignalKind::Audio),
                ("C", SignalKind::Audio),
                ("D", SignalKind::Audio),
                ("Diag", SignalKind::Audio),
                ("Anti", SignalKind::Audio),
            ],
            Self::BbNamagiri { .. } => &[
                ("V/Oct", SignalKind::Cv),
                ("Gate", SignalKind::Gate),
                ("Vel", SignalKind::Cv),
                ("Real", SignalKind::Cv),
                ("Imag", SignalKind::Cv),
                ("Phase", SignalKind::Cv),
                ("Delta", SignalKind::Cv),
                ("Conv", SignalKind::Gate),
                ("EOC", SignalKind::Gate),
                ("Bus Out", SignalKind::ByteBus),
            ],
            Self::K2000Vast { .. }
            | Self::Es5505Chip { .. }
            | Self::PvxVoice { .. }
            | Self::GenesisPcmDac { .. }
            | Self::GenesisBoard { .. }
            | Self::CrtSpeaker { .. } => &[("Audio", SignalKind::Audio)],
            Self::DacStage { .. } => &[
                ("Audio", SignalKind::Audio),
                ("Word (L+R)/2", SignalKind::ByteBus),
            ],
            Self::OtisCapture { .. } => &[("Rec", SignalKind::Gate), ("Done", SignalKind::Gate)],
            Self::BesselMembrane { .. } => &[
                ("Center L / Rim R", SignalKind::Audio),
                ("Center", SignalKind::Audio),
                ("Rim", SignalKind::Audio),
            ],
            Self::BeaterImpulse { .. } => &[
                ("Drum Out", SignalKind::Audio),
                ("Click Spike", SignalKind::Audio),
            ],
            Self::DualAvOsc { .. } => &[
                ("Chladni L/R", SignalKind::Audio),
                ("Osc A", SignalKind::Audio),
                ("Osc B", SignalKind::Audio),
                ("Nodal CV", SignalKind::Cv),
                ("Optic Byte", SignalKind::ByteBus),
            ],
            Self::MurzinAns { .. } => &[
                ("ANS L/R", SignalKind::Audio),
                ("Sub / Low", SignalKind::Audio),
                ("Air / High", SignalKind::Audio),
                ("Spec Byte", SignalKind::ByteBus),
            ],
            Self::K2600Kb3 { .. } => &[("Organ Out", SignalKind::Audio)],
            Self::AquiferSwarm { .. } => &[
                ("Aquifer L/R", SignalKind::Audio),
                ("Probes Dry", SignalKind::Audio),
                ("Swarm CV", SignalKind::Cv),
                ("Octant Byte", SignalKind::ByteBus),
            ],
            Self::DroidGraph { .. } => &[
                ("Audio", SignalKind::Audio),
                ("Envelope", SignalKind::Cv),
            ],
            Self::Cz5000 { .. } => &[
                ("Stereo", SignalKind::Audio),
                ("Dry PD", SignalKind::Audio),
                ("Chip B Tap", SignalKind::Audio),
            ],
            Self::Mn3209Chorus { .. } => &[
                ("Stereo", SignalKind::Audio),
                ("Wet BBD", SignalKind::Audio),
            ],
            Self::Esq1Osc { .. } => &[("Mix", SignalKind::Audio), ("OSC1", SignalKind::Audio), ("OSC2", SignalKind::Audio), ("OSC3", SignalKind::Audio)],
            Self::Esq1Filter { .. } => &[("Stereo", SignalKind::Audio)],
            Self::Esq1Envelope { .. } => &[("Envelope", SignalKind::Cv)],
            Self::Esq1Lfo { .. } => &[("LFO", SignalKind::Cv)],
            Self::Esq1Dca { .. } => &[("Stereo", SignalKind::Audio)],
            Self::IonFilter { .. } => &[("Audio", SignalKind::Audio)],
            Self::IonOsc { .. } => &[
                ("Osc 1", SignalKind::Audio),
                ("Osc 2", SignalKind::Audio),
                ("Osc 3", SignalKind::Audio),
                ("Ring", SignalKind::Audio),
            ],
            Self::IonDrive { .. } => &[("Stereo", SignalKind::Audio)],
            Self::IonEnvelope { .. } => &[("Envelope", SignalKind::Cv)],
            Self::IonLfo { .. } => &[
                ("Sine", SignalKind::Cv),
                ("Cosine", SignalKind::Cv),
                ("Triangle", SignalKind::Cv),
                ("Cos Triangle", SignalKind::Cv),
                ("Saw", SignalKind::Cv),
                ("Cos Saw", SignalKind::Cv),
                ("Square", SignalKind::Cv),
                ("Cos Square", SignalKind::Cv),
            ],
            Self::Cathedral { .. } => &[
                ("Stereo", SignalKind::Audio), ("FX send", SignalKind::Audio),
                ("Program out", SignalKind::ByteBus),
            ],
            Self::Waveset { .. } => &[("Stereo", SignalKind::Audio), ("Cycle", SignalKind::Gate)],
            Self::Tau { .. } => &[("Stereo", SignalKind::Audio), ("F0 · 100 Hz/V", SignalKind::Cv)],
            Self::Aggregate { .. } => &[
                ("Stereo", SignalKind::Audio),
                ("Peak CV", SignalKind::Cv),
            ],
            Self::DisorderResonator { .. } => &[
                ("Audio", SignalKind::Audio),
                ("Energy", SignalKind::Cv),
            ],
            Self::Parametron { .. } => &[
                ("Audio", SignalKind::Audio),
                ("Phase Byte", SignalKind::ByteBus),
                ("Tally", SignalKind::Cv),
                ("Settled", SignalKind::Gate),
            ],
            Self::Gendyn { .. } => &[
                ("Audio", SignalKind::Audio),
                ("Cycle", SignalKind::Gate),
                ("Point 1", SignalKind::Cv),
            ],
            Self::CodaVowel { .. } => &[
                ("Stereo", SignalKind::Audio),
                ("Distal Sac", SignalKind::Audio),
                ("Envelope", SignalKind::Cv),
            ],
            Self::Esq1Voice { .. } => &[
                ("Stereo", SignalKind::Audio),
                ("Raw DOC", SignalKind::Audio),
                ("Env2 CV", SignalKind::Cv),
            ],
            Self::PickupLooper { .. } => &[("Loop Out", SignalKind::Audio)],
            Self::Delay { .. } => &[("Out", SignalKind::Audio)],
            Self::Plugin => &[("Out", SignalKind::Audio)],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PatchNodeDef {
    pub id: u16,
    pub pos: [f32; 2],
    pub bypassed: bool,
    /// Free keeps the historical autonomous clock; Composition freezes on pause.
    pub run_mode: leviathan_core::control::RunMode,
    pub module: PatchModule,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GraphError {
    Capacity,
    Parameter,
    NodeId,
    Endpoint,
    SignalType,
    DuplicateCable,
    MultipleWriters,
    ProcessorCapacity,
    DelayCapacity,
    CombinationalCycle,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PatchGraph {
    pub enabled: bool,
    pub aux_gain: f32,
    pub voicings: crate::cartridge::cathedral::Voicings,
    pub lane_return_modes: [LaneReturnMode; NUM_LANES],
    pub node_count: u8,
    pub nodes: [PatchNodeDef; MAX_PATCH_NODES],
    pub cable_count: u8,
    pub cables: [PatchCable; MAX_PATCH_CABLES],
    /// Computed topological execution order of `nodes[0..node_count]`.
    pub exec_order: [u8; MAX_PATCH_NODES],
    pub has_combinational_cycle: bool,
    /// Node-to-node cables that read the previous frame, independent of sort order.
    pub delayed_cables: [bool; MAX_PATCH_CABLES],
    pub compile_error: Option<GraphError>,
}

impl Default for PatchGraph {
    fn default() -> Self {
        let dummy = PatchNodeDef {
            id: 0,
            pos: [0.0_f32, 0.0_f32],
            bypassed: false,
            run_mode: leviathan_core::control::RunMode::Free,
            module: PatchModule::BbRegister {
                seed: 0,
                source: ClockSource::Auto,
                rate_hz: 8.0_f32,
            },
        };
        let dummy_cable = PatchCable {
            source: PatchSource::TransportClock,
            dest: PatchDest::MasterAuxReturn,
        };
        Self {
            enabled: true,
            aux_gain: 0.8_f32,
            voicings: crate::cartridge::cathedral::FACTORY,
            lane_return_modes: [LaneReturnMode::Auto; NUM_LANES],
            node_count: 0,
            nodes: [dummy; MAX_PATCH_NODES],
            cable_count: 0,
            cables: [dummy_cable; MAX_PATCH_CABLES],
            exec_order: core::array::from_fn(|i| i as u8),
            has_combinational_cycle: false,
            delayed_cables: [false; MAX_PATCH_CABLES],
            compile_error: None,
        }
    }
}

impl PatchGraph {
    #[inline]
    pub fn is_empty(&self) -> bool {
        !self.enabled || (self.node_count == 0 && self.cable_count == 0)
    }

    pub fn node_index(&self, id: u16) -> Option<usize> {
        let n = usize::from(self.node_count).min(MAX_PATCH_NODES);
        (0..n).find(|&i| self.nodes[i].id == id)
    }

    /// Validate before compiling. No invalid endpoint is silently skipped.
    pub fn source_kind(&self, source: PatchSource) -> Option<SignalKind> {
        use PatchSource::*;
        use SignalKind::*;
        match source {
            LaneAudio(l) if (l as usize) < NUM_LANES => Some(Audio),
            LanePitch(l) | LaneVel(l) if (l as usize) < NUM_LANES => Some(Cv),
            LaneGate(l) if (l as usize) < NUM_LANES => Some(Gate),
            KitAudio => Some(Audio),
            TransportClock | TransportReset | TransportRun | TransportFill => Some(Gate),
            TrackerByteBus | ShaderReturn => Some(ByteBus),
            AutomationZ | AutomationRoll | AutomationFeedback => Some(Cv),
            NodeOut { node_id, port } => self.node_index(node_id).and_then(|i| {
                self.nodes[i]
                    .module
                    .output_ports()
                    .get(port as usize)
                    .map(|p| p.1)
            }),
            _ => None,
        }
    }
    pub fn dest_kind(&self, dest: PatchDest) -> Option<SignalKind> {
        use PatchDest::*;
        use SignalKind::*;
        match dest {
            LaneAudioReturn(l) if (l as usize) < NUM_LANES => Some(Audio),
            LanePitchMod(l) if (l as usize) < NUM_LANES => Some(Cv),
            LaneGateOverride(l) if (l as usize) < NUM_LANES => Some(Gate),
            LaneByteBus(l) if (l as usize) < NUM_LANES => Some(ByteBus),
            MasterAuxReturn => Some(Audio),
            NodeIn { node_id, port } => self.node_index(node_id).and_then(|i| {
                self.nodes[i]
                    .module
                    .input_ports()
                    .get(port as usize)
                    .map(|p| p.1)
            }),
            _ => None,
        }
    }
    fn validate_structure(&self) -> Result<(), GraphError> {
        let n = self.node_count as usize;
        let c = self.cable_count as usize;
        if n > MAX_PATCH_NODES || c > MAX_PATCH_CABLES {
            return Err(GraphError::Capacity);
        }
        if !self.voicings.iter().flatten().all(|v| (-12.0..=36.0).contains(v)) {
            return Err(GraphError::Parameter);
        }
        if !self.aux_gain.is_finite() || !(0.0..=1.5).contains(&self.aux_gain) {
            return Err(GraphError::Parameter);
        }
        for (i, node) in self.nodes[..n].iter().enumerate() {
            if node.id == 0 || self.nodes[..i].iter().any(|other| other.id == node.id) {
                return Err(GraphError::NodeId);
            }
            if node
                .pos
                .iter()
                .any(|x| !x.is_finite() || x.abs() > MAX_PATCH_POSITION)
                || !node.module.valid_parameters()
            {
                return Err(GraphError::Parameter);
            }
            if let PatchModule::Seance { slots, .. } = node.module {
                if slots
                    .iter()
                    .filter(|s| matches!(s, SeanceSlotConfig::Freeze { .. }))
                    .count()
                    > MAX_FREEZE_SLOTS
                {
                    return Err(GraphError::ProcessorCapacity);
                }
            }
        }
        for (i, cable) in self.cables[..c].iter().enumerate() {
            let src = self.source_kind(cable.source).ok_or(GraphError::Endpoint)?;
            let dst = self.dest_kind(cable.dest).ok_or(GraphError::Endpoint)?;
            let delay_send_gate = matches!(src, SignalKind::Gate)
                && matches!(cable.dest, PatchDest::NodeIn { node_id, port: 1 }
                    if self.node_index(node_id).is_some_and(|index|
                        matches!(self.nodes[index].module, PatchModule::Delay { .. })));
            if src != dst && !delay_send_gate {
                return Err(GraphError::SignalType);
            }
            if self.cables[..i].contains(cable) {
                return Err(GraphError::DuplicateCable);
            }
            if matches!(dst, SignalKind::ByteBus | SignalKind::Gate)
                && self.cables[..i]
                    .iter()
                    .any(|other| other.dest == cable.dest)
            {
                return Err(GraphError::MultipleWriters);
            }
        }
        if self.nodes[..n].iter().filter(|node| matches!(node.module, PatchModule::Delay { .. })).count()
            > MAX_DELAY_SLOTS
        {
            return Err(GraphError::DelayCapacity);
        }
        // Heavy processor capacity is part of the contract, not a runtime surprise.
        for (kind, limit) in [
            (0, MAX_SEANCE_SLOTS),
            (1, MAX_K2000_SLOTS),
            (2, MAX_ES5505_SLOTS),
            (3, MAX_CRT_SLOTS),
            (4, MAX_MEMBRANE_SLOTS),
            (5, MAX_ANS_SLOTS),
            (6, MAX_KB3_SLOTS),
            (7, MAX_SWARM_SLOTS),
            (8, MAX_PICKUP_SLOTS),
            (9, MAX_ESQ1_SLOTS),
            (10, MAX_CZ5000_SLOTS),
            (11, MAX_CHORUS_SLOTS),
            (12, MAX_DISORDER_SLOTS),
            (13, MAX_ION_FILTER_SLOTS),
            (19, 1),
            (18, 1),
            (16, 1), (17, 1),
            (15, MAX_AGGREGATE_SLOTS),
            (14, MAX_CODA_VOWEL_SLOTS),
            (20, MAX_PLUGIN_SLOTS),
        ] {
            let count = self.nodes[..n]
                .iter()
                .filter(|node| match kind {
                    0 => matches!(node.module, PatchModule::Seance { .. }),
                    1 => matches!(node.module, PatchModule::K2000Vast { .. }),
                    2 => matches!(node.module, PatchModule::Es5505Chip { .. }),
                    3 => matches!(node.module, PatchModule::CrtSpeaker { .. }),
                    4 => matches!(node.module, PatchModule::BesselMembrane { .. }),
                    5 => matches!(node.module, PatchModule::MurzinAns { .. }),
                    6 => matches!(node.module, PatchModule::K2600Kb3 { .. }),
                    7 => matches!(node.module, PatchModule::AquiferSwarm { .. }),
                    8 => matches!(node.module, PatchModule::PickupLooper { .. }),
                    9 => matches!(node.module, PatchModule::Esq1Voice { .. }),
                    10 => matches!(node.module, PatchModule::Cz5000 { .. }),
                    11 => matches!(node.module, PatchModule::Mn3209Chorus { .. }),
                    12 => matches!(node.module, PatchModule::DisorderResonator { .. }),
                    13 => matches!(node.module, PatchModule::IonFilter { .. }),
                    19 => matches!(node.module, PatchModule::Kinetic { .. }),
                    20 => matches!(node.module, PatchModule::Plugin),
                    18 => matches!(node.module, PatchModule::Cathedral { .. }),
                    16 => matches!(node.module, PatchModule::Waveset { .. }),
                    17 => matches!(node.module, PatchModule::Tau { .. }),
                    15 => matches!(node.module, PatchModule::Aggregate { .. }),
                    _ => matches!(node.module, PatchModule::CodaVowel { .. }),
                })
                .count();
            if count > limit {
                return Err(GraphError::ProcessorCapacity);
            }
        }
        Ok(())
    }
    /// Compile deterministically by stable node id, not array placement.
    /// Only latching ByteBus edges and the dedicated cartridge return can break cycles.
    /// A delayed edge always reads the previous frame.
    pub fn compile(&mut self) -> bool {
        self.delayed_cables = [false; MAX_PATCH_CABLES];
        self.exec_order = [0; MAX_PATCH_NODES];
        self.has_combinational_cycle = false;
        self.compile_error = None;
        if let Err(error) = self.validate_structure() {
            self.compile_error = Some(error);
            return false;
        }
        let n = self.node_count as usize;
        let c = self.cable_count as usize;
        let mut reach = [[false; MAX_PATCH_NODES]; MAX_PATCH_NODES];
        let mut edges = [None; MAX_PATCH_CABLES];
        for (ci, edge) in self.cables[..c].iter().enumerate() {
            if let (
                PatchSource::NodeOut { node_id: src, port },
                PatchDest::NodeIn { node_id: dst, .. },
            ) = (edge.source, edge.dest)
            {
                let si = self.node_index(src).unwrap();
                let di = self.node_index(dst).unwrap();
                reach[si][di] = true;
                edges[ci] = Some((si, di, port));
            }
        }
        for k in 0..n {
            for i in 0..n {
                for j in 0..n {
                    let via = reach[i][k] && reach[k][j];
                    reach[i][j] |= via;
                }
            }
        }
        let mut indegree = [0u8; MAX_PATCH_NODES];
        for (ci, e) in edges[..c].iter().enumerate() {
            if let Some((si, di, port)) = *e {
                let cartridge_return = matches!(self.nodes[di].module, PatchModule::Cathedral { .. })
                    && matches!(self.cables[ci].dest, PatchDest::NodeIn { port: 1, .. });
                let delay = reach[di][si] && (cartridge_return || self.is_bus_feedback_port(si, port));
                self.delayed_cables[ci] = delay;
                if !delay {
                    indegree[di] += 1;
                }
            }
        }
        let mut scheduled = [false; MAX_PATCH_NODES];
        for pos in 0..n {
            let Some(next) = (0..n)
                .filter(|&i| !scheduled[i] && indegree[i] == 0)
                .min_by_key(|&i| self.nodes[i].id)
            else {
                self.has_combinational_cycle = true;
                self.compile_error = Some(GraphError::CombinationalCycle);
                self.exec_order = [0; MAX_PATCH_NODES];
                self.delayed_cables = [false; MAX_PATCH_CABLES];
                return false;
            };
            self.exec_order[pos] = next as u8;
            scheduled[next] = true;
            for (ci, e) in edges[..c].iter().enumerate() {
                if let Some((si, di, _)) = *e {
                    if si == next && !self.delayed_cables[ci] {
                        indegree[di] -= 1;
                    }
                }
            }
        }
        true
    }

    fn is_bus_feedback_port(&self, node_idx: usize, port: u8) -> bool {
        let m = &self.nodes[node_idx].module;
        if !m.is_latching_bus_sender() {
            return false;
        }
        m.output_ports()
            .get(usize::from(port))
            .is_some_and(|&(_, kind)| kind == SignalKind::ByteBus)
    }
}

/// Actual energy at each site, addressed by the persistent node identity.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisorderSnapshot {
    pub node_id: u16,
    pub energy: [f32; 32],
}

/// Live UI telemetry snapshot of the patchbay (`Copy` & small so it rides `AudioTelemetry` lock-free).
#[derive(Clone, Copy, Debug)]
pub struct PatchTelemetry {
    /// Sample rate used by the patch runtime; zero until an audio host is known.
    pub sample_rate_hz: f32,
    pub active_nodes: u8,
    pub runtime_error: Option<RuntimeError>,
    pub node_bus_words: [Option<u8>; MAX_PATCH_NODES],
    pub node_rms_peak: [f32; MAX_PATCH_NODES],
    pub otis_capture_recording: bool,
    pub otis_capture_slot: u8,
    pub otis_capture_progress: f32,
    /// Live 3D particle & probe coordinates from the active `AquiferSwarm` node, if any.
    pub swarm_snapshot: Option<SwarmSnapshot>,
    /// Filled by `PatchState::telemetry_snapshot`, only when telemetry is requested.
    pub aggregate_levels: [Option<(u16, [f32; 32])>; MAX_AGGREGATE_SLOTS],
    pub disorder_snapshots: [Option<DisorderSnapshot>; MAX_DISORDER_SLOTS],
}

impl Default for PatchTelemetry {
    fn default() -> Self {
        Self {
            sample_rate_hz: 0.0,
            active_nodes: 0,
            runtime_error: None,
            node_bus_words: [None; MAX_PATCH_NODES],
            node_rms_peak: [0.0_f32; MAX_PATCH_NODES],
            otis_capture_recording: false,
            otis_capture_slot: 0,
            otis_capture_progress: 0.0_f32,
            swarm_snapshot: None,
            aggregate_levels: [None; MAX_AGGREGATE_SLOTS],
            disorder_snapshots: [None; MAX_DISORDER_SLOTS],
        }
    }
}

/// Convenience preset graphs demonstrating the newly integrated Rust ecosystem!
impl PatchGraph {
    pub fn preset_cathedral() -> Self {
        let mut g = Self::preset_aggregate();
        g.nodes[0].module = PatchModule::Cathedral { params: Default::default() };
        g.compile();
        g
    }

    /// The send is wet only. A single compiled sample delay closes the return.
    pub fn preset_cathedral_waveset() -> Self {
        let mut g = Self::preset_cathedral();
        if let PatchModule::Cathedral { params } = &mut g.nodes[0].module {
            params.feedback = 0.35;
        }
        g.nodes[1] = PatchNodeDef {
            id: 2, pos: [560.0, 150.0], bypassed: false,
            run_mode: leviathan_core::control::RunMode::Free,
            module: PatchModule::Waveset { params: crate::waveset::Params {
                reverse: true, depth: 3.0, ..Default::default()
            }},
        };
        g.node_count = 2;
        g.cables[2] = PatchCable {
            source: PatchSource::NodeOut { node_id: 1, port: 1 },
            dest: PatchDest::NodeIn { node_id: 2, port: 0 },
        };
        g.cables[3] = PatchCable {
            source: PatchSource::NodeOut { node_id: 2, port: 0 },
            dest: PatchDest::NodeIn { node_id: 1, port: 1 },
        };
        g.cable_count = 4;
        g.compile();
        g
    }

    /// Two-input transformation with lane 1 as clock/source and lane 2 as donor.
    pub fn preset_waveset() -> Self {
        let mut g = Self::preset_aggregate();
        g.nodes[0].module = PatchModule::Waveset { params: Default::default() };
        g.cables[2] = PatchCable {
            source: PatchSource::LaneAudio(1), dest: PatchDest::NodeIn { node_id: 1, port: 1 },
        };
        g.cable_count = 3;
        g.compile();
        g
    }

    pub fn preset_tau() -> Self {
        let mut g = Self::preset_waveset();
        g.nodes[0].module = PatchModule::Tau { params: Default::default() };
        g.compile();
        g
    }

    /// Transform lane 1 in place, using the same audio for an unpatched material input.
    pub fn preset_aggregate() -> Self {
        let mut graph = Self::default();
        graph.nodes[0] = PatchNodeDef {
            id: 1, pos: [280.0, 150.0], bypassed: false,
            run_mode: leviathan_core::control::RunMode::Free,
            module: PatchModule::Aggregate { params: Default::default() },
        };
        graph.node_count = 1;
        graph.cables[0] = PatchCable {
            source: PatchSource::LaneAudio(0), dest: PatchDest::NodeIn { node_id: 1, port: 0 },
        };
        graph.cables[1] = PatchCable {
            source: PatchSource::NodeOut { node_id: 1, port: 0 }, dest: PatchDest::LaneAudioReturn(0),
        };
        graph.cable_count = 2;
        graph.lane_return_modes[0] = LaneReturnMode::Replace;
        graph.compile();
        graph
    }

    /// Play the 8x slowed sperm whale 1+1+3 diphthong coda from tracker lane 1 and return on lane 4.
    pub fn preset_coda_vowel() -> Self {
        let mut graph = Self::default();
        graph.nodes[0] = PatchNodeDef {
            id: 1,
            pos: [280.0, 150.0],
            bypassed: false,
            run_mode: leviathan_core::control::RunMode::Composition,
            module: PatchModule::CodaVowel { params: CodaVowelParams::default() },
        };
        graph.node_count = 1;
        for (index, (source, port)) in [
            (PatchSource::LanePitch(0), 0),
            (PatchSource::LaneGate(0), 1),
            (PatchSource::LaneVel(0), 3),
        ].into_iter().enumerate() {
            graph.cables[index] = PatchCable { source, dest: PatchDest::NodeIn { node_id: 1, port } };
        }
        graph.cables[3] = PatchCable {
            source: PatchSource::NodeOut { node_id: 1, port: 0 },
            dest: PatchDest::LaneAudioReturn(3),
        };
        graph.cable_count = 4;
        graph.lane_return_modes[3] = LaneReturnMode::Replace;
        graph.compile();
        graph
    }

    /// Play the disordered network from tracker lane 1 and return it on lane 4.
    /// The return replaces the destination's oscillator and retains its mixer path.
    pub fn preset_disorder_resonator() -> Self {
        let mut graph = Self::default();
        graph.nodes[0] = PatchNodeDef {
            id: 1,
            pos: [280.0, 150.0],
            bypassed: false,
            run_mode: leviathan_core::control::RunMode::Composition,
            module: PatchModule::DisorderResonator { base_hz: 261.625_58, params: DisorderParams::default() },
        };
        graph.node_count = 1;
        for (index, (source, port)) in [
            (PatchSource::LanePitch(0), 0),
            (PatchSource::LaneGate(0), 1),
            (PatchSource::LaneVel(0), 3),
        ].into_iter().enumerate() {
            graph.cables[index] = PatchCable { source, dest: PatchDest::NodeIn { node_id: 1, port } };
        }
        graph.cables[3] = PatchCable {
            source: PatchSource::NodeOut { node_id: 1, port: 0 },
            dest: PatchDest::LaneAudioReturn(3),
        };
        graph.cable_count = 4;
        graph.lane_return_modes[3] = LaneReturnMode::Replace;
        graph.compile();
        graph
    }

    /// Preset 1: `OTIS × Séance` Spectral ByteBus Feedback (`Lane 5 -> Seance(Scramble + Bridge) -> Register -> Lookup(Walsh) -> Bridge Mask + Lane 5 ByteBus`).
    pub fn preset_seance_spectral_feedback() -> Self {
        let mut g = Self::default();
        g.nodes[0] = PatchNodeDef {
            id: 1,
            pos: [260.0, 90.0],
            bypassed: false,
            run_mode: leviathan_core::control::RunMode::Free,
            module: PatchModule::Seance {
                size: FftSize::S2048,
                seed: 42,
                mix: 0.85,
                release_ms: crate::patchbay::SEANCE_RELEASE_MS,
                slots: [
                    SeanceSlotConfig::Scramble {
                        range_semitones: 3.0,
                        hold_frames: 8,
                        phase_diffuse: 0.15,
                    },
                    SeanceSlotConfig::Bridge {
                        thresh_dbfs: -38.0,
                        hyst_db: 6.0,
                        slew_ms: 20.0,
                    },
                    SeanceSlotConfig::Wipe {
                        wipe: 0.0,
                        soft: 0.25,
                    },
                    SeanceSlotConfig::Off,
                ],
            },
        };
        g.nodes[1] = PatchNodeDef {
            id: 2,
            pos: [530.0, 110.0],
            bypassed: false,
            run_mode: leviathan_core::control::RunMode::Free,
            module: PatchModule::BbRegister {
                seed: 0x0f,
                source: ClockSource::Internal,
                rate_hz: 4.0,
            },
        };
        g.nodes[2] = PatchNodeDef {
            id: 3,
            pos: [770.0, 110.0],
            bypassed: false,
            run_mode: leviathan_core::control::RunMode::Free,
            module: PatchModule::BbLookup {
                family: LookupFamily::Walsh,
                shape: 12.0,
                phase: 0.0,
                seed: 0x5a,
                jump_bit: 0,
            },
        };
        g.node_count = 3;
        g.cables[0] = PatchCable {
            source: PatchSource::LaneAudio(4),
            dest: PatchDest::NodeIn {
                node_id: 1,
                port: 0,
            },
        };
        g.cables[1] = PatchCable {
            source: PatchSource::NodeOut {
                node_id: 1,
                port: 1,
            },
            dest: PatchDest::NodeIn {
                node_id: 2,
                port: 0,
            },
        };
        g.cables[2] = PatchCable {
            source: PatchSource::NodeOut {
                node_id: 2,
                port: 0,
            },
            dest: PatchDest::NodeIn {
                node_id: 3,
                port: 0,
            },
        };
        g.cables[3] = PatchCable {
            source: PatchSource::NodeOut {
                node_id: 3,
                port: 0,
            },
            dest: PatchDest::NodeIn {
                node_id: 1,
                port: 3,
            },
        };
        g.cables[4] = PatchCable {
            source: PatchSource::NodeOut {
                node_id: 3,
                port: 0,
            },
            dest: PatchDest::LaneByteBus(4),
        };
        g.cables[5] = PatchCable {
            source: PatchSource::NodeOut {
                node_id: 1,
                port: 0,
            },
            dest: PatchDest::LaneAudioReturn(4),
        };
        g.cable_count = 6;
        g.compile();
        g
    }

    pub fn preset_kinetic() -> Self {
        let mut g = Self::preset_double_helix();
        g.nodes[0].module = PatchModule::Kinetic { params: Default::default() };
        g.compile();
        g
    }

    pub fn preset_double_helix() -> Self {
        let mut g = Self::default();
        g.nodes[0] = PatchNodeDef {
            id: 1, pos: [220., 110.], bypassed: false,
            run_mode: leviathan_core::control::RunMode::Composition,
            module: PatchModule::DoubleHelix { params: Default::default() },
        };
        g.node_count = 1;
        g.cables[0] = PatchCable {
            source: PatchSource::NodeOut { node_id: 1, port: 0 },
            dest: PatchDest::MasterAuxReturn,
        };
        g.cable_count = 1;
        g.compile();
        g
    }

    /// The transport drives Namagiri. Every wrap casts a fresh pair.
    pub fn preset_yarrow_kamea() -> Self {
        let mut g = Self::default();
        g.nodes[0] = PatchNodeDef {
            id: 1,
            pos: [190., 100.],
            bypassed: false,
            run_mode: leviathan_core::control::RunMode::Composition,
            module: PatchModule::BbNamagiri {
                params: NamagiriParams {
                    radius: 0.92,
                    angle_turns: 0.37,
                    depth: 16,
                    root_midi: 34,
                    span_semi: 20,
                    ..NamagiriParams::default()
                },
                source: ClockSource::ClockJack,
                rate_hz: 8.,
            },
        };
        g.nodes[1] = PatchNodeDef {
            id: 2,
            pos: [530., 100.],
            ..g.nodes[0]
        };
        g.nodes[1].module = PatchModule::BbYarrow {
            seed: 42,
            mode: 0,
            coins: false,
        };
        g.nodes[2] = PatchNodeDef {
            id: 3,
            pos: [880., 100.],
            module: PatchModule::BbKamea {
                order: 4,
                scan: 0.,
                columns: false,
                offset: 0.,
                morph: 0.,
                gain: 0.5,
            },
            ..g.nodes[1]
        };
        g.node_count = 3;
        let link = |node_id, port| PatchSource::NodeOut { node_id, port };
        let input = |node_id, port| PatchDest::NodeIn { node_id, port };
        for (i, (source, dest)) in [
            (PatchSource::TransportClock, input(1, 0)),
            (PatchSource::TransportReset, input(1, 1)),
            (link(1, 8), input(2, 0)),
            (PatchSource::TransportReset, input(2, 1)),
            (link(2, 0), input(3, 0)),
            (link(2, 1), input(3, 1)),
            (link(1, 0), input(3, 2)),
            (link(1, 6), input(3, 3)),
            (link(3, 0), PatchDest::MasterAuxReturn),
        ]
        .into_iter()
        .enumerate()
        {
            g.cables[i] = PatchCable { source, dest };
        }
        g.cable_count = 9;
        g.compile();
        g
    }

    /// Namagiri writes a byte on each clock and the parametron ring votes on it.
    pub fn preset_parametron() -> Self {
        let mut g = Self::preset_yarrow_kamea();
        g.cables = Self::default().cables;
        g.nodes[1].module = PatchModule::Parametron { params: crate::parametron::Params {
            base_hz: 55.0, drive: 0.9, ring: 60.0, vote: 0.6, ..Default::default()
        } };
        g.nodes[2] = Self::default().nodes[2];
        g.node_count = 2;
        let input = |node_id, port| PatchDest::NodeIn { node_id, port };
        for (cable, (source, dest)) in g.cables.iter_mut().zip([
            (PatchSource::TransportClock, input(1, 0)),
            (PatchSource::TransportReset, input(1, 1)),
            (PatchSource::NodeOut { node_id: 1, port: 9 }, input(2, 5)),
            (PatchSource::NodeOut { node_id: 2, port: 0 }, PatchDest::MasterAuxReturn),
        ]) {
            *cable = PatchCable { source, dest };
        }
        g.cable_count = 4;
        g.compile();
        g
    }

    /// Lane 1's gates cast the chart and lane 2's spoil it. Each line taps a membrane and a
    /// slightly disordered body. A parametron ring votes on the figure at the judge's root.
    pub fn preset_shield() -> Self {
        let mut g = Self::default();
        let node = |id, x, y, module| PatchNodeDef {
            id, pos: [x, y], bypassed: false,
            run_mode: leviathan_core::control::RunMode::Composition, module,
        };
        g.nodes[0] = node(1, 190., 100., PatchModule::BbShield { root: 45, flaw: 5 });
        g.nodes[1] = node(2, 520., 60., PatchModule::DisorderResonator {
            base_hz: 523.251, params: crate::disorder_resonator::DisorderParams {
                decay_s: 1.3, disorder: 0.05, coupling: 0.15, pickup_spread: 0.35, strike_level: 0.8,
                ..Default::default()
            },
        });
        g.nodes[2] = node(3, 520., 330., PatchModule::Parametron { params: crate::parametron::Params {
            base_hz: 130.813, drive: 0.85, ring: 90., vote: 0.45, bite: 0.45, tilt: 0.55, gain: 0.55,
            ..Default::default()
        } });
        g.nodes[3] = node(4, 830., 60., PatchModule::Delay { params: crate::patch_delay::DelayParams {
            beats: 0.75, feedback: 0.42, tone: 0.45, low_cut_hz: 180., mix: 0.32, ping_pong: true,
            ..Default::default()
        } });
        g.nodes[4] = node(5, 1100., 200., PatchModule::Mixer { levels: [1., 0.42, 0.36, 0.], pans: [0., 0., -0.2, 0.] });
        g.nodes[5] = node(6, 830., 330., PatchModule::BesselMembrane {
            base_hz: 523.251, params: crate::bessel_membrane::MembraneParams {
                air_cavity: 0.12, beater_hardness: 0.85, decay: 0.16, rim_asymmetry: 0.2,
                shell_depth: 0.3, shell_mix: 0.35, shell_reflect: -0.5, snare_wire: 0.12,
                strike_azimuth: 0.18, strike_radius: 0.42, sympathetic_gain: 0.2, tension_glide: 0.08,
            },
        });
        g.node_count = 6;
        let input = |node_id, port| PatchDest::NodeIn { node_id, port };
        let shield = |port| PatchSource::NodeOut { node_id: 1, port };
        let cables = [
            (PatchSource::LaneGate(0), input(1, 2)),
            (PatchSource::TransportClock, input(1, 3)),
            (PatchSource::LaneGate(1), input(1, 5)),
            (PatchSource::TransportReset, input(1, 6)),
            (shield(1), input(2, 0)),
            (shield(0), input(2, 1)),
            (shield(0), input(6, 1)),
            (shield(1), input(6, 2)),
            (PatchSource::NodeOut { node_id: 6, port: 0 }, input(5, 2)),
            (shield(2), input(3, 2)),
            (shield(3), input(3, 5)),
            (PatchSource::NodeOut { node_id: 2, port: 0 }, input(4, 0)),
            (PatchSource::NodeOut { node_id: 4, port: 0 }, input(5, 0)),
            (PatchSource::NodeOut { node_id: 3, port: 0 }, input(5, 1)),
            (PatchSource::NodeOut { node_id: 5, port: 0 }, PatchDest::MasterAuxReturn),
        ];
        for (cable, (source, dest)) in g.cables.iter_mut().zip(cables) {
            *cable = PatchCable { source, dest };
        }
        g.cable_count = cables.len() as u8;
        g.compile();
        g
    }

    pub fn preset_sigil() -> Self {
        let mut g = Self::preset_watchtower();
        g.nodes[3].module = PatchModule::BbSigil { path: 0, reverse: false };
        g.compile();
        g
    }

    pub fn preset_watchtower() -> Self {
        let mut g = Self::preset_dream();
        g.nodes[3].module = PatchModule::BbWatchtower { table: 0, offset: 0 };
        if let PatchModule::BbNamagiri { params, .. } = &mut g.nodes[0].module {
            params.radius = 0.964;
            params.angle_turns = 0.377;
            params.root_midi = 45;
            params.span_semi = 24;
            params.thresh = 0.;
        }
        for (i, port) in [(9,1), (10,2), (11,3)] {
            g.cables[i].dest = PatchDest::NodeIn { node_id: 4, port };
        }
        g.cables[12] = PatchCable {
            source: PatchSource::NodeOut { node_id: 1, port: 9 },
            dest: PatchDest::NodeIn { node_id: 4, port: 0 },
        };
        g.cable_count = 13;
        g.compile();
        g
    }

    pub fn preset_dream() -> Self {
        let mut g = Self::preset_yarrow_kamea();
        g.nodes[3] = PatchNodeDef {
            id: 4, pos: [530., 530.], module: PatchModule::BbDream { auto: true },
            ..g.nodes[0]
        };
        g.node_count = 4;
        let input = |node_id, port| PatchDest::NodeIn { node_id, port };
        g.cables[6].source = PatchSource::NodeOut { node_id: 4, port: 0 };
        g.cables[9] = PatchCable { source: PatchSource::NodeOut { node_id: 1, port: 0 }, dest: input(4, 0) };
        g.cables[10] = PatchCable { source: PatchSource::TransportClock, dest: input(4, 1) };
        g.cables[11] = PatchCable { source: PatchSource::TransportReset, dest: input(4, 4) };
        g.cable_count = 12;
        g.compile();
        g
    }

    /// Preset 2: `Namagiri → K2000 V.A.S.T.` Rogers–Ramanujan Convergent Phrase into Master Aux.
    pub fn preset_namagiri_k2000_phrase() -> Self {
        let mut g = Self::default();
        g.nodes[0] = PatchNodeDef {
            id: 1,
            pos: [250.0, 100.0],
            bypassed: false,
            run_mode: leviathan_core::control::RunMode::Free,
            module: PatchModule::BbNamagiri {
                params: NamagiriParams {
                    radius: 0.84,
                    angle_turns: 0.37,
                    depth: 12,
                    root_midi: 48,
                    span_semi: 24,
                    thresh: 0.05,
                    settle_v: 0.12,
                },
                source: ClockSource::Auto,
                rate_hz: 6.0,
            },
        };
        g.nodes[1] = PatchNodeDef {
            id: 2,
            pos: [560.0, 100.0],
            bypassed: false,
            run_mode: leviathan_core::control::RunMode::Free,
            module: PatchModule::K2000Vast {
                preset: K2000Preset::HybridOrbitPad,
                mono: false,
                portamento_keys_s: 40.0,
                gain: 0.85,
            },
        };
        g.node_count = 2;
        g.cables[0] = PatchCable {
            source: PatchSource::TransportClock,
            dest: PatchDest::NodeIn {
                node_id: 1,
                port: 0,
            },
        };
        g.cables[1] = PatchCable {
            source: PatchSource::TransportReset,
            dest: PatchDest::NodeIn {
                node_id: 1,
                port: 1,
            },
        };
        g.cables[2] = PatchCable {
            source: PatchSource::NodeOut {
                node_id: 1,
                port: 0,
            },
            dest: PatchDest::NodeIn {
                node_id: 2,
                port: 0,
            },
        };
        g.cables[3] = PatchCable {
            source: PatchSource::NodeOut {
                node_id: 1,
                port: 1,
            },
            dest: PatchDest::NodeIn {
                node_id: 2,
                port: 1,
            },
        };
        g.cables[4] = PatchCable {
            source: PatchSource::NodeOut {
                node_id: 1,
                port: 2,
            },
            dest: PatchDest::NodeIn {
                node_id: 2,
                port: 2,
            },
        };
        g.cables[5] = PatchCable {
            source: PatchSource::NodeOut {
                node_id: 1,
                port: 9,
            },
            dest: PatchDest::NodeIn {
                node_id: 2,
                port: 5,
            },
        };
        g.cables[6] = PatchCable {
            source: PatchSource::NodeOut {
                node_id: 2,
                port: 0,
            },
            dest: PatchDest::MasterAuxReturn,
        };
        g.cable_count = 7;
        g.compile();
        g
    }

    /// Preset 3: `1996 Bedroom Genesis` (`Lane 2 FM -> Genesis PCM DAC -> Model 1 VA2 Board -> 13" Bedroom CRT -> Lane 2 Return`).
    pub fn preset_genesis_1996_crt() -> Self {
        let mut g = Self::default();
        g.nodes[0] = PatchNodeDef {
            id: 1,
            pos: [240.0, 120.0],
            bypassed: false,
            run_mode: leviathan_core::control::RunMode::Free,
            module: PatchModule::GenesisPcmDac {
                mode: PcmMode::Ladder9,
            },
        };
        g.nodes[1] = PatchNodeDef {
            id: 2,
            pos: [500.0, 120.0],
            bypassed: false,
            run_mode: leviathan_core::control::RunMode::Free,
            module: PatchModule::GenesisBoard {
                model: BoardModel::Model1Va2,
            },
        };
        g.nodes[2] = PatchNodeDef {
            id: 3,
            pos: [760.0, 120.0],
            bypassed: false,
            run_mode: leviathan_core::control::RunMode::Free,
            module: PatchModule::CrtSpeaker {
                model: CrtModel::Bedroom13Inch,
            },
        };
        g.node_count = 3;
        g.cables[0] = PatchCable {
            source: PatchSource::LaneAudio(1),
            dest: PatchDest::NodeIn {
                node_id: 1,
                port: 0,
            },
        };
        g.cables[1] = PatchCable {
            source: PatchSource::NodeOut {
                node_id: 1,
                port: 0,
            },
            dest: PatchDest::NodeIn {
                node_id: 2,
                port: 0,
            },
        };
        g.cables[2] = PatchCable {
            source: PatchSource::NodeOut {
                node_id: 2,
                port: 0,
            },
            dest: PatchDest::NodeIn {
                node_id: 3,
                port: 0,
            },
        };
        g.cables[3] = PatchCable {
            source: PatchSource::NodeOut {
                node_id: 3,
                port: 0,
            },
            dest: PatchDest::LaneAudioReturn(1),
        };
        g.cable_count = 4;
        g.compile();
        g
    }

    /// Preset 5: `Beater -> Bessel Sympathetic Drum Rig`
    pub fn preset_beater_bessel_sympathetic_rig() -> Self {
        let mut g = Self::default();
        g.aux_gain = 0.92;
        g.nodes[0] = PatchNodeDef {
            id: 1,
            pos: [220.0, 90.0],
            bypassed: false,
            run_mode: leviathan_core::control::RunMode::Free,
            module: PatchModule::BeaterImpulse {
                base_hz: 132.0,
                params: BeaterPreset::XorGlitchTick.params(),
            },
        };
        g.nodes[1] = PatchNodeDef {
            id: 2,
            pos: [220.0, 310.0],
            bypassed: false,
            run_mode: leviathan_core::control::RunMode::Free,
            module: PatchModule::BbNamagiri {
                params: NamagiriParams {
                    radius: 0.72,
                    angle_turns: 0.19,
                    depth: 10,
                    ..NamagiriParams::default()
                },
                source: ClockSource::Auto,
                rate_hz: 8.0,
            },
        };
        g.nodes[2] = PatchNodeDef {
            id: 3,
            pos: [540.0, 160.0],
            bypassed: false,
            run_mode: leviathan_core::control::RunMode::Free,
            module: PatchModule::BesselMembrane {
                base_hz: 98.0,
                params: MembranePreset::SympatheticResonator.params(),
            },
        };
        g.node_count = 3;
        g.cables[0] = PatchCable { source: PatchSource::LaneGate(0), dest: PatchDest::NodeIn { node_id: 1, port: 0 } };
        g.cables[1] = PatchCable { source: PatchSource::TrackerByteBus, dest: PatchDest::NodeIn { node_id: 1, port: 4 } };
        g.cables[2] = PatchCable { source: PatchSource::TransportClock, dest: PatchDest::NodeIn { node_id: 2, port: 0 } };
        g.cables[3] = PatchCable { source: PatchSource::NodeOut { node_id: 1, port: 1 }, dest: PatchDest::NodeIn { node_id: 3, port: 0 } };
        g.cables[4] = PatchCable { source: PatchSource::LaneGate(5), dest: PatchDest::NodeIn { node_id: 3, port: 1 } };
        g.cables[5] = PatchCable { source: PatchSource::NodeOut { node_id: 2, port: 0 }, dest: PatchDest::NodeIn { node_id: 3, port: 3 } };
        g.cables[6] = PatchCable { source: PatchSource::NodeOut { node_id: 3, port: 0 }, dest: PatchDest::MasterAuxReturn };
        g.cable_count = 7;
        g.compile();
        g
    }

    /// Preset 6: `Chladni A/V Optical Feedback Loop` (`DualAvOsc -> ByteBus Reg -> Séance STFT Mask + Aux`).
    pub fn preset_chladni_av_optical_loop() -> Self {
        let mut g = Self::default();
        g.aux_gain = 0.85;
        g.nodes[0] = PatchNodeDef {
            id: 1,
            pos: [220.0, 90.0],
            bypassed: false,
            run_mode: leviathan_core::control::RunMode::Free,
            module: PatchModule::DualAvOsc {
                params: DualAvOscPreset::ChladniSandLoop.params(),
            },
        };
        g.nodes[1] = PatchNodeDef {
            id: 2,
            pos: [520.0, 270.0],
            bypassed: false,
            run_mode: leviathan_core::control::RunMode::Free,
            module: PatchModule::BbRegister {
                seed: 0x5A,
                source: ClockSource::Auto,
                rate_hz: 8.0,
            },
        };
        g.nodes[2] = PatchNodeDef {
            id: 3,
            pos: [520.0, 70.0],
            bypassed: false,
            run_mode: leviathan_core::control::RunMode::Free,
            module: PatchModule::Seance {
                size: FftSize::S1024,
                seed: 73,
                mix: 0.65,
                release_ms: crate::patchbay::SEANCE_RELEASE_MS,
                slots: [
                    SeanceSlotConfig::Scramble {
                        range_semitones: 2.0,
                        hold_frames: 6,
                        phase_diffuse: 0.22,
                    },
                    SeanceSlotConfig::Bridge {
                        thresh_dbfs: -36.0,
                        hyst_db: 5.0,
                        slew_ms: 18.0,
                    },
                    SeanceSlotConfig::Off,
                    SeanceSlotConfig::Off,
                ],
            },
        };
        g.node_count = 3;
        g.cables[0] = PatchCable {
            source: PatchSource::LaneAudio(0),
            dest: PatchDest::NodeIn { node_id: 1, port: 0 },
        };
        g.cables[1] = PatchCable {
            source: PatchSource::LanePitch(1),
            dest: PatchDest::NodeIn { node_id: 1, port: 1 },
        };
        g.cables[2] = PatchCable {
            source: PatchSource::LanePitch(2),
            dest: PatchDest::NodeIn { node_id: 1, port: 2 },
        };
        g.cables[3] = PatchCable {
            source: PatchSource::TrackerByteBus,
            dest: PatchDest::NodeIn { node_id: 1, port: 5 },
        };
        g.cables[4] = PatchCable {
            source: PatchSource::NodeOut { node_id: 1, port: 4 },
            dest: PatchDest::NodeIn { node_id: 2, port: 0 },
        };
        g.cables[5] = PatchCable {
            source: PatchSource::TransportClock,
            dest: PatchDest::NodeIn { node_id: 2, port: 1 },
        };
        g.cables[6] = PatchCable {
            source: PatchSource::NodeOut { node_id: 1, port: 0 },
            dest: PatchDest::NodeIn { node_id: 3, port: 0 },
        };
        g.cables[7] = PatchCable {
            source: PatchSource::NodeOut { node_id: 2, port: 0 },
            dest: PatchDest::NodeIn { node_id: 3, port: 3 },
        };
        g.cables[8] = PatchCable {
            source: PatchSource::NodeOut { node_id: 3, port: 0 },
            dest: PatchDest::MasterAuxReturn,
        };
        g.cables[9] = PatchCable {
            source: PatchSource::NodeOut { node_id: 2, port: 0 },
            dest: PatchDest::LaneByteBus(1),
        };
        g.cable_count = 10;
        g.compile();
        g
    }

    /// Preset 7: `Coil ANS Photosynth × Chladni Loop` (`AVOSC Optic Byte <-> ANS Spec Byte + ANS L/R -> Master Aux`).
    pub fn preset_ans_chladni_optical_loop() -> Self {
        let mut g = Self::default();
        g.aux_gain = 0.88;
        g.nodes[0] = PatchNodeDef {
            id: 1,
            pos: [220.0, 90.0],
            bypassed: false,
            run_mode: leviathan_core::control::RunMode::Free,
            module: PatchModule::DualAvOsc {
                params: DualAvOscPreset::PolarCymatics.params(),
            },
        };
        g.nodes[1] = PatchNodeDef {
            id: 2,
            pos: [530.0, 90.0],
            bypassed: false,
            run_mode: leviathan_core::control::RunMode::Free,
            module: PatchModule::MurzinAns {
                params: AnsPreset::CoilAnsDrone.params(),
            },
        };
        g.node_count = 2;
        // Lane 1 excites Chladni plate; Lane 3 pitches ANS optical wheel
        g.cables[0] = PatchCable {
            source: PatchSource::LaneAudio(0),
            dest: PatchDest::NodeIn { node_id: 1, port: 0 },
        };
        g.cables[1] = PatchCable {
            source: PatchSource::LanePitch(2),
            dest: PatchDest::NodeIn { node_id: 2, port: 1 },
        };
        // Bidirectional optical ByteBus loop: AVOSC Optic Byte -> ANS Field Bus & ANS Spec Byte -> AVOSC Field Bus
        g.cables[2] = PatchCable {
            source: PatchSource::NodeOut { node_id: 1, port: 4 },
            dest: PatchDest::NodeIn { node_id: 2, port: 5 },
        };
        g.cables[3] = PatchCable {
            source: PatchSource::NodeOut { node_id: 2, port: 3 },
            dest: PatchDest::NodeIn { node_id: 1, port: 5 },
        };
        // AVOSC Nodal CV modulates ANS photocell slew; AVOSC Osc A gently shutters ANS lamp
        g.cables[4] = PatchCable {
            source: PatchSource::NodeOut { node_id: 1, port: 3 },
            dest: PatchDest::NodeIn { node_id: 2, port: 4 },
        };
        g.cables[5] = PatchCable {
            source: PatchSource::NodeOut { node_id: 1, port: 1 },
            dest: PatchDest::NodeIn { node_id: 2, port: 0 },
        };
        // ANS stereo dual-slit output -> Master Aux, Spec Byte -> Lane 2 ByteBus
        g.cables[6] = PatchCable {
            source: PatchSource::NodeOut { node_id: 2, port: 0 },
            dest: PatchDest::MasterAuxReturn,
        };
        g.cables[7] = PatchCable {
            source: PatchSource::NodeOut { node_id: 2, port: 3 },
            dest: PatchDest::LaneByteBus(1),
        };
        g.cable_count = 8;
        g.compile();
        g
    }

    /// Preset 8: `Twin Tonewheels: K2600 KB3 × Murzin ANS` (electromagnetic + optical tonewheels + Chladni loop).
    pub fn preset_twin_tonewheels_kb3_ans() -> Self {
        let mut g = Self::default();
        g.aux_gain = 0.90;
        g.nodes[0] = PatchNodeDef {
            id: 1,
            pos: [215.0, 60.0],
            bypassed: false,
            run_mode: leviathan_core::control::RunMode::Free,
            module: PatchModule::K2600Kb3 {
                drawbars: [8, 0, 8, 6, 0, 4, 0, 5, 7],
                percussion: true,
                percussion_high: true,
                percussion_fast: false,
                keyclick: 44,
                gain: 0.95,
            },
        };
        g.nodes[1] = PatchNodeDef {
            id: 2,
            pos: [520.0, 60.0],
            bypassed: false,
            run_mode: leviathan_core::control::RunMode::Free,
            module: PatchModule::MurzinAns {
                params: AnsPreset::CoilAnsDrone.params(),
            },
        };
        g.nodes[2] = PatchNodeDef {
            id: 3,
            pos: [370.0, 290.0],
            bypassed: false,
            run_mode: leviathan_core::control::RunMode::Free,
            module: PatchModule::DualAvOsc {
                params: DualAvOscPreset::PolarCymatics.params(),
            },
        };
        g.node_count = 3;
        // Lane 2 plays KB3 organ tonewheels; Lane 3 transposes Murzin ANS optical tonewheels
        g.cables[0] = PatchCable {
            source: PatchSource::LanePitch(1),
            dest: PatchDest::NodeIn { node_id: 1, port: 0 },
        };
        g.cables[1] = PatchCable {
            source: PatchSource::LaneGate(1),
            dest: PatchDest::NodeIn { node_id: 1, port: 1 },
        };
        g.cables[2] = PatchCable {
            source: PatchSource::LanePitch(2),
            dest: PatchDest::NodeIn { node_id: 2, port: 1 },
        };
        // KB3 organ tonewheel audio flickers the Murzin ANS optical lamp AND excites the Chladni plate!
        g.cables[3] = PatchCable {
            source: PatchSource::NodeOut { node_id: 1, port: 0 },
            dest: PatchDest::NodeIn { node_id: 2, port: 0 },
        };
        g.cables[4] = PatchCable {
            source: PatchSource::NodeOut { node_id: 1, port: 0 },
            dest: PatchDest::NodeIn { node_id: 3, port: 0 },
        };
        // Bidirectional optical ByteBus: ANS Spec Byte pulls KB3 drawbars & warps Chladni; Chladni Optic Byte shutters ANS!
        g.cables[5] = PatchCable {
            source: PatchSource::NodeOut { node_id: 2, port: 3 },
            dest: PatchDest::NodeIn { node_id: 1, port: 3 },
        };
        g.cables[6] = PatchCable {
            source: PatchSource::NodeOut { node_id: 2, port: 3 },
            dest: PatchDest::NodeIn { node_id: 3, port: 5 },
        };
        g.cables[7] = PatchCable {
            source: PatchSource::NodeOut { node_id: 3, port: 4 },
            dest: PatchDest::NodeIn { node_id: 2, port: 5 },
        };
        // Both electromagnetic KB3 & optical ANS tonewheels sum into Master Aux
        g.cables[8] = PatchCable {
            source: PatchSource::NodeOut { node_id: 1, port: 0 },
            dest: PatchDest::MasterAuxReturn,
        };
        g.cables[9] = PatchCable {
            source: PatchSource::NodeOut { node_id: 2, port: 0 },
            dest: PatchDest::MasterAuxReturn,
        };
        g.cables[10] = PatchCable {
            source: PatchSource::NodeOut { node_id: 2, port: 3 },
            dest: PatchDest::LaneByteBus(1),
        };
        g.cable_count = 11;
        g.compile();
        g
    }

    /// Preset 9: `Deep Listening Aquifer Swarm` (`3D Pulsar Bees in Miyan ki Todi <-> Chladni Optical Loop + Sympathetic Cistern Membrane`).
    pub fn preset_aquifer_pulsar_swarm() -> Self {
        let mut g = Self::default();
        g.aux_gain = 0.90;
        g.nodes[0] = PatchNodeDef {
            id: 1,
            pos: [220.0, 75.0],
            bypassed: false,
            run_mode: leviathan_core::control::RunMode::Free,
            module: PatchModule::AquiferSwarm {
                params: AquiferPreset::DeepListeningHive.params(),
            },
        };
        g.nodes[1] = PatchNodeDef {
            id: 2,
            pos: [540.0, 75.0],
            bypassed: false,
            run_mode: leviathan_core::control::RunMode::Free,
            module: PatchModule::DualAvOsc {
                params: DualAvOscPreset::PolarCymatics.params(),
            },
        };
        g.nodes[2] = PatchNodeDef {
            id: 3,
            pos: [540.0, 300.0],
            bypassed: false,
            run_mode: leviathan_core::control::RunMode::Free,
            module: PatchModule::BesselMembrane {
                base_hz: 65.4064,
                params: MembranePreset::SympatheticResonator.params(),
            },
        };
        g.node_count = 3;
        // Bidirectional 3D Octant Byte <-> Chladni Optic Byte phototaxis loop
        g.cables[0] = PatchCable {
            source: PatchSource::NodeOut { node_id: 1, port: 3 },
            dest: PatchDest::NodeIn { node_id: 2, port: 5 },
        };
        g.cables[1] = PatchCable {
            source: PatchSource::NodeOut { node_id: 2, port: 4 },
            dest: PatchDest::NodeIn { node_id: 1, port: 5 },
        };
        // Chladni Nodal CV gently steers the 3D Swarm Queen locus
        g.cables[2] = PatchCable {
            source: PatchSource::NodeOut { node_id: 2, port: 3 },
            dest: PatchDest::NodeIn { node_id: 1, port: 2 },
        };
        // Dry Binaural Probes excite the Sympathetic Bessel Stone Membrane
        g.cables[3] = PatchCable {
            source: PatchSource::NodeOut { node_id: 1, port: 1 },
            dest: PatchDest::NodeIn { node_id: 3, port: 0 },
        };
        // Aquifer Stereo + Sympathetic Membrane -> Master Aux
        g.cables[4] = PatchCable {
            source: PatchSource::NodeOut { node_id: 1, port: 0 },
            dest: PatchDest::MasterAuxReturn,
        };
        g.cables[5] = PatchCable {
            source: PatchSource::NodeOut { node_id: 3, port: 0 },
            dest: PatchDest::MasterAuxReturn,
        };
        g.cable_count = 6;
        g.compile();
        g
    }

    /// Preset 4: `NLC CMOS Polyrhythm` (`Counter2 N/D -> Lattice 4x4 + Wheel 24-bit -> ParallelSum FIR -> PVX Ext Filter -> Master Aux`).
    pub fn preset_nlc_cmos_polyrhythm() -> Self {
        let mut g = Self::default();
        let steps: [f32; 16] = [
            0.0, 0.25, 0.58, 0.75, 1.0, 0.42, 0.17, 0.83, -0.25, 0.5, 0.92, 0.33, 0.67, -0.17,
            0.08, 1.17,
        ];
        g.nodes[0] = PatchNodeDef {
            id: 1,
            pos: [220.0, 80.0],
            bypassed: false,
            run_mode: leviathan_core::control::RunMode::Free,
            module: PatchModule::BbCounter2 {
                n: 3,
                d: 16,
                seed: 0,
                source: ClockSource::Auto,
                rate_hz: 8.0,
            },
        };
        g.nodes[1] = PatchNodeDef {
            id: 2,
            pos: [450.0, 80.0],
            bypassed: false,
            run_mode: leviathan_core::control::RunMode::Free,
            module: PatchModule::BbLattice {
                steps,
                jump_mode: LatticeJumpMode::Follow,
                dir_h_down: false,
                dir_v_down: false,
                slew_a_s: 0.015,
                slew_b_s: 0.080,
                seed: 0,
                source: ClockSource::Auto,
                rate_hz: 8.0,
            },
        };
        g.nodes[2] = PatchNodeDef {
            id: 3,
            pos: [450.0, 290.0],
            bypassed: false,
            run_mode: leviathan_core::control::RunMode::Free,
            module: PatchModule::BbWheel {
                loop_length: 16,
                offset: 0,
                stride: 3,
                seed: 0xa5,
                source: ClockSource::Auto,
                rate_hz: 12.0,
            },
        };
        g.nodes[3] = PatchNodeDef {
            id: 4,
            pos: [710.0, 170.0],
            bypassed: false,
            run_mode: leviathan_core::control::RunMode::Free,
            module: PatchModule::BbParallelSum {
                mask: 0xb8,
                xnor_sense: true,
                threshold_v: 1.2,
                weights: [1.0, 0.8, -0.6, 0.5, -0.4, 0.7, -0.3, 0.9],
                hot: false,
                seed: 0x00,
                source: ClockSource::EngineRate,
                rate_hz: 440.0,
            },
        };
        g.nodes[4] = PatchNodeDef {
            id: 5,
            pos: [950.0, 140.0],
            bypassed: false,
            run_mode: leviathan_core::control::RunMode::Free,
            module: PatchModule::PvxVoice {
                wave_mix: 0.4,
                cutoff: 0.48,
                resonance: 0.68,
                drive: 0.35,
                bandpass: false,
                decay: 0.42,
            },
        };
        g.node_count = 5;
        g.cables[0] = PatchCable {
            source: PatchSource::TransportClock,
            dest: PatchDest::NodeIn {
                node_id: 1,
                port: 1,
            },
        };
        g.cables[1] = PatchCable {
            source: PatchSource::TransportClock,
            dest: PatchDest::NodeIn {
                node_id: 2,
                port: 0,
            },
        };
        g.cables[2] = PatchCable {
            source: PatchSource::NodeOut {
                node_id: 1,
                port: 1,
            },
            dest: PatchDest::NodeIn {
                node_id: 2,
                port: 2,
            },
        };
        g.cables[3] = PatchCable {
            source: PatchSource::TransportClock,
            dest: PatchDest::NodeIn {
                node_id: 3,
                port: 1,
            },
        };
        g.cables[4] = PatchCable {
            source: PatchSource::NodeOut {
                node_id: 1,
                port: 1,
            },
            dest: PatchDest::NodeIn {
                node_id: 3,
                port: 0,
            },
        };
        g.cables[5] = PatchCable {
            source: PatchSource::NodeOut {
                node_id: 3,
                port: 0,
            },
            dest: PatchDest::NodeIn {
                node_id: 4,
                port: 1,
            },
        };
        g.cables[6] = PatchCable {
            source: PatchSource::NodeOut {
                node_id: 2,
                port: 0,
            },
            dest: PatchDest::NodeIn {
                node_id: 5,
                port: 0,
            },
        };
        g.cables[7] = PatchCable {
            source: PatchSource::NodeOut {
                node_id: 3,
                port: 4,
            },
            dest: PatchDest::NodeIn {
                node_id: 5,
                port: 1,
            },
        };
        g.cables[8] = PatchCable {
            source: PatchSource::NodeOut {
                node_id: 4,
                port: 0,
            },
            dest: PatchDest::NodeIn {
                node_id: 5,
                port: 3,
            },
        };
        g.cables[9] = PatchCable {
            source: PatchSource::NodeOut {
                node_id: 5,
                port: 0,
            },
            dest: PatchDest::MasterAuxReturn,
        };
        g.cable_count = 10;
        g.compile();
        g
    }

    pub const fn dac_cz_syllabic() -> ConverterProfile {
        ConverterProfile::CzProvisional {
            range: CzRange::Syllabic,
            track: 0.25,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disorder_ports_parameters_and_capacity_are_validated_before_installation() {
        let voice = PatchModule::DisorderResonator { base_hz: 261.625_58, params: DisorderParams::default() };
        assert!(voice.valid_parameters());
        assert_eq!(voice.input_ports(), &[
            ("V/Oct", SignalKind::Cv), ("Strike", SignalKind::Gate),
            ("Excite L/R", SignalKind::Audio), ("Strength", SignalKind::Cv),
            ("Coupling CV", SignalKind::Cv), ("Disorder CV", SignalKind::Cv),
            ("Excite position", SignalKind::Cv), ("Pickup position", SignalKind::Cv),
            ("Reset", SignalKind::Gate),
        ]);
        assert_eq!(voice.output_ports(), &[("Audio", SignalKind::Audio), ("Energy", SignalKind::Cv)]);
        let mut graph = PatchGraph::preset_disorder_resonator();
        assert!(graph.compile());
        assert_eq!(graph.nodes[0].run_mode, leviathan_core::control::RunMode::Composition);
        assert_eq!(graph.lane_return_modes[3], LaneReturnMode::Replace);
        graph.cables[1].source = PatchSource::LaneAudio(0);
        assert!(!graph.compile(), "audio cannot replace the typed Strike gate");
        assert_eq!(graph.compile_error, Some(GraphError::SignalType));

        graph = PatchGraph::default();
        for index in 0..=MAX_DISORDER_SLOTS {
            graph.nodes[index].id = index as u16 + 1;
            graph.nodes[index].module = voice;
        }
        graph.node_count = MAX_DISORDER_SLOTS as u8;
        assert!(graph.compile());
        graph.node_count += 1;
        assert!(!graph.compile());
        assert_eq!(graph.compile_error, Some(GraphError::ProcessorCapacity));
        graph.nodes[MAX_DISORDER_SLOTS].bypassed = true;
        assert!(!graph.compile(), "bypassed nodes still reserve a disordered body");
        assert_eq!(graph.compile_error, Some(GraphError::ProcessorCapacity));
        graph.node_count = 1;
        for base_hz in [f32::NAN, f32::INFINITY, 0.0, 2001.0] {
            graph.nodes[0].module = PatchModule::DisorderResonator { base_hz, params: DisorderParams::default() };
            assert!(!graph.compile());
            assert_eq!(graph.compile_error, Some(GraphError::Parameter));
        }
        let params = DisorderParams { decay_s: f32::NAN, ..DisorderParams::default() };
        assert!(!PatchModule::DisorderResonator { base_hz: 220.0, params }.valid_parameters());

        let coda = PatchModule::CodaVowel { params: CodaVowelParams::default() };
        assert!(coda.valid_parameters());
        assert_eq!(coda.input_ports().len(), 9);
        assert_eq!(coda.output_ports().len(), 3);
        let mut coda_graph = PatchGraph::preset_coda_vowel();
        assert!(coda_graph.compile());
        coda_graph = PatchGraph::default();
        for index in 0..=MAX_CODA_VOWEL_SLOTS {
            coda_graph.nodes[index].id = index as u16 + 1;
            coda_graph.nodes[index].module = coda;
        }
        coda_graph.node_count = (MAX_CODA_VOWEL_SLOTS + 1) as u8;
        assert!(!coda_graph.compile());
        assert_eq!(coda_graph.compile_error, Some(GraphError::ProcessorCapacity));
    }

    #[test]
    fn esq1_nodes_validate_registers_ports_and_bounded_pool_capacity() {
        let patch = crate::esq1::Esq1Patch::default();
        let module = |patch, performance| PatchModule::Esq1Voice {
            patch, performance, wave_scan_mode: false, bytebus_modes: false,
        };
        let voice = module(patch, [0.0; 3]);
        assert!(voice.valid_parameters());
        assert_eq!(voice.input_ports(), &[
            ("Ext Audio", SignalKind::Audio), ("Gate", SignalKind::Gate),
            ("V/Oct", SignalKind::Cv), ("Cutoff CV", SignalKind::Cv),
            ("Sync / Wave", SignalKind::Cv), ("ByteBus", SignalKind::ByteBus),
        ]);
        assert_eq!(voice.output_ports(), &[
            ("Stereo", SignalKind::Audio), ("Raw DOC", SignalKind::Audio),
            ("Env2 CV", SignalKind::Cv),
        ]);
        let mut graph = PatchGraph::default();
        for i in 0..=MAX_ESQ1_SLOTS {
            graph.nodes[i].id = 41 + i as u16;
            graph.nodes[i].module = voice;
        }
        graph.node_count = MAX_ESQ1_SLOTS as u8;
        assert!(graph.compile());
        graph.node_count += 1;
        assert!(!graph.compile());
        assert_eq!(graph.compile_error, Some(GraphError::ProcessorCapacity));
        graph.nodes[MAX_ESQ1_SLOTS].bypassed = true;
        assert!(!graph.compile(), "bypassed ESQ-1 nodes still reserve their pool slot");
        assert_eq!(graph.compile_error, Some(GraphError::ProcessorCapacity));
        graph.node_count = 1;
        for performance in [[f32::NAN, 0.0, 0.0], [0.0, -0.1, 0.0], [0.0, 0.0, 1.01]] {
            graph.nodes[0].module = module(patch, performance);
            assert!(!graph.compile());
            assert_eq!(graph.compile_error, Some(GraphError::Parameter));
        }
        let mut invalid = patch;
        invalid.oscs[0].wave = 32;
        graph.nodes[0].module = module(invalid, [0.0; 3]);
        assert!(!graph.compile());
        assert_eq!(graph.compile_error, Some(GraphError::Parameter));
        graph.nodes[0].module = module(patch, [1.0; 3]);
        assert!(graph.compile());
    }

    #[test]
    fn droid_graph_validates_saved_ranges_and_exposes_ten_inputs() {
        let params = crate::droid_graph::Params::default();
        let module = PatchModule::DroidGraph { params };
        assert!(module.valid_parameters());
        assert_eq!(module.input_ports().len(), 10);
        assert_eq!(module.input_ports()[1].1, SignalKind::Gate);
        assert_eq!(module.input_ports()[9].1, SignalKind::Gate);
        assert_eq!(module.output_ports(), &[("Audio", SignalKind::Audio), ("Envelope", SignalKind::Cv)]);
        for invalid in [
            crate::droid_graph::Params { xyzw: [f32::NAN; 4], ..params },
            crate::droid_graph::Params { neural_mix: 1.1, ..params },
            crate::droid_graph::Params { depth: -0.1, ..params },
            crate::droid_graph::Params { attack: 0.0, ..params },
            crate::droid_graph::Params { release: 3.0, ..params },
            crate::droid_graph::Params { level: f32::INFINITY, ..params },
            crate::droid_graph::Params { memory_bank: 8, ..params },
        ] {
            assert!(!PatchModule::DroidGraph { params: invalid }.valid_parameters());
        }
    }
    #[test]
    fn starter_graphs_validate() {
        for mut g in [
            PatchGraph::preset_seance_spectral_feedback(),
            PatchGraph::preset_shield(),
            PatchGraph::preset_sigil(),
            PatchGraph::preset_watchtower(),
            PatchGraph::preset_dream(),
            PatchGraph::preset_yarrow_kamea(),
            PatchGraph::preset_parametron(),
            PatchGraph::preset_namagiri_k2000_phrase(),
            PatchGraph::preset_genesis_1996_crt(),
            PatchGraph::preset_nlc_cmos_polyrhythm(),
        ] {
            assert!(g.compile(), "{:?}", g.compile_error);
        }
    }
    #[test]
    fn feedback_delays_and_order_are_invariant_under_node_permutation() {
        let mut a = PatchGraph::preset_seance_spectral_feedback();
        assert!(a.compile());
        let mut b = a;
        b.nodes.swap(0, 2);
        assert!(b.compile());
        assert_eq!(a.delayed_cables, b.delayed_cables);
        assert!(a.delayed_cables[1] && a.delayed_cables[2]);
        assert!(!a.delayed_cables[3]);
        for i in 0..a.node_count as usize {
            assert_eq!(
                a.nodes[a.exec_order[i] as usize].id,
                b.nodes[b.exec_order[i] as usize].id
            );
        }
    }
    #[test]
    fn malformed_graphs_are_rejected() {
        let original = PatchGraph::preset_genesis_1996_crt();
        let mut g = original;
        g.nodes[1].id = g.nodes[0].id;
        assert!(!g.compile());
        assert_eq!(g.compile_error, Some(GraphError::NodeId));
        let mut g = original;
        g.cables[0].source = PatchSource::LaneAudio(255);
        assert!(!g.compile());
        assert_eq!(g.compile_error, Some(GraphError::Endpoint));
        let mut g = original;
        g.cables[0].source = PatchSource::TrackerByteBus;
        assert!(!g.compile());
        assert_eq!(g.compile_error, Some(GraphError::SignalType));
        let mut g = original;
        g.cables[0].source = PatchSource::NodeOut {
            node_id: 3,
            port: 0,
        };
        assert!(!g.compile());
        assert_eq!(g.compile_error, Some(GraphError::CombinationalCycle));
        let mut g = original;
        g.node_count = 255;
        assert!(!g.compile());
        let mut g = original;
        g.aux_gain = f32::NAN;
        assert!(!g.compile());
    }
    #[test]
    fn heavy_module_limit_and_gate_single_writer() {
        let mut g = PatchGraph::preset_genesis_1996_crt();
        g.nodes[0].module = g.nodes[2].module;
        g.nodes[1].module = g.nodes[2].module;
        assert!(!g.compile());
        assert_eq!(g.compile_error, Some(GraphError::ProcessorCapacity));
        let mut g = PatchGraph::preset_namagiri_k2000_phrase();
        g.cables[g.cable_count as usize] = PatchCable {
            source: PatchSource::TransportRun,
            dest: g.cables[0].dest,
        };
        g.cable_count += 1;
        assert!(!g.compile());
        assert_eq!(g.compile_error, Some(GraphError::MultipleWriters));
    }

    #[test]
    fn percussion_capacity_and_parameters_are_admitted_before_render() {
        let mut graph = PatchGraph::default();
        let membrane = PatchModule::BesselMembrane {
            base_hz: 1800.0,
            params: MembraneParams::default(),
        };
        for i in 0..=MAX_MEMBRANE_SLOTS {
            graph.nodes[i].id = i as u16 + 1;
            graph.nodes[i].module = membrane;
        }
        graph.node_count = MAX_MEMBRANE_SLOTS as u8;
        assert!(graph.compile());
        graph.node_count += 1;
        assert!(!graph.compile());
        assert_eq!(graph.compile_error, Some(GraphError::ProcessorCapacity));
        // Bypass cannot claim a fifth slot and later silently drop its voice.
        graph.nodes[MAX_MEMBRANE_SLOTS].bypassed = true;
        assert!(!graph.compile());
        assert_eq!(graph.compile_error, Some(GraphError::ProcessorCapacity));

        graph.node_count = 1;
        for module in [
            PatchModule::BesselMembrane { base_hz: 22.0, params: MembraneParams::default() },
            membrane,
            PatchModule::BeaterImpulse { base_hz: 24.0, params: BeaterParams::default() },
            PatchModule::BeaterImpulse { base_hz: 3200.0, params: BeaterParams::default() },
        ] {
            graph.nodes[0].module = module;
            assert!(graph.compile());
        }
        for module in [
            PatchModule::BesselMembrane { base_hz: f32::NAN, params: MembraneParams::default() },
            PatchModule::BesselMembrane { base_hz: 110.0, params: MembraneParams {
                sympathetic_gain: f32::INFINITY, ..MembraneParams::default()
            } },
            PatchModule::BeaterImpulse { base_hz: 3200.1, params: BeaterParams::default() },
            PatchModule::BeaterImpulse { base_hz: 132.0, params: BeaterParams {
                feedback: -0.1, ..BeaterParams::default()
            } },
        ] {
            graph.nodes[0].module = module;
            assert!(!graph.compile());
            assert_eq!(graph.compile_error, Some(GraphError::Parameter));
        }
    }

    #[test]
    fn parameter_bounds_and_freeze_capacity_are_validated_before_render() {
        let mut graph = PatchGraph::default();
        graph.node_count = 1;
        graph.nodes[0].id = 1;
        for module in [
            PatchModule::BbLookup {
                family: LookupFamily::Curve,
                shape: f32::MAX,
                phase: 0.0,
                seed: 0,
                jump_bit: 0,
            },
            PatchModule::BbLookup {
                family: LookupFamily::Curve,
                shape: 0.0,
                phase: f32::MIN,
                seed: 0,
                jump_bit: 0,
            },
            PatchModule::BbCounter2 {
                n: 0,
                d: 16,
                seed: 0,
                source: ClockSource::Auto,
                rate_hz: 8.0,
            },
            PatchModule::DacStage {
                profile: ConverterProfile::LinearSigned { bits: 3 },
                clock_hold: 0.0,
                drive: 1.0,
            },
            PatchModule::BbNamagiri {
                params: NamagiriParams {
                    angle_turns: f32::MIN,
                    ..NamagiriParams::default()
                },
                source: ClockSource::Auto,
                rate_hz: 6.0,
            },
        ] {
            graph.nodes[0].module = module;
            assert!(!graph.compile());
            assert_eq!(graph.compile_error, Some(GraphError::Parameter));
        }
        let freeze = SeanceSlotConfig::Freeze {
            active: true,
            drift: 0.0,
        };
        graph.nodes[0].module = PatchModule::Seance {
            size: FftSize::S512,
            seed: 0,
            mix: 1.0,
            release_ms: crate::patchbay::SEANCE_RELEASE_MS,
            slots: [freeze, SeanceSlotConfig::Off, freeze, SeanceSlotConfig::Off],
        };
        assert!(graph.compile());
        if let PatchModule::Seance { slots, .. } = &mut graph.nodes[0].module {
            slots[3] = freeze;
        }
        assert!(!graph.compile());
        assert_eq!(graph.compile_error, Some(GraphError::ProcessorCapacity));
        graph.nodes[0].module = PatchModule::GenesisBoard {
            model: BoardModel::Raw,
        };
        graph.nodes[0].pos[0] = f32::MAX;
        assert!(!graph.compile());
        assert_eq!(graph.compile_error, Some(GraphError::Parameter));
    }

    #[test]
    fn default_graph_is_empty_and_compiles() {
        let mut g = PatchGraph::default();
        assert!(g.is_empty());
        assert!(g.compile());
        assert_eq!(g.compile_error, None);
    }

    #[test]
    fn disabled_graph_reports_empty() {
        let mut g = PatchGraph::preset_genesis_1996_crt();
        assert!(!g.is_empty());
        g.enabled = false;
        assert!(g.is_empty());
    }

    #[test]
    fn aux_gain_out_of_range_is_rejected() {
        for bad in [-0.1_f32, 1.6_f32, f32::NAN, f32::INFINITY] {
            let mut g = PatchGraph::default();
            g.aux_gain = bad;
            assert!(!g.compile());
            assert_eq!(g.compile_error, Some(GraphError::Parameter));
        }
        let mut g = PatchGraph::default();
        g.aux_gain = 0.0;
        assert!(g.compile());
        g.aux_gain = 1.5;
        assert!(g.compile());
    }

    #[test]
    fn node_id_zero_is_rejected() {
        let mut g = PatchGraph::default();
        g.nodes[0].id = 0;
        g.node_count = 1;
        assert!(!g.compile());
        assert_eq!(g.compile_error, Some(GraphError::NodeId));
    }

    #[test]
    fn duplicate_node_ids_are_rejected() {
        let mut g = PatchGraph::default();
        g.nodes[0].id = 1;
        g.nodes[1].id = 1;
        g.node_count = 2;
        assert!(!g.compile());
        assert_eq!(g.compile_error, Some(GraphError::NodeId));
    }

    #[test]
    fn compile_is_deterministic_for_same_input() {
        let mut a = PatchGraph::preset_seance_spectral_feedback();
        let mut b = PatchGraph::preset_seance_spectral_feedback();
        assert!(a.compile());
        assert!(b.compile());
        let n = a.node_count as usize;
        assert_eq!(a.exec_order[..n], b.exec_order[..n]);
        assert_eq!(a.delayed_cables, b.delayed_cables);
        assert_eq!(a.has_combinational_cycle, b.has_combinational_cycle);
    }

    #[test]
    fn successful_compile_produces_unique_exec_order() {
        let mut g = PatchGraph::preset_namagiri_k2000_phrase();
        assert!(g.compile());
        let n = g.node_count as usize;
        let mut seen = [false; MAX_PATCH_NODES];
        for &slot in &g.exec_order[..n] {
            assert!((slot as usize) < n);
            assert!(!seen[slot as usize]);
            seen[slot as usize] = true;
        }
        assert!(seen[..n].iter().all(|&s| s));
    }

    #[test]
    fn node_position_beyond_max_is_rejected() {
        let mut g = PatchGraph::default();
        g.nodes[0].id = 1;
        g.nodes[0].pos = [MAX_PATCH_POSITION + 1.0_f32, 0.0_f32];
        g.node_count = 1;
        assert!(!g.compile());
        assert_eq!(g.compile_error, Some(GraphError::Parameter));
    }

    #[test]
    fn preset_graphs_have_bounded_positions() {
        for mut g in [
            PatchGraph::preset_seance_spectral_feedback(),
            PatchGraph::preset_genesis_1996_crt(),
            PatchGraph::preset_nlc_cmos_polyrhythm(),
            PatchGraph::preset_beater_bessel_sympathetic_rig(),
            PatchGraph::preset_chladni_av_optical_loop(),
            PatchGraph::preset_ans_chladni_optical_loop(),
            PatchGraph::preset_twin_tonewheels_kb3_ans(),
            PatchGraph::preset_aquifer_pulsar_swarm(),
        ] {
            assert!(g.compile());
            let n = g.node_count as usize;
            for node in &g.nodes[..n] {
                assert!(node.pos[0].abs() <= MAX_PATCH_POSITION);
                assert!(node.pos[1].abs() <= MAX_PATCH_POSITION);
            }
        }
    }
}

#[path = "patch_runtime.rs"]
mod runtime;
pub use runtime::{CableActivity, validate_runtime, PatchHost, PatchState, PreVoiceOverrides, RuntimeError};
