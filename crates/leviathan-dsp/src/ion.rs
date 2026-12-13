// SPDX-License-Identifier: BSD-3-Clause
// Clean-room Alesis Ion / Micron / Akai Miniak superset virtual-analog engine for Leviathan.
// Derived strictly from public user reference manuals and public MIDI SysEx documentation.
// Zero AGPL/LGPL/GPL dependencies, zero factory ROM data, zero std/libm/alloc in production.


use core::mem::{align_of, size_of};

/// Mandatory Leviathan clean-room notice until bench-swept against physical Alesis Micron silicon.
pub const ION_PARITY_NOTICE: &str = "Hardware parity has not been established";

pub const ION_SINGLE_PATCH_SYSEX_LEN: usize = 434;
pub const ION_UNPACKED_FRAME_LEN: usize = 378;

const INV_TAU: f32 = 0.159_154_94_f32;
const LIN_FM_MAX_TURNS: f32 = 32.0_f32 * INV_TAU; // Index 32 rad at 100%
const EXP_FM_MAX_OCT: f32 = 6.0_f32; // +/- 6 octaves at 100%
const C4_HZ: f32 = 261.625_58_f32;

// ============================================================================
// 1. Public Enumerations (SysEx-Aligned Discriminants)
// ============================================================================

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IonFilterType {
    Bypass = 0,
    Mg4PoleLp = 1,
    Ob2PoleLp = 2,
    Ob2PoleBp = 3,
    Ob2PoleHp = 4,
    Rp4PoleLp = 5,
    Tb3PoleLp = 6,
    Jp4PoleLp = 7,
    EightPoleLp = 8,
    Op4PoleHp = 9,
    OctaveDualBp = 10,
    SixPoleBp = 11,
    PhaseWarp = 12,
    Comb1 = 13,
    Comb2 = 14,
    Comb3 = 15,
    Comb4 = 16,
    VocalFormant1 = 17,
    VocalFormant2 = 18,
    VocalFormant3 = 19,
    BandLimit = 20,
}

impl IonFilterType {
    #[inline]
    pub const fn from_sysex_u8(v: u8) -> Self {
        match v {
            1 => Self::Mg4PoleLp,
            2 => Self::Ob2PoleLp,
            3 => Self::Ob2PoleBp,
            4 => Self::Ob2PoleHp,
            5 => Self::Rp4PoleLp,
            6 => Self::Tb3PoleLp,
            7 => Self::Jp4PoleLp,
            8 => Self::EightPoleLp,
            9 => Self::Op4PoleHp,
            10 => Self::OctaveDualBp,
            11 => Self::SixPoleBp,
            12 => Self::PhaseWarp,
            13 => Self::Comb1,
            14 => Self::Comb2,
            15 => Self::Comb3,
            16 => Self::Comb4,
            17 => Self::VocalFormant1,
            18 => Self::VocalFormant2,
            19 => Self::VocalFormant3,
            20 => Self::BandLimit,
            _ => Self::Bypass,
        }
    }
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IonOscWave {
    Sine = 0,
    TriSaw = 1,
    Pulse = 2,
}

impl IonOscWave {
    #[inline]
    pub const fn from_u8(v: u8) -> Self {
        match v & 0x03 {
            0 => Self::Sine,
            2 => Self::Pulse,
            _ => Self::TriSaw,
        }
    }
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IonSyncMode {
    Off = 0,
    Hard2To1 = 1,
    Hard2And3To1 = 2,
    Soft2To1 = 3,
    Soft2And3To1 = 4,
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IonFmAlg {
    Off = 0,
    Lin2To1 = 1,
    Lin2And3To1 = 2,
    Lin3To2To1 = 3,
    Exp2To1 = 4,
    Exp3To2To1 = 5,
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IonUnfilteredSrc {
    Osc1 = 0,
    Osc2 = 1,
    Osc3 = 2,
    Filter1In = 3,
    Filter2In = 4,
    RingMod = 5,
    Noise = 6,
}

impl IonUnfilteredSrc {
    #[inline]
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Osc2,
            2 => Self::Osc3,
            3 => Self::Filter1In,
            4 => Self::Filter2In,
            5 => Self::RingMod,
            6 => Self::Noise,
            _ => Self::Osc1,
        }
    }
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IonEnvSlope {
    Linear = 0,
    ExpPositive = 1, // Convex (fast rise / slow initial fall)
    ExpNegative = 2, // Concave (backwards-tape swell / natural RC discharge fall)
}

impl IonEnvSlope {
    #[inline]
    pub const fn from_u8(v: u8) -> Self {
        match v & 0x03 {
            1 => Self::ExpPositive,
            2 => Self::ExpNegative,
            _ => Self::Linear,
        }
    }
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IonEnvLoop {
    Off = 0,
    DecayHold = 1,
    FreeRun = 2,
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IonDriveType {
    Bypass = 0,
    Compressor = 1,
    RmsLimiter = 2,
    TubeOverdrive = 3,
    Distortion = 4,
    TubeAmp = 5,
    FuzzPedal = 6,
}

impl IonDriveType {
    #[inline]
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Compressor,
            2 => Self::RmsLimiter,
            3 => Self::TubeOverdrive,
            4 => Self::Distortion,
            5 => Self::TubeAmp,
            6 => Self::FuzzPedal,
            _ => Self::Bypass,
        }
    }
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IonFx1Type {
    Bypass = 0,
    Chorus = 1,
    ThetaFlanger = 2,
    ThruZeroFlanger = 3,
    SuperPhaser = 4,
    StringPhaser = 5,
    Slapback = 6,
    Vocoder40 = 7,
}

impl IonFx1Type {
    #[inline]
    pub const fn from_sysex_u8(v: u8) -> Self {
        match v {
            1 => Self::SuperPhaser,
            2 => Self::StringPhaser,
            3 => Self::ThetaFlanger,
            4 => Self::ThruZeroFlanger,
            5 => Self::Chorus,
            6 => Self::Vocoder40,
            7 => Self::Slapback,
            _ => Self::Bypass,
        }
    }
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IonFx2Type {
    Bypass = 0,
    MonoDelay = 1,
    StereoDelay = 2,
    SplitLrDelay = 3,
    HallReverb = 4,
    PlateReverb = 5,
    RoomReverb = 6,
}

impl IonFx2Type {
    #[inline]
    pub const fn from_sysex_u8(v: u8) -> Self {
        match v {
            1 => Self::MonoDelay,
            2 => Self::StereoDelay,
            3 => Self::SplitLrDelay,
            4 => Self::HallReverb,
            5 => Self::PlateReverb,
            6 => Self::RoomReverb,
            _ => Self::Bypass,
        }
    }
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IonTrackingGrid {
    Points12 = 0,
    Points16 = 1,
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IonSysexError {
    InvalidLength = 1,
    MissingFraming = 2,
    WrongManufacturerOrModel = 3,
    NonDataByteInPayload = 4,
    MissingQ01SynthTag = 5,
    InvalidPatchSizeField = 6,
    ChecksumMismatch = 7,
}

/// Canonical Modulation Source indices matching Alesis Micron SysEx `0..=115` (`idx 209, 230`).
pub mod mod_src {
    pub const NONE: u8 = 0;
    pub const NOTE_ON_VEL: u8 = 1;
    pub const RELEASE_VEL: u8 = 2;
    pub const KEY_TRACK: u8 = 3;
    pub const M1_WHEEL: u8 = 4;
    pub const M2_WHEEL: u8 = 5;
    pub const PITCH_WHEEL: u8 = 6;
    pub const SUSTAIN_PEDAL: u8 = 7;
    pub const EXPRESSION_PEDAL: u8 = 8;
    pub const ENV1_AMP: u8 = 9;
    pub const ENV2_FILTER: u8 = 10;
    pub const ENV3_PITCH_MOD: u8 = 11;
    pub const LFO1_SINE: u8 = 12;
    pub const LFO1_COSINE: u8 = 13;
    pub const LFO1_TRI: u8 = 14;
    pub const LFO1_COS_TRI: u8 = 15;
    pub const LFO1_SAW: u8 = 16;
    pub const LFO1_COS_SAW: u8 = 17;
    pub const LFO1_SQUARE: u8 = 18;
    pub const LFO1_COS_SQUARE: u8 = 19;
    pub const LFO2_SINE: u8 = 20;
    pub const LFO2_COSINE: u8 = 21;
    pub const LFO2_TRI: u8 = 22;
    pub const LFO2_COS_TRI: u8 = 23;
    pub const LFO2_SAW: u8 = 24;
    pub const LFO2_COS_SAW: u8 = 25;
    pub const LFO2_SQUARE: u8 = 26;
    pub const LFO2_COS_SQUARE: u8 = 27;
    pub const SAMPLE_HOLD: u8 = 28;
    pub const VOICE_RANDOM: u8 = 29;
    pub const GLOBAL_RANDOM: u8 = 30;
    pub const PORTA_LEVEL: u8 = 31;
    pub const PORTA_EFFECT: u8 = 32;
    pub const TRACKING_GEN: u8 = 33;
    pub const STEP_TRACK: u8 = 34;
    pub const CHAN_AFTERTOUCH: u8 = 35;
    pub const POLY_AFTERTOUCH: u8 = 36;
    pub const MIDI_CC_BASE: u8 = 37; // 37..=155 -> MIDI CC 1..=119
}

/// Canonical Modulation Destination indices matching Alesis Micron SysEx (`idx 242`, `18.4.1`).
pub mod mod_dst {
    pub const NONE: u8 = 0;
    pub const VOICE_PITCH: u8 = 1;
    pub const OSC1_PITCH_FULL: u8 = 2;
    pub const OSC2_PITCH_FULL: u8 = 3;
    pub const OSC3_PITCH_FULL: u8 = 4;
    pub const OSC1_PITCH_NARROW: u8 = 5;
    pub const OSC2_PITCH_NARROW: u8 = 6;
    pub const OSC3_PITCH_NARROW: u8 = 7;
    pub const OSC1_SHAPE: u8 = 8;
    pub const OSC2_SHAPE: u8 = 9;
    pub const OSC3_SHAPE: u8 = 10;
    pub const FM_LEVEL: u8 = 11;
    pub const PRE_OSC1_LVL: u8 = 12;
    pub const PRE_OSC2_LVL: u8 = 13;
    pub const PRE_OSC3_LVL: u8 = 14;
    pub const PRE_RING_LVL: u8 = 15;
    pub const PRE_NOISE_LVL: u8 = 16;
    pub const PRE_EXT_LVL: u8 = 17;
    pub const PRE_OSC1_BAL: u8 = 18;
    pub const PRE_OSC2_BAL: u8 = 19;
    pub const PRE_OSC3_BAL: u8 = 20;
    pub const PRE_RING_BAL: u8 = 21;
    pub const PRE_NOISE_BAL: u8 = 22;
    pub const PRE_EXT_BAL: u8 = 23;
    pub const SERIES_F1_TO_F2: u8 = 24;
    pub const F1_CUTOFF: u8 = 25;
    pub const F1_RESONANCE: u8 = 26;
    pub const F2_CUTOFF: u8 = 27;
    pub const F2_RESONANCE: u8 = 28;
    pub const POST_F1_LVL: u8 = 29;
    pub const POST_F2_LVL: u8 = 30;
    pub const POST_UNFLT_LVL: u8 = 31;
    pub const POST_F1_PAN: u8 = 32;
    pub const POST_F2_PAN: u8 = 33;
    pub const POST_UNFLT_PAN: u8 = 34;
    pub const VOICE_AMP_LVL: u8 = 35;
    pub const DRIVE_LEVEL: u8 = 36;
    pub const LFO1_RATE: u8 = 37;
    pub const LFO2_RATE: u8 = 38;
    pub const SH_RATE: u8 = 39;
    pub const PORTA_TIME: u8 = 40;
    pub const FX1_MIX: u8 = 41;
}

// ============================================================================
// 2. Patch & Runtime DSP State Structs (Compiler-Locked Byte Budgets)
// ============================================================================

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IonOscParams {
    pub wave: IonOscWave,
    pub octave: i8,
    pub semitone: i8,
    pub pitch_wheel_enable: bool,
    pub fine_cents: f32,
    pub shape: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct IonFilterParams {
    pub kind: IonFilterType,
    pub offset_link: bool,
    pub _pad: [u8; 2],
    pub cutoff_hz: f32,
    pub resonance: f32,
    pub keytrack: f32,
    pub env_amt: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IonAdssrParams {
    pub attack_s: f32,
    pub decay_s: f32,
    pub sustain_lvl: f32, // 0..1 on Amp (e1); bipolar -1..+1 on Filter (e2) & Pitch/Mod (e3)
    pub sustain_time_s: f32, // > 30.0_f32 denotes infinite Sustain Hold
    pub release_s: f32,
    pub velocity_amt: f32,
    pub rel_vel_amt: f32,
    pub atk_slope: IonEnvSlope,
    pub dec_slope: IonEnvSlope,
    pub rel_slope: IonEnvSlope,
    pub loop_mode: IonEnvLoop,
    pub free_run: bool,
    pub legato_reset: bool,
    pub _pad: [u8; 2],
}

#[derive(Clone, Copy, Debug)]
pub struct IonLfoParams {
    pub rate_hz: f32,
    pub m1_slider_amt: f32,
    pub wave: u8,
    pub tempo_sync: bool,
    pub key_reset: bool,
    pub _pad: u8,
}

#[derive(Clone, Copy, Debug)]
pub struct IonModSlot {
    pub src: u8,
    pub dst: u8,
    pub _pad: [u8; 2],
    pub level: f32,
    pub offset: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct IonTrackingGen {
    pub input_src: u8,
    pub grid: IonTrackingGrid,
    pub _pad: [u8; 2],
    pub points: [f32; 33],
}

#[derive(Clone, Copy, Debug)]
pub struct IonProgram {
    pub oscs: [IonOscParams; 3],
    pub sync_mode: IonSyncMode,
    pub fm_alg: IonFmAlg,
    pub noise_pink: bool,
    pub _pad0: u8,
    pub fm_amt: f32,
    pub analog_drift: f32,
    pub pre_level: [f32; 6],
    pub pre_f1_f2_bal: [f32; 6],
    pub filters: [IonFilterParams; 2],
    pub series_routing: f32,
    pub post_level: [f32; 3],
    pub post_pan: [f32; 3],
    pub post_polarity_inv: [bool; 2],
    pub unfiltered_src: IonUnfilteredSrc,
    pub drive_type: IonDriveType,
    pub drive_level: f32,
    pub program_level: f32,
    pub envs: [IonAdssrParams; 3],
    pub lfos: [IonLfoParams; 2],
    pub sh_rate_hz: f32,
    pub sh_smooth: f32,
    pub sh_input_src: u8,
    pub sh_reset: bool,
    pub unison_voices: u8,
    pub porta_legato: bool,
    pub porta_time_s: f32,
    pub mod_matrix: [IonModSlot; 12],
    pub tracking: IonTrackingGen,
    pub fx1_type: IonFx1Type,
    pub fx2_type: IonFx2Type,
    pub _pad1: [u8; 2],
    pub fx1_mix: f32,
    pub fx2_bal: f32,
    pub fx1_params: [f32; 6],
    pub fx2_params: [f32; 6],
}

#[derive(Clone, Copy)]
pub struct IonOscState {
    pub phase: f32,
    pub last_out: f32,
    pub soft_dir: f32,
    pub drift_lp: f32,
    pub rng_state: u32,
}

/// 12-byte 5-stage curved ADSSR state (`start_q14` stores stage-entry level in Q14 fixed-point).
#[derive(Clone, Copy)]
pub struct IonAdssrState {
    pub level: f32,
    pub stage_phase: f32,
    pub stage: u8, // 0=Idle, 1=Atk, 2=Dec, 3=SusTime, 4=SusHold, 5=Rel
    pub gate: bool,
    pub start_q14: i16,
}

#[derive(Clone, Copy)]
pub struct IonFilterState<const COMB_LEN: usize> {
    pub z: [f32; 16],
    pub comb_write: u16,
    pub last_kind: u8,
    pub _pad: u8,
    pub comb_damp_z: f32,
    pub comb_buf: [f32; COMB_LEN],
}

#[derive(Clone, Copy)]
pub struct IonVoice<const COMB_LEN: usize> {
    pub oscs: [IonOscState; 3],
    pub filters: [IonFilterState<COMB_LEN>; 2],
    pub envs: [IonAdssrState; 3],
    pub lfo_phase: [f32; 2],
    pub sh_phase: f32,
    pub sh_held: f32,
    pub sh_slewed: f32,
    pub noise_pink_b: [f32; 3],
    pub noise_rng: u32,
    pub note_pitch_voct: f32,
    pub target_pitch_voct: f32,
    pub velocity: f32,
    pub rel_velocity: f32,
    pub age_ticks: u32,
    pub note: u8,
    pub part_idx: u8,
    pub active: bool,
    pub voice_rand_q7: i8, // Per-note latched bipolar random in [-127..+127]
}

#[derive(Clone, Copy)]
pub struct IonDriveState {
    pub env_rms: f32,
    pub dc_x1_l: f32,
    pub dc_y1_l: f32,
    pub dc_x1_r: f32,
    pub dc_y1_r: f32,
}

pub struct IonVocoder40 {
    pub ana_z1: [f32; 40],
    pub ana_z2: [f32; 40],
    pub ana_z3: [f32; 40],
    pub ana_z4: [f32; 40],
    pub env: [f32; 40],
    pub syn_z1_l: [f32; 40],
    pub syn_z2_l: [f32; 40],
    pub syn_z1_r: [f32; 40],
    pub syn_z2_r: [f32; 40],
    pub b0: [f32; 40],
    pub a1: [f32; 40],
    pub a2: [f32; 40],
    pub sibilance_hp_z: [f32; 2],
}

pub struct IonFx1State {
    pub wet_buf_l: [f32; 4096],
    pub wet_buf_r: [f32; 4096],
    pub tzf_dry_l: [f32; 512],
    pub tzf_dry_r: [f32; 512],
    pub phaser_ap_l: [f32; 12],
    pub phaser_ap_r: [f32; 12],
    pub write_pos: u16,
    pub tzf_write_pos: u16,
    pub lfo_phase: f32,
    pub vocoder: IonVocoder40,
}

pub struct IonFx2State {
    pub dly_l: [f32; 32768],
    pub dly_r: [f32; 32768],
    pub rev_tank: [f32; 16384],
    pub rev_lp: [f32; 8],
    pub rev_idx: [u16; 8],
    pub dly_write: u16,
    pub _pad: u16,
    pub dly_fb_lp_l: f32,
    pub dly_fb_lp_r: f32,
}

#[derive(Clone, Copy)]
pub struct IonPartState {
    pub program: IonProgram,
    pub drive: IonDriveState,
    pub wheels: [f32; 3], // [Pitch (-1..+1), M1 (0..1), M2 (0..1)]
    pub aftertouch: f32,
    pub midi_cc: [u8; 120],
    pub volume: f32,
    pub pan: f32,
    pub fx1_send: f32,
    pub enabled: bool,
    pub _pad: [u8; 3],
}

/// Compact 2-voice `SynthRack` tracker lane machine (`9,500 B` exact; 6 lanes = `57,000 B` < `262,144 B`).
pub struct IonLaneMachine {
    pub sample_rate: f32,
    pub inv_sr: f32,
    pub program: IonProgram,
    pub voices: [IonVoice<512>; 2],
    pub drive: IonDriveState,
    pub wheels: [f32; 3],
    pub next_voice_rr: u8,
    pub _pad: [u8; 3],
}

/// Full 8-Voice, 8-Part Alesis Ion / Micron / Miniak Superset (`506,804 B` exact).
/// Construct strictly in-place on the heap off the audio thread via `IonSynth::init_in_place` (PR #202).
pub struct IonSynth {
    pub sample_rate: f32,
    pub inv_sr: f32,
    pub parts: [IonPartState; 8],
    pub voices: [IonVoice<2048>; 8],
    pub fx1: IonFx1State,
    pub fx2: IonFx2State,
}

// Compile-time exact byte-budget & alignment guards
const _SZ_PROG: [(); 1] = [(); (size_of::<IonProgram>() == 664) as usize];
const _SZ_ENV: [(); 1] = [(); (size_of::<IonAdssrState>() == 12) as usize];
const _SZ_VOC: [(); 1] = [(); (size_of::<IonVocoder40>() == 1928) as usize];
const _SZ_FX1: [(); 1] = [(); (size_of::<IonFx1State>() == 38896) as usize];
const _SZ_FX2: [(); 1] = [(); (size_of::<IonFx2State>() == 327740) as usize];
const _SZ_LANE: [(); 1] = [(); (size_of::<IonLaneMachine>() == 9500) as usize];
const _SZ_RACK6: [(); 1] = [(); (6 * size_of::<IonLaneMachine>() < 65_536) as usize];
const _SZ_SYNTH: [(); 1] = [(); (size_of::<IonSynth>() == 506804) as usize];
const _AL_SYNTH: [(); 1] = [(); (align_of::<IonSynth>() == 4) as usize];

// ============================================================================
// 3. Pure no_std / zero-libm DSP Math Primitives
// ============================================================================

#[inline(always)]
pub fn flush_denormal(x: f32) -> f32 {
    if x > -1.0e-20_f32 && x < 1.0e-20_f32 {
        0.0_f32
    } else {
        x
    }
}

#[inline(always)]
pub fn clamp_f32(x: f32, lo: f32, hi: f32) -> f32 {
    if x < lo {
        lo
    } else if x > hi {
        hi
    } else {
        x
    }
}

#[inline(always)]
pub fn abs_f32(x: f32) -> f32 {
    f32::from_bits(x.to_bits() & 0x7FFF_FFFF_u32)
}

#[inline(always)]
pub fn floor_f32(x: f32) -> f32 {
    let xi = x as i32;
    let xf = xi as f32;
    if x < xf {
        xf - 1.0_f32
    } else {
        xf
    }
}

#[inline(always)]
pub fn wrap_unit(x: f32) -> f32 {
    x - floor_f32(x)
}

#[inline(always)]
fn xorshift32_bipolar(state: &mut u32) -> f32 {
    let mut x = if *state == 0 { 0x6D2B_79F5_u32 } else { *state };
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    *state = x;
    let u = (x >> 8) as f32 * (1.0_f32 / 8_388_608.0_f32);
    u - 1.0_f32
}

#[inline(always)]
pub fn fast_sin_turns(turns: f32) -> f32 {
    let mut u = turns - floor_f32(turns + 0.5_f32);
    if u > 0.25_f32 {
        u = 0.5_f32 - u;
    } else if u < -0.25_f32 {
        u = -0.5_f32 - u;
    }
    let u2 = u * u;
    u * (6.283_185_3_f32
        + u2 * (-41.341_702_f32
            + u2 * (81.605_25_f32 + u2 * (-76.705_86_f32 + u2 * 42.058_693_f32))))
}

#[inline(always)]
pub fn fast_exp2(x: f32) -> f32 {
    let xc = clamp_f32(x, -20.0_f32, 20.0_f32);
    let n_f = floor_f32(xc + 0.5_f32);
    let n = n_f as i32;
    let f = xc - n_f;
    let pow2_n = f32::from_bits(((n + 127) as u32) << 23);
    let poly = 1.0_f32
        + f * (0.693_147_2_f32
            + f * (0.240_226_5_f32
                + f * (0.055_504_11_f32 + f * (0.009_618_13_f32 + f * 0.001_333_36_f32))));
    pow2_n * poly
}

#[inline(always)]
fn fast_exp(x: f32) -> f32 {
    fast_exp2(x * 1.442_695_0_f32)
}

#[inline(always)]
fn fast_log2_pos(x: f32) -> f32 {
    let xc = if x < 1.0e-12_f32 { 1.0e-12_f32 } else { x };
    let bits = xc.to_bits();
    let mut exp = ((bits >> 23) & 0xFF_u32) as i32 - 127;
    let mut m = f32::from_bits((bits & 0x007F_FFFF_u32) | 0x3F80_0000_u32);
    if m > 1.414_213_5_f32 {
        m *= 0.5_f32;
        exp += 1;
    }
    let u = (m - 1.0_f32) / (m + 1.0_f32);
    let u2 = u * u;
    (exp as f32) + u * (2.885_390_1_f32 + u2 * (0.961_796_7_f32 + u2 * 0.577_078_0_f32))
}

#[inline(always)]
fn signed_pow_unit(s: f32, p: f32) -> f32 {
    let a = abs_f32(s);
    if a <= 1.0e-7_f32 {
        return 0.0_f32;
    }
    let mag = fast_exp2(p * fast_log2_pos(a));
    if s < 0.0_f32 { -mag } else { mag }
}

#[inline(always)]
pub fn fast_tanh(x: f32) -> f32 {
    if x >= 3.347_f32 {
        return 0.993_819_9_f32;
    }
    if x <= -3.347_f32 {
        return -0.993_819_9_f32;
    }
    let x2 = x * x;
    let num = x * (135_135.0_f32 + x2 * (17_325.0_f32 + x2 * 378.0_f32));
    let den = 135_135.0_f32 + x2 * (62_370.0_f32 + x2 * (3_150.0_f32 + x2 * 28.0_f32));
    num / den
}

#[inline(always)]
pub fn tpt_g(cutoff_hz: f32, inv_sr: f32) -> f32 {
    let norm = clamp_f32(cutoff_hz * inv_sr, 0.000_2_f32, 0.465_f32);
    let half_turns = 0.5_f32 * norm;
    let s = fast_sin_turns(half_turns);
    let c = fast_sin_turns(half_turns + 0.25_f32);
    let denom = if c < 1.0e-4_f32 { 1.0e-4_f32 } else { c };
    s / denom
}

#[inline(always)]
pub fn equal_power_pan(pan_raw: f32) -> (f32, f32) {
    let pan = clamp_f32(pan_raw, -1.0_f32, 1.0_f32);
    let angle_turns = 0.125_f32 * (pan + 1.0_f32);
    (fast_sin_turns(0.25_f32 - angle_turns), fast_sin_turns(angle_turns))
}

// ============================================================================
// 4. Five-Stage Curved ADSSR Envelopes, 1000 Hz Quadrature LFOs, S&H & Matrix
// ============================================================================

#[inline(always)]
fn lvl_to_q14(x: f32) -> i16 {
    (clamp_f32(x, -1.95_f32, 1.95_f32) * 16_384.0_f32) as i16
}

#[inline(always)]
fn q14_to_lvl(q: i16) -> f32 {
    (q as f32) * (1.0_f32 / 16_384.0_f32)
}

/// Geometrically true Ion envelope slope shaper (`t in [0, 1]`):
/// - `ExpPositive` (`+Exp`): always convex (`d²y/dt² < 0`, analog RC charge on rise)
/// - `ExpNegative` (`-Exp`): always concave (`d²y/dt² > 0`, backwards-tape swell on rise,
///   natural analog RC capacitor discharge on fall!)
#[inline(always)]
fn eval_env_segment(start: f32, target: f32, t_raw: f32, slope: IonEnvSlope) -> f32 {
    let t = clamp_f32(t_raw, 0.0_f32, 1.0_f32);
    let delta = target - start;
    let w = match slope {
        IonEnvSlope::Linear => t,
        IonEnvSlope::ExpPositive => {
            if delta >= 0.0_f32 {
                // Rising convex: fast initial rise
                (5.0_f32 * t) / (1.0_f32 + 4.0_f32 * t)
            } else {
                // Falling convex: holds high then drops
                t / (5.0_f32 - 4.0_f32 * t)
            }
        }
        IonEnvSlope::ExpNegative => {
            if delta >= 0.0_f32 {
                // Rising concave: dramatic backwards-tape late swell
                t / (5.0_f32 - 4.0_f32 * t)
            } else {
                // Falling concave: fast initial RC discharge into exponential tail
                (5.0_f32 * t) / (1.0_f32 + 4.0_f32 * t)
            }
        }
    };
    flush_denormal(start + w * delta)
}

impl IonAdssrState {
    #[inline]
    pub fn trigger_on(&mut self, legato: bool, legato_reset: bool) {
        let reset = !legato || legato_reset || self.stage == 0;
        let start = if reset { 0.0_f32 } else { self.level };
        self.level = start;
        self.start_q14 = lvl_to_q14(start);
        self.stage_phase = 0.0_f32;
        self.stage = 1; // Attack
        self.gate = true;
    }

    #[inline]
    pub fn trigger_off(&mut self, free_run: bool) {
        self.gate = false;
        if !free_run && self.stage != 0 && self.stage != 5 {
            self.start_q14 = lvl_to_q14(self.level);
            self.stage_phase = 0.0_f32;
            self.stage = 5; // Release
        }
    }

    /// Step one sample of the 5-stage curved ADSSR envelope (supports bipolar negative sustain
    /// on Filter/Pitch envelopes, Sustain Time vs Hold, Free-Run, and Attack-Decay looping).
    pub fn tick_adssr(
        &mut self,
        p: &IonAdssrParams,
        note_vel: f32,
        rel_vel: f32,
        is_bipolar_env: bool,
        inv_sr: f32,
    ) -> f32 {
        let vel_scale = 1.0_f32 - clamp_f32(p.velocity_amt, 0.0_f32, 1.0_f32) * (1.0_f32 - clamp_f32(note_vel, 0.0_f32, 1.0_f32));
        let sus_min = if is_bipolar_env { -1.0_f32 } else { 0.0_f32 };
        let sus_target = clamp_f32(p.sustain_lvl, sus_min, 1.0_f32) * vel_scale;

        match self.stage {
            0 => {
                self.level = 0.0_f32;
            }
            1 => {
                // Stage 1: Attack -> peak `vel_scale`
                let atk_s = if p.attack_s < 0.000_5_f32 { 0.000_5_f32 } else { p.attack_s };
                self.stage_phase += inv_sr / atk_s;
                let start = q14_to_lvl(self.start_q14);
                if self.stage_phase >= 1.0_f32 {
                    self.level = vel_scale;
                    self.start_q14 = lvl_to_q14(vel_scale);
                    self.stage_phase = 0.0_f32;
                    self.stage = 2; // Decay
                } else {
                    self.level = eval_env_segment(start, vel_scale, self.stage_phase, p.atk_slope);
                }
            }
            2 => {
                // Stage 2: Decay -> `sus_target` (may be negative on Filter / Pitch envs!)
                let dec_s = if p.decay_s < 0.000_5_f32 { 0.000_5_f32 } else { p.decay_s };
                self.stage_phase += inv_sr / dec_s;
                let start = q14_to_lvl(self.start_q14);
                if self.stage_phase >= 1.0_f32 {
                    self.level = sus_target;
                    self.start_q14 = lvl_to_q14(sus_target);
                    self.stage_phase = 0.0_f32;
                    let should_loop = (p.loop_mode == IonEnvLoop::FreeRun)
                        || (p.loop_mode == IonEnvLoop::DecayHold && self.gate);
                    if should_loop {
                        self.stage = 1; // Loop back to Attack from current sustain level
                    } else if !self.gate && p.free_run {
                        self.stage = 5; // Free-run proceeds to Release when key already released
                    } else if p.sustain_time_s > 30.0_f32 {
                        self.stage = 4; // Infinite Sustain Hold
                    } else {
                        self.stage = 3; // Timed Sustain fade toward 0.0
                    }
                } else {
                    self.level = eval_env_segment(start, sus_target, self.stage_phase, p.dec_slope);
                }
            }
            3 => {
                // Stage 3: Timed Sustain (`0.5 ms .. 30.0 s`) -> heads back toward `0.0_f32`
                let st_s = if p.sustain_time_s < 0.000_5_f32 { 0.000_5_f32 } else { p.sustain_time_s };
                self.stage_phase += inv_sr / st_s;
                let start = q14_to_lvl(self.start_q14);
                if self.stage_phase >= 1.0_f32 {
                    self.level = 0.0_f32;
                    self.stage_phase = 0.0_f32;
                    self.stage = 0;
                } else {
                    self.level = eval_env_segment(start, 0.0_f32, self.stage_phase, p.rel_slope);
                }
            }
            4 => {
                // Stage 4: Sustain Hold while gate remains true
                self.level = sus_target;
                if !self.gate {
                    self.start_q14 = lvl_to_q14(self.level);
                    self.stage_phase = 0.0_f32;
                    self.stage = 5;
                }
            }
            _ => {
                // Stage 5: Release -> `0.0_f32` (release velocity shortens/lengthens release time)
                let rv_mod = 1.0_f32 - 0.5_f32 * clamp_f32(p.rel_vel_amt, -1.0_f32, 1.0_f32) * clamp_f32(rel_vel, 0.0_f32, 1.0_f32);
                let rel_s = clamp_f32(p.release_s * rv_mod, 0.000_5_f32, 30.0_f32);
                self.stage_phase += inv_sr / rel_s;
                let start = q14_to_lvl(self.start_q14);
                if self.stage_phase >= 1.0_f32 {
                    self.level = 0.0_f32;
                    self.stage_phase = 0.0_f32;
                    self.stage = 0;
                } else {
                    self.level = eval_env_segment(start, 0.0_f32, self.stage_phase, p.rel_slope);
                }
            }
        }
        self.level
    }
}

/// Evaluate all 8 quadrature waveforms for an LFO at wrapped phase `phi in [0, 1)`:
/// `[Sine, Cosine, Tri, CosTri, UpSaw, CosSaw, Square, CosSquare]`.
#[inline]
pub fn eval_lfo_quadrature_8(phi: f32, depth_scale: f32) -> [f32; 8] {
    let p0 = wrap_unit(phi);
    let p90 = wrap_unit(phi + 0.25_f32);
    let tri = |p: f32| -> f32 {
        if p < 0.5_f32 { -1.0_f32 + 4.0_f32 * p } else { 3.0_f32 - 4.0_f32 * p }
    };
    let saw = |p: f32| -> f32 { 2.0_f32 * p - 1.0_f32 };
    let sq = |p: f32| -> f32 { if p < 0.5_f32 { 1.0_f32 } else { -1.0_f32 } };
    [
        fast_sin_turns(p0) * depth_scale,
        fast_sin_turns(p90) * depth_scale,
        tri(p0) * depth_scale,
        tri(p90) * depth_scale,
        saw(p0) * depth_scale,
        saw(p90) * depth_scale,
        sq(p0) * depth_scale,
        sq(p90) * depth_scale,
    ]
}

/// Evaluate the 33-vertex Piecewise-Linear Tracking Generator (`Points12` or `Points16` grid).
#[inline]
pub fn eval_tracking_gen(tg: &IonTrackingGen, x_in: f32) -> f32 {
    let x = clamp_f32(x_in, -1.0_f32, 1.0_f32);
    let (center, half_span, lo_idx, hi_idx) = match tg.grid {
        IonTrackingGrid::Points12 => (16.0_f32, 12.0_f32, 4usize, 28usize),
        IonTrackingGrid::Points16 => (16.0_f32, 16.0_f32, 0usize, 32usize),
    };
    let pos = clamp_f32(center + x * half_span, lo_idx as f32, hi_idx as f32);
    let i0 = pos as usize;
    let frac = pos - (i0 as f32);
    let i1 = if i0 < hi_idx { i0 + 1 } else { hi_idx };
    tg.points[i0] + frac * (tg.points[i1] - tg.points[i0])
}

#[inline]
fn lookup_mod_source(
    src: u8,
    base_sources: &[f32; 37],
    midi_cc: &[u8; 120],
) -> f32 {
    if (src as usize) < 37 {
        base_sources[src as usize]
    } else {
        let cc_idx = (src - mod_src::MIDI_CC_BASE) as usize;
        if cc_idx < 120 {
            (midi_cc[cc_idx] as f32) * (1.0_f32 / 127.0_f32)
        } else {
            0.0_f32
        }
    }
}

// ============================================================================
// 5. Three Morphing Oscillators (Sine^5, TriSaw, Pulse, Sync & 3-Op FM)
// ============================================================================

#[derive(Clone, Copy, Debug)]
pub struct IonOscModInputs {
    pub pitch_wheel_oct: f32,
    pub osc_pitch_mod_oct: [f32; 3],
    pub osc_shape_mod: [f32; 3],
    pub fm_amt: f32,
    pub analog_drift: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct IonOscBankOut {
    pub osc1: f32,
    pub osc2: f32,
    pub osc3: f32,
    pub ring_mod: f32,
}

#[inline(always)]
fn poly_blep(t: f32, dt: f32) -> f32 {
    if dt <= 1.0e-7_f32 {
        return 0.0_f32;
    }
    if t < dt {
        let u = t / dt;
        u + u - u * u - 1.0_f32
    } else if t > 1.0_f32 - dt {
        let u = (t - 1.0_f32) / dt;
        u * u + u + u + 1.0_f32
    } else {
        0.0_f32
    }
}

#[inline(always)]
fn poly_blep_post_sync(frac: f32) -> f32 {
    let f = clamp_f32(frac, 0.0_f32, 1.0_f32);
    0.5_f32 * (1.0_f32 - f) * (1.0_f32 - f)
}

#[inline(always)]
fn poly_blamp(t: f32, dt: f32) -> f32 {
    if dt <= 1.0e-7_f32 {
        return 0.0_f32;
    }
    if t < dt {
        let u = t / dt - 1.0_f32;
        -0.166_666_67_f32 * u * u * u
    } else if t > 1.0_f32 - dt {
        let u = (t - 1.0_f32) / dt + 1.0_f32;
        0.166_666_67_f32 * u * u * u
    } else {
        0.0_f32
    }
}

#[inline]
pub fn render_ion_wave(wave: IonOscWave, phi: f32, dt_abs: f32, shape_raw: f32) -> f32 {
    let shape = clamp_f32(shape_raw, -1.0_f32, 1.0_f32);
    let dt = clamp_f32(dt_abs, 0.0_f32, 0.49_f32);

    match wave {
        IonOscWave::Sine => {
            let s = fast_sin_turns(phi);
            if abs_f32(shape) < 1.0e-4_f32 {
                s
            } else if shape > 0.0_f32 {
                signed_pow_unit(s, 1.0_f32 + 4.0_f32 * shape)
            } else {
                signed_pow_unit(s, 1.0_f32 / (1.0_f32 - 4.0_f32 * shape))
            }
        }
        IonOscWave::TriSaw => {
            let up_saw = (2.0_f32 * phi - 1.0_f32) - poly_blep(phi, dt);
            if shape >= 0.999_f32 {
                return up_saw;
            }
            let dn_saw = (1.0_f32 - 2.0_f32 * phi) + poly_blep(phi, dt);
            if shape <= -0.999_f32 {
                return dn_saw;
            }

            let k_pad = if dt * 1.25_f32 > 0.015_f32 {
                clamp_f32(dt * 1.25_f32, 0.015_f32, 0.45_f32)
            } else {
                0.015_f32
            };
            let k = clamp_f32(0.5_f32 + 0.5_f32 * shape, k_pad, 1.0_f32 - k_pad);
            let y_naive = if phi < k {
                -1.0_f32 + 2.0_f32 * (phi / k)
            } else {
                1.0_f32 - 2.0_f32 * ((phi - k) / (1.0_f32 - k))
            };
            let delta_slope = 2.0_f32 / (k * (1.0_f32 - k));
            let blamp = delta_slope * dt * (poly_blamp(phi, dt) - poly_blamp(wrap_unit(phi - k), dt));
            let tri_skew = y_naive + blamp;

            if shape > 0.96_f32 {
                let alpha = (shape - 0.96_f32) * 25.0_f32;
                tri_skew + alpha * (up_saw - tri_skew)
            } else if shape < -0.96_f32 {
                let alpha = (-shape - 0.96_f32) * 25.0_f32;
                tri_skew + alpha * (dn_saw - tri_skew)
            } else {
                tri_skew
            }
        }
        IonOscWave::Pulse => {
            let pw = clamp_f32(0.5_f32 + 0.48_f32 * shape, 0.02_f32, 0.98_f32);
            let mut y = if phi < pw { 1.0_f32 } else { -1.0_f32 };
            y += poly_blep(phi, dt);
            y -= poly_blep(wrap_unit(phi - pw), dt);
            y
        }
    }
}

impl IonOscState {
    #[inline]
    pub fn step_drift_oct(&mut self, analog_drift: f32, inv_sr: f32) -> f32 {
        if analog_drift <= 1.0e-5_f32 {
            self.drift_lp = flush_denormal(self.drift_lp * 0.999_f32);
            return 0.0_f32;
        }
        let alpha = clamp_f32(2.8_f32 * inv_sr, 1.0e-6_f32, 0.01_f32);
        let white = xorshift32_bipolar(&mut self.rng_state);
        let excite = white * 0.018_f32 * analog_drift;
        self.drift_lp = flush_denormal(self.drift_lp + alpha * (excite - self.drift_lp));
        clamp_f32(self.drift_lp * 18.0_f32, -0.012_f32, 0.012_f32)
    }
}

// ============================================================================
// 6. Dual 20-Mode Filter Kernel
// ============================================================================

#[inline(always)]
fn svf_step(x: f32, g: f32, r2: f32, s1: &mut f32, s2: &mut f32) -> (f32, f32, f32) {
    let a1 = 1.0_f32 / (1.0_f32 + g * (g + r2));
    let v1_raw = a1 * (*s1 + g * (x - *s2));
    let v1 = if r2 < 0.12_f32 {
        1.5_f32 * fast_tanh(v1_raw * (1.0_f32 / 1.5_f32))
    } else {
        v1_raw
    };
    let v2 = *s2 + g * v1;
    let hp = x - r2 * v1 - v2;
    *s1 = flush_denormal(2.0_f32 * v1 - *s1);
    *s2 = flush_denormal(2.0_f32 * v2 - *s2);
    (v2, v1, hp)
}

#[inline(always)]
fn zdf_4pole_lp(
    u_in: f32,
    g: f32,
    k: f32,
    passband_comp: f32,
    stage_sat: bool,
    z: &mut [f32],
) -> f32 {
    let g1 = g / (1.0_f32 + g);
    let inv_1pg = 1.0_f32 / (1.0_f32 + g);
    let g2 = g1 * g1;
    let g3 = g2 * g1;
    let g4 = g2 * g2;

    let cap_sum = (g3 * z[0] + g2 * z[1] + g1 * z[2] + z[3]) * inv_1pg;
    let u = (u_in * (1.0_f32 + passband_comp * k) - k * fast_tanh(cap_sum)) / (1.0_f32 + k * g4);

    let mut x = if stage_sat { fast_tanh(u) } else { u };
    let mut i = 0;
    while i < 4 {
        let v = (x - z[i]) * g1;
        let y = v + z[i];
        z[i] = flush_denormal(y + v);
        x = if stage_sat && i < 3 {
            1.25_f32 * fast_tanh(y * 0.8_f32)
        } else {
            y
        };
        i += 1;
    }
    x
}

impl<const COMB_LEN: usize> IonFilterState<COMB_LEN> {
    #[inline]
    pub fn reset(&mut self) {
        self.z = [0.0_f32; 16];
        self.comb_damp_z = 0.0_f32;
        self.comb_write = 0;
        let mut i = 0;
        while i < COMB_LEN {
            self.comb_buf[i] = 0.0_f32;
            i += 1;
        }
    }

    #[inline(always)]
    fn read_comb_interp(&self, delay_samples: f32) -> f32 {
        let len = COMB_LEN as i32;
        let max_d = (COMB_LEN - 3) as f32;
        let d = clamp_f32(delay_samples, 1.5_f32, max_d);
        let d_int = d as i32;
        let frac = d - (d_int as f32);
        let mut idx0 = (self.comb_write as i32) - d_int;
        while idx0 < 0 {
            idx0 += len;
        }
        let idx1 = if idx0 == 0 { len - 1 } else { idx0 - 1 };
        let y0 = self.comb_buf[idx0 as usize];
        let y1 = self.comb_buf[idx1 as usize];
        y0 + frac * (y1 - y0)
    }

    pub fn tick_filter(
        &mut self,
        input: f32,
        kind: IonFilterType,
        cutoff_hz: f32,
        resonance: f32,
        sample_rate: f32,
        inv_sr: f32,
    ) -> f32 {
        let kind_u8 = kind as u8;
        if kind_u8 != self.last_kind {
            self.z = [0.0_f32; 16];
            self.comb_damp_z = 0.0_f32;
            if kind_u8 >= (IonFilterType::Comb1 as u8) && kind_u8 <= (IonFilterType::Comb4 as u8) {
                let mut i = 0;
                while i < COMB_LEN {
                    self.comb_buf[i] = 0.0_f32;
                    i += 1;
                }
                self.comb_write = 0;
            }
            self.last_kind = kind_u8;
        }

        if kind == IonFilterType::Bypass {
            return input;
        }

        let fc = clamp_f32(cutoff_hz, 20.0_f32, 0.465_f32 * sample_rate);
        let res = clamp_f32(resonance, 0.0_f32, 1.0_f32);

        match kind {
            IonFilterType::Bypass => input,
            IonFilterType::Mg4PoleLp => {
                zdf_4pole_lp(input, tpt_g(fc, inv_sr), 4.25_f32 * res, 0.15_f32, true, &mut self.z[0..4])
            }
            IonFilterType::Ob2PoleLp => {
                let g = tpt_g(fc, inv_sr);
                let r2 = 2.0_f32 * (1.0_f32 - 0.985_f32 * res);
                let x = 1.15_f32 * fast_tanh(input * 0.87_f32);
                let (mut s0, mut s1) = (self.z[0], self.z[1]);
                let (lp, _, _) = svf_step(x, g, r2, &mut s0, &mut s1);
                self.z[0] = s0;
                self.z[1] = s1;
                lp
            }
            IonFilterType::Ob2PoleBp => {
                let g = tpt_g(fc, inv_sr);
                let r2 = 2.0_f32 * (1.0_f32 - 0.985_f32 * res);
                let (mut s0, mut s1) = (self.z[0], self.z[1]);
                let (_, bp, _) = svf_step(input, g, r2, &mut s0, &mut s1);
                self.z[0] = s0;
                self.z[1] = s1;
                bp * (0.65_f32 + 0.55_f32 * r2)
            }
            IonFilterType::Ob2PoleHp => {
                let g = tpt_g(fc, inv_sr);
                let r2 = 2.0_f32 * (1.0_f32 - 0.985_f32 * res);
                let (mut s0, mut s1) = (self.z[0], self.z[1]);
                let (_, _, hp) = svf_step(input, g, r2, &mut s0, &mut s1);
                self.z[0] = s0;
                self.z[1] = s1;
                hp
            }
            IonFilterType::Rp4PoleLp => {
                let driven = fast_tanh(input * 1.45_f32 + 0.09_f32) - 0.089_75_f32;
                zdf_4pole_lp(driven, tpt_g(fc, inv_sr), 4.10_f32 * res, 0.30_f32, false, &mut self.z[0..4])
            }
            IonFilterType::Tb3PoleLp => {
                let g = tpt_g(fc, inv_sr);
                let g_first = clamp_f32(2.0_f32 * g, 0.000_4_f32, 8.0_f32);
                let a0 = g_first / (1.0_f32 + g_first);
                let a = g / (1.0_f32 + g);
                let inv_1pg = 1.0_f32 / (1.0_f32 + g);

                let hp_g = tpt_g(95.0_f32, inv_sr);
                let hp_a = hp_g / (1.0_f32 + hp_g);
                let cap_est = (a * a * self.z[1] + a * self.z[2] + self.z[3]) * inv_1pg - self.z[4];

                let k = 6.2_f32 * res * res * (0.35_f32 + 0.65_f32 * res);
                let u = (input - k * fast_tanh(cap_est * 1.15_f32)) / (1.0_f32 + k * a0 * a * a * a);

                let v0 = (u - self.z[0]) * a0;
                let y0 = v0 + self.z[0];
                self.z[0] = flush_denormal(y0 + v0);

                let mut x = y0;
                let mut st = 1;
                while st < 4 {
                    let v = (x - self.z[st]) * a;
                    let y = v + self.z[st];
                    self.z[st] = flush_denormal(y + v);
                    x = y;
                    st += 1;
                }
                let fb_lp_v = (x - self.z[4]) * hp_a;
                let fb_lp = fb_lp_v + self.z[4];
                self.z[4] = flush_denormal(fb_lp + fb_lp_v);
                x * (1.0_f32 + 0.22_f32 * k)
            }
            IonFilterType::Jp4PoleLp => {
                zdf_4pole_lp(input, tpt_g(fc, inv_sr), 3.85_f32 * res, 0.55_f32, false, &mut self.z[0..4])
            }
            IonFilterType::EightPoleLp => {
                let g = tpt_g(fc, inv_sr);
                let y1 = zdf_4pole_lp(input, g, 0.35_f32 * res, 0.25_f32, false, &mut self.z[0..4]);
                zdf_4pole_lp(y1, g, 3.90_f32 * res, 0.35_f32, true, &mut self.z[4..8])
            }
            IonFilterType::Op4PoleHp => {
                let g = tpt_g(fc, inv_sr);
                let r2_b = 2.0_f32 * (1.0_f32 - 0.985_f32 * res);
                let (mut s0, mut s1, mut s2, mut s3) = (self.z[0], self.z[1], self.z[2], self.z[3]);
                let (_, _, hp1) = svf_step(input, g, 1.414_213_5_f32, &mut s0, &mut s1);
                let (_, _, hp2) = svf_step(hp1, g, r2_b, &mut s2, &mut s3);
                self.z[0] = s0;
                self.z[1] = s1;
                self.z[2] = s2;
                self.z[3] = s3;
                hp2
            }
            IonFilterType::OctaveDualBp => {
                let fc2 = clamp_f32(fc * 2.0_f32, 40.0_f32, 0.465_f32 * sample_rate);
                let g1 = tpt_g(fc, inv_sr);
                let g2 = tpt_g(fc2, inv_sr);
                let r2 = 2.0_f32 * (0.75_f32 - 0.72_f32 * res);
                let (mut s0, mut s1, mut s2, mut s3) = (self.z[0], self.z[1], self.z[2], self.z[3]);
                let (_, bp1, _) = svf_step(input, g1, r2, &mut s0, &mut s1);
                let (_, bp2, _) = svf_step(input, g2, r2, &mut s2, &mut s3);
                self.z[0] = s0;
                self.z[1] = s1;
                self.z[2] = s2;
                self.z[3] = s3;
                0.65_f32 * (bp1 + bp2) * (0.55_f32 + 0.65_f32 * r2)
            }
            IonFilterType::SixPoleBp => {
                let g = tpt_g(fc, inv_sr);
                let r2 = 2.0_f32 * (0.85_f32 - 0.80_f32 * res);
                let norm = 0.72_f32 + 0.55_f32 * r2;
                let mut x = input;
                let mut stage = 0;
                while stage < 3 {
                    let base = stage * 2;
                    let (mut s0, mut s1) = (self.z[base], self.z[base + 1]);
                    let (_, bp, _) = svf_step(x, g, r2, &mut s0, &mut s1);
                    self.z[base] = s0;
                    self.z[base + 1] = s1;
                    x = bp * norm;
                    stage += 1;
                }
                x
            }
            IonFilterType::PhaseWarp => {
                let g = tpt_g(fc, inv_sr);
                let a1 = g / (1.0_f32 + g);
                let mut x = fast_tanh(input - 0.88_f32 * res * self.z[8]);
                let mut st = 0;
                while st < 8 {
                    let v = (x - self.z[st]) * a1;
                    let lp = v + self.z[st];
                    self.z[st] = flush_denormal(lp + v);
                    x = 2.0_f32 * lp - x;
                    st += 1;
                }
                self.z[8] = flush_denormal(x);
                0.5_f32 * (input + x)
            }
            IonFilterType::Comb1
            | IonFilterType::Comb2
            | IonFilterType::Comb3
            | IonFilterType::Comb4 => {
                let delay_main = sample_rate / fc;
                let raw_tap = 0.80_f32 * self.read_comb_interp(delay_main)
                    + 0.20_f32 * self.read_comb_interp(delay_main * 0.618_034_f32);
                let ap_c = 0.42_f32;
                let disp = ap_c * raw_tap + self.z[0] - ap_c * self.z[1];
                self.z[0] = flush_denormal(raw_tap);
                self.z[1] = flush_denormal(disp);

                let loop_sig = if kind == IonFilterType::Comb2 || kind == IonFilterType::Comb4 {
                    self.comb_damp_z = flush_denormal(self.comb_damp_z + 0.46_f32 * (disp - self.comb_damp_z));
                    self.comb_damp_z
                } else {
                    disp
                };
                let sign = if kind == IonFilterType::Comb3 || kind == IonFilterType::Comb4 {
                    -1.0_f32
                } else {
                    1.0_f32
                };
                let write_val = fast_tanh(input + sign * (0.15_f32 + 0.835_f32 * res) * loop_sig);
                let w = self.comb_write as usize;
                self.comb_buf[w] = flush_denormal(write_val);
                self.comb_write = if w + 1 >= COMB_LEN { 0 } else { (w + 1) as u16 };
                0.55_f32 * input + 0.65_f32 * loop_sig
            }
            IonFilterType::VocalFormant1 | IonFilterType::VocalFormant2 => {
                let morph = clamp_f32((fast_log2_pos(fc) - 6.781_36_f32) * (1.0_f32 / 6.0_f32), 0.0_f32, 1.0_f32);
                let (a_f, b_f, a_w, b_w) = if kind == IonFilterType::VocalFormant1 {
                    (
                        [730.0_f32, 1090.0_f32, 2440.0_f32],
                        [300.0_f32, 870.0_f32, 2240.0_f32],
                        [1.0_f32, 0.72_f32, 0.38_f32],
                        [1.0_f32, 0.52_f32, 0.26_f32],
                    )
                } else {
                    (
                        [450.0_f32, 800.0_f32, 2500.0_f32],
                        [270.0_f32, 2290.0_f32, 3010.0_f32],
                        [1.0_f32, 0.62_f32, 0.32_f32],
                        [1.0_f32, 0.78_f32, 0.46_f32],
                    )
                };
                let r2 = 2.0_f32 * (0.11_f32 - 0.082_f32 * res);
                let mut sum = 0.0_f32;
                let mut b = 0;
                while b < 3 {
                    let f_b = clamp_f32(a_f[b] + morph * (b_f[b] - a_f[b]), 60.0_f32, 0.46_f32 * sample_rate);
                    let w_b = a_w[b] + morph * (b_w[b] - a_w[b]);
                    let idx = b * 2;
                    let (mut s0, mut s1) = (self.z[idx], self.z[idx + 1]);
                    let (_, bp, _) = svf_step(input, tpt_g(f_b, inv_sr), r2, &mut s0, &mut s1);
                    self.z[idx] = s0;
                    self.z[idx + 1] = s1;
                    sum += bp * w_b;
                    b += 1;
                }
                sum * (0.42_f32 + 1.15_f32 * r2)
            }
            IonFilterType::VocalFormant3 => {
                const VOWELS_HZ: [[f32; 5]; 5] = [
                    [300.0_f32, 870.0_f32, 2240.0_f32, 3200.0_f32, 4100.0_f32],
                    [450.0_f32, 800.0_f32, 2500.0_f32, 3300.0_f32, 4150.0_f32],
                    [730.0_f32, 1090.0_f32, 2440.0_f32, 3400.0_f32, 4200.0_f32],
                    [530.0_f32, 1840.0_f32, 2480.0_f32, 3500.0_f32, 4300.0_f32],
                    [270.0_f32, 2290.0_f32, 3010.0_f32, 3600.0_f32, 4400.0_f32],
                ];
                const WEIGHTS: [f32; 5] = [1.0_f32, 0.72_f32, 0.42_f32, 0.26_f32, 0.15_f32];
                let pos = clamp_f32((fast_log2_pos(fc) - 6.781_36_f32) * (4.0_f32 / 6.0_f32), 0.0_f32, 3.999_f32);
                let seg = pos as usize;
                let frac = pos - (seg as f32);
                let r2 = 2.0_f32 * (0.10_f32 - 0.075_f32 * res);
                let mut sum = 0.0_f32;
                let mut b = 0;
                while b < 5 {
                    let f0 = VOWELS_HZ[seg][b];
                    let f1 = VOWELS_HZ[seg + 1][b];
                    let f_b = clamp_f32(f0 + frac * (f1 - f0), 60.0_f32, 0.46_f32 * sample_rate);
                    let idx = b * 2;
                    let (mut s0, mut s1) = (self.z[idx], self.z[idx + 1]);
                    let (_, bp, _) = svf_step(input, tpt_g(f_b, inv_sr), r2, &mut s0, &mut s1);
                    self.z[idx] = s0;
                    self.z[idx + 1] = s1;
                    sum += bp * WEIGHTS[b];
                    b += 1;
                }
                sum * (0.36_f32 + 1.05_f32 * r2)
            }
            IonFilterType::BandLimit => {
                let half_bw_oct = 3.5_f32 * (1.0_f32 - 0.93_f32 * res);
                let fc_hp = clamp_f32(fc * fast_exp2(-half_bw_oct), 20.0_f32, 0.46_f32 * sample_rate);
                let fc_lp = clamp_f32(fc * fast_exp2(half_bw_oct), 25.0_f32, 0.465_f32 * sample_rate);
                let r2 = 1.414_213_5_f32 - 0.65_f32 * res;
                let (mut s0, mut s1, mut s2, mut s3) = (self.z[0], self.z[1], self.z[2], self.z[3]);
                let (_, _, hp) = svf_step(input, tpt_g(fc_hp, inv_sr), r2, &mut s0, &mut s1);
                let (lp, _, _) = svf_step(hp, tpt_g(fc_lp, inv_sr), r2, &mut s2, &mut s3);
                self.z[0] = s0;
                self.z[1] = s1;
                self.z[2] = s2;
                self.z[3] = s3;
                lp
            }
        }
    }
}

// ============================================================================
// 7. Complete Voice Pipeline (Envs + LFOs + S&H + 12-Slot Matrix + Oscs + VCFs)
// ============================================================================

#[derive(Clone, Copy, Debug)]
pub struct IonMixFilterMods {
    pub ext_in: f32,
    pub voice_pitch_voct: f32,
    pub filter_env: f32,
    pub amp_env: f32,
    pub pre_level: [f32; 6],
    pub pre_f1_f2_bal: [f32; 6],
    pub series_routing: f32,
    pub cutoff_mod_oct: [f32; 2],
    pub res_mod: [f32; 2],
    pub post_level: [f32; 3],
    pub post_pan: [f32; 3],
    pub amp_mod_scale: f32,
}

/// Output of one voice sample including any part-level modulations accumulated from the matrix.
#[derive(Clone, Copy, Debug)]
pub struct IonVoiceOut {
    pub left: f32,
    pub right: f32,
    pub drive_mod: f32,
    pub fx1_mix_mod: f32,
}

#[inline]
pub fn step_voice_noise(rng: &mut u32, pink_b: &mut [f32; 3], is_pink: bool) -> f32 {
    let white = xorshift32_bipolar(rng);
    if !is_pink {
        return white;
    }
    pink_b[0] = flush_denormal(0.997_65_f32 * pink_b[0] + white * 0.099_046_f32);
    pink_b[1] = flush_denormal(0.963_00_f32 * pink_b[1] + white * 0.296_516_4_f32);
    pink_b[2] = flush_denormal(0.570_00_f32 * pink_b[2] + white * 1.052_691_3_f32);
    clamp_f32((pink_b[0] + pink_b[1] + pink_b[2] + white * 0.184_8_f32) * 0.22_f32, -1.25_f32, 1.25_f32)
}

#[inline]
pub fn resolve_dual_filter_cutoffs(
    filters: &[IonFilterParams; 2],
    voice_pitch_voct: f32,
    filter_env: f32,
    cutoff_mod_oct: &[f32; 2],
    sample_rate: f32,
) -> (f32, f32) {
    const ENV_FULL_OCT: f32 = 7.0_f32;
    let nyq_cap = 0.465_f32 * sample_rate;
    let f1_oct = filters[0].keytrack * voice_pitch_voct
        + filters[0].env_amt * filter_env * ENV_FULL_OCT
        + cutoff_mod_oct[0];
    let fc1 = clamp_f32(filters[0].cutoff_hz * fast_exp2(f1_oct), 20.0_f32, nyq_cap);

    let fc2 = if filters[1].offset_link {
        let off_oct = clamp_f32(filters[1].cutoff_hz, -4.0_f32, 4.0_f32)
            + filters[1].env_amt * filter_env * ENV_FULL_OCT
            + cutoff_mod_oct[1];
        clamp_f32(fc1 * fast_exp2(off_oct), 20.0_f32, nyq_cap)
    } else {
        let f2_oct = filters[1].keytrack * voice_pitch_voct
            + filters[1].env_amt * filter_env * ENV_FULL_OCT
            + cutoff_mod_oct[1];
        clamp_f32(filters[1].cutoff_hz * fast_exp2(f2_oct), 20.0_f32, nyq_cap)
    };
    (fc1, fc2)
}

impl<const COMB_LEN: usize> IonVoice<COMB_LEN> {
    pub fn trigger_note_on(&mut self, part_idx: u8, note: u8, velocity: f32, prog: &IonProgram) {
        let was_active = self.active && self.envs[0].stage != 0;
        let target_voct = ((note as i32 - 60) as f32) * (1.0_f32 / 12.0_f32);
        if !was_active || prog.porta_time_s <= 0.000_5_f32 || (prog.porta_legato && !self.envs[0].gate) {
            self.note_pitch_voct = target_voct;
        }
        self.target_pitch_voct = target_voct;
        self.note = note;
        self.part_idx = part_idx;
        self.velocity = clamp_f32(velocity, 0.0_f32, 1.0_f32);
        self.rel_velocity = 0.0_f32;
        self.age_ticks = 0;
        self.active = true;
        self.voice_rand_q7 = (xorshift32_bipolar(&mut self.noise_rng) * 127.0_f32) as i8;

        let mut e = 0;
        while e < 3 {
            self.envs[e].trigger_on(was_active, prog.envs[e].legato_reset);
            e += 1;
        }
        if prog.lfos[0].key_reset {
            self.lfo_phase[0] = 0.0_f32;
        }
        if prog.lfos[1].key_reset {
            self.lfo_phase[1] = 0.0_f32;
        }
        if prog.sh_reset {
            self.sh_phase = 1.0_f32;
        }
    }

    pub fn trigger_note_off(&mut self, rel_velocity: f32, prog: &IonProgram) {
        self.rel_velocity = clamp_f32(rel_velocity, 0.0_f32, 1.0_f32);
        let mut e = 0;
        while e < 3 {
            self.envs[e].trigger_off(prog.envs[e].free_run);
            e += 1;
        }
    }

    pub fn tick_oscillators(
        &mut self,
        params: &[IonOscParams; 3],
        sync_mode: IonSyncMode,
        fm_alg: IonFmAlg,
        mods: &IonOscModInputs,
        inv_sr: f32,
    ) -> IonOscBankOut {
        let fm_amt = clamp_f32(mods.fm_amt, 0.0_f32, 1.0_f32);
        let mut base_oct = [0.0_f32; 3];
        let mut shapes = [0.0_f32; 3];
        let mut i = 0;
        while i < 3 {
            let p = &params[i];
            let semi = (p.octave as f32) * 12.0_f32 + (p.semitone as f32) + p.fine_cents * 0.01_f32;
            let pw = if p.pitch_wheel_enable { mods.pitch_wheel_oct } else { 0.0_f32 };
            let drift = self.oscs[i].step_drift_oct(mods.analog_drift, inv_sr);
            base_oct[i] = self.note_pitch_voct
                + semi * (1.0_f32 / 12.0_f32)
                + pw
                + mods.osc_pitch_mod_oct[i]
                + drift;
            shapes[i] = clamp_f32(p.shape + mods.osc_shape_mod[i], -1.0_f32, 1.0_f32);
            i += 1;
        }

        let prev_p2 = self.oscs[1].phase;
        let prev_d2 = if self.oscs[1].soft_dir >= 0.0_f32 { 1.0_f32 } else { -1.0_f32 };
        let prev_p3 = self.oscs[2].phase;
        let prev_d3 = if self.oscs[2].soft_dir >= 0.0_f32 { 1.0_f32 } else { -1.0_f32 };

        let dt_3 = clamp_f32(C4_HZ * fast_exp2(base_oct[2]) * inv_sr, 0.0_f32, 0.49_f32);
        self.oscs[2].phase = wrap_unit(prev_p3 + prev_d3 * dt_3);
        let mut out_3 = render_ion_wave(params[2].wave, self.oscs[2].phase, dt_3, shapes[2]);

        let exp_2 = if fm_alg == IonFmAlg::Exp3To2To1 { out_3 * (fm_amt * EXP_FM_MAX_OCT) } else { 0.0_f32 };
        let dt_2 = clamp_f32(C4_HZ * fast_exp2(base_oct[1] + exp_2) * inv_sr, 0.0_f32, 0.49_f32);
        self.oscs[1].phase = wrap_unit(prev_p2 + prev_d2 * dt_2);
        let pm_2 = if fm_alg == IonFmAlg::Lin3To2To1 { out_3 * (fm_amt * LIN_FM_MAX_TURNS) } else { 0.0_f32 };
        let mut out_2 = render_ion_wave(params[1].wave, wrap_unit(self.oscs[1].phase + pm_2), dt_2, shapes[1]);

        let exp_1 = match fm_alg {
            IonFmAlg::Exp2To1 | IonFmAlg::Exp3To2To1 => out_2 * (fm_amt * EXP_FM_MAX_OCT),
            _ => 0.0_f32,
        };
        let dt_1 = clamp_f32(C4_HZ * fast_exp2(base_oct[0] + exp_1) * inv_sr, 0.0_f32, 0.49_f32);
        let raw_p1 = self.oscs[0].phase + dt_1;
        let master_wrapped = raw_p1 >= 1.0_f32;
        self.oscs[0].phase = wrap_unit(raw_p1);

        if master_wrapped && sync_mode != IonSyncMode::Off && dt_1 > 1.0e-7_f32 {
            let frac = clamp_f32((raw_p1 - 1.0_f32) / dt_1, 0.0_f32, 1.0_f32);
            let pre_frac = 1.0_f32 - frac;
            match sync_mode {
                IonSyncMode::Hard2To1 | IonSyncMode::Hard2And3To1 => {
                    if sync_mode == IonSyncMode::Hard2And3To1 {
                        let pre_3 = render_ion_wave(params[2].wave, wrap_unit(prev_p3 + pre_frac * dt_3), dt_3, shapes[2]);
                        self.oscs[2].soft_dir = 1.0_f32;
                        self.oscs[2].phase = wrap_unit(frac * dt_3);
                        let post_3 = render_ion_wave(params[2].wave, self.oscs[2].phase, dt_3, shapes[2]);
                        let zero_3 = render_ion_wave(params[2].wave, 0.0_f32, dt_3, shapes[2]);
                        out_3 = post_3 - (zero_3 - pre_3) * poly_blep_post_sync(frac);
                    }
                    let pm_2_sync = if fm_alg == IonFmAlg::Lin3To2To1 { out_3 * (fm_amt * LIN_FM_MAX_TURNS) } else { 0.0_f32 };
                    let pre_2 = render_ion_wave(params[1].wave, wrap_unit(prev_p2 + pre_frac * dt_2 + pm_2_sync), dt_2, shapes[1]);
                    self.oscs[1].soft_dir = 1.0_f32;
                    self.oscs[1].phase = wrap_unit(frac * dt_2);
                    let post_2 = render_ion_wave(params[1].wave, wrap_unit(self.oscs[1].phase + pm_2_sync), dt_2, shapes[1]);
                    let zero_2 = render_ion_wave(params[1].wave, wrap_unit(pm_2_sync), dt_2, shapes[1]);
                    out_2 = post_2 - (zero_2 - pre_2) * poly_blep_post_sync(frac);
                }
                IonSyncMode::Soft2To1 | IonSyncMode::Soft2And3To1 => {
                    if sync_mode == IonSyncMode::Soft2And3To1 {
                        let turn_3 = wrap_unit(prev_p3 + pre_frac * prev_d3 * dt_3);
                        let new_d3 = -prev_d3;
                        self.oscs[2].soft_dir = new_d3;
                        self.oscs[2].phase = wrap_unit(turn_3 + frac * new_d3 * dt_3);
                        out_3 = render_ion_wave(params[2].wave, self.oscs[2].phase, dt_3, shapes[2]);
                    }
                    let turn_2 = wrap_unit(prev_p2 + pre_frac * prev_d2 * dt_2);
                    let new_d2 = -prev_d2;
                    self.oscs[1].soft_dir = new_d2;
                    self.oscs[1].phase = wrap_unit(turn_2 + frac * new_d2 * dt_2);
                    let pm_2_sync = if fm_alg == IonFmAlg::Lin3To2To1 { out_3 * (fm_amt * LIN_FM_MAX_TURNS) } else { 0.0_f32 };
                    out_2 = render_ion_wave(params[1].wave, wrap_unit(self.oscs[1].phase + pm_2_sync), dt_2, shapes[1]);
                }
                IonSyncMode::Off => {}
            }
        }

        let pm_1 = match fm_alg {
            IonFmAlg::Lin2To1 | IonFmAlg::Lin3To2To1 => out_2 * (fm_amt * LIN_FM_MAX_TURNS),
            IonFmAlg::Lin2And3To1 => 0.5_f32 * (out_2 + out_3) * (fm_amt * LIN_FM_MAX_TURNS),
            _ => 0.0_f32,
        };
        let out_1 = render_ion_wave(params[0].wave, wrap_unit(self.oscs[0].phase + pm_1), dt_1, shapes[0]);
        self.oscs[0].last_out = out_1;
        self.oscs[1].last_out = out_2;
        self.oscs[2].last_out = out_3;

        IonOscBankOut {
            osc1: out_1,
            osc2: out_2,
            osc3: out_3,
            ring_mod: out_1 * out_2,
        }
    }

    pub fn tick_mix_and_filters(
        &mut self,
        osc_out: &IonOscBankOut,
        noise_pink: bool,
        filter_params: &[IonFilterParams; 2],
        post_polarity_inv: &[bool; 2],
        unfiltered_src: IonUnfilteredSrc,
        mods: &IonMixFilterMods,
        sample_rate: f32,
        inv_sr: f32,
    ) -> (f32, f32) {
        let noise = step_voice_noise(&mut self.noise_rng, &mut self.noise_pink_b, noise_pink);
        let sources = [osc_out.osc1, osc_out.osc2, osc_out.osc3, osc_out.ring_mod, noise, mods.ext_in];
        let mut f1_pre_mix = 0.0_f32;
        let mut f2_pre_mix = 0.0_f32;
        let mut idx = 0;
        while idx < 5 {
            let lvl = clamp_f32(mods.pre_level[idx], 0.0_f32, 1.0_f32);
            let bal = clamp_f32(mods.pre_f1_f2_bal[idx], -1.0_f32, 1.0_f32);
            let sig = sources[idx] * lvl;
            f1_pre_mix += sig * (0.5_f32 * (1.0_f32 - bal));
            f2_pre_mix += sig * (0.5_f32 * (1.0_f32 + bal));
            idx += 1;
        }
        {
            let ext_sig = sources[5] * clamp_f32(mods.pre_level[5], 0.0_f32, 1.0_f32);
            let ext_bal = clamp_f32(mods.pre_f1_f2_bal[5], -1.0_f32, 1.0_f32);
            f1_pre_mix += ext_sig * clamp_f32(1.0_f32 - ext_bal, 0.0_f32, 1.0_f32);
            f2_pre_mix += ext_sig * clamp_f32(1.0_f32 + ext_bal, 0.0_f32, 1.0_f32);
        }

        let (fc1, fc2) = resolve_dual_filter_cutoffs(
            filter_params,
            mods.voice_pitch_voct,
            mods.filter_env,
            &mods.cutoff_mod_oct,
            sample_rate,
        );
        let res1 = clamp_f32(filter_params[0].resonance + mods.res_mod[0], 0.0_f32, 1.0_f32);
        let res2 = clamp_f32(filter_params[1].resonance + mods.res_mod[1], 0.0_f32, 1.0_f32);

        let f1_raw = self.filters[0].tick_filter(f1_pre_mix, filter_params[0].kind, fc1, res1, sample_rate, inv_sr);
        let f2_in = f2_pre_mix + clamp_f32(mods.series_routing, 0.0_f32, 1.0_f32) * f1_raw;
        let f2_raw = self.filters[1].tick_filter(f2_in, filter_params[1].kind, fc2, res2, sample_rate, inv_sr);

        let f1_post = if post_polarity_inv[0] { -f1_raw } else { f1_raw };
        let f2_post = if post_polarity_inv[1] { -f2_raw } else { f2_raw };
        let unflt_sig = match unfiltered_src {
            IonUnfilteredSrc::Osc1 => osc_out.osc1,
            IonUnfilteredSrc::Osc2 => osc_out.osc2,
            IonUnfilteredSrc::Osc3 => osc_out.osc3,
            IonUnfilteredSrc::Filter1In => f1_pre_mix,
            IonUnfilteredSrc::Filter2In => f2_pre_mix,
            IonUnfilteredSrc::RingMod => osc_out.ring_mod,
            IonUnfilteredSrc::Noise => noise,
        };

        let ch_sigs = [f1_post, f2_post, unflt_sig];
        let mut sum_l = 0.0_f32;
        let mut sum_r = 0.0_f32;
        let mut c = 0;
        while c < 3 {
            let lvl = clamp_f32(mods.post_level[c], 0.0_f32, 1.0_f32);
            if lvl > 1.0e-6_f32 {
                let (gl, gr) = equal_power_pan(mods.post_pan[c]);
                let s = ch_sigs[c] * lvl;
                sum_l += s * gl;
                sum_r += s * gr;
            }
            c += 1;
        }

        let vca = clamp_f32(mods.amp_env, 0.0_f32, 1.5_f32) * clamp_f32(mods.amp_mod_scale, 0.0_f32, 2.0_f32);
        (flush_denormal(sum_l * vca), flush_denormal(sum_r * vca))
    }

    /// Full per-sample voice execution: Portamento -> 3x ADSSR -> 2x 1000 Hz Quadrature LFOs ->
    /// S&H -> 33-Point Tracking Generator -> 12-Slot Mod Matrix -> 3x Morph Oscs -> Dual 20-Mode VCF.
    pub fn tick_voice_full(
        &mut self,
        prog: &IonProgram,
        wheels: &[f32; 3],
        aftertouch: f32,
        midi_cc: &[u8; 120],
        ext_in: f32,
        unison_detune_oct: f32,
        sample_rate: f32,
        inv_sr: f32,
    ) -> IonVoiceOut {
        if !self.active {
            return IonVoiceOut { left: 0.0_f32, right: 0.0_f32, drive_mod: 0.0_f32, fx1_mix_mod: 0.0_f32 };
        }
        self.age_ticks = self.age_ticks.wrapping_add(1);

        // 1. Portamento pitch glide
        let porta_err = self.target_pitch_voct - self.note_pitch_voct;
        if prog.porta_time_s <= 0.000_5_f32 || abs_f32(porta_err) < 1.0e-6_f32 {
            self.note_pitch_voct = self.target_pitch_voct;
        } else {
            let glide_c = clamp_f32(4.0_f32 * inv_sr / prog.porta_time_s, 1.0e-6_f32, 1.0_f32);
            self.note_pitch_voct = flush_denormal(self.note_pitch_voct + glide_c * porta_err);
        }

        // 2. Step 3x 5-stage curved ADSSR Envelopes (`envs[1]` & `envs[2]` allow negative sustain)
        let e1 = self.envs[0].tick_adssr(&prog.envs[0], self.velocity, self.rel_velocity, false, inv_sr);
        let e2 = self.envs[1].tick_adssr(&prog.envs[1], self.velocity, self.rel_velocity, true, inv_sr);
        let e3 = self.envs[2].tick_adssr(&prog.envs[2], self.velocity, self.rel_velocity, true, inv_sr);
        if self.envs[0].stage == 0 {
            self.active = false;
            return IonVoiceOut { left: 0.0_f32, right: 0.0_f32, drive_mod: 0.0_f32, fx1_mix_mod: 0.0_f32 };
        }

        // 3. Step 2x 1000 Hz Quadrature LFOs (`M1` wheel scales depth when `m1_slider_amt > 0`)
        let m1 = clamp_f32(wheels[1], 0.0_f32, 1.0_f32);
        let mut lfo_waves = [[0.0_f32; 8]; 2];
        let mut l = 0;
        while l < 2 {
            let rate = clamp_f32(prog.lfos[l].rate_hz, 0.01_f32, 1000.0_f32);
            self.lfo_phase[l] = wrap_unit(self.lfo_phase[l] + rate * inv_sr);
            let m1_amt = clamp_f32(prog.lfos[l].m1_slider_amt, 0.0_f32, 1.0_f32);
            let depth = (1.0_f32 - m1_amt) + m1_amt * m1;
            lfo_waves[l] = eval_lfo_quadrature_8(self.lfo_phase[l], depth);
            l += 1;
        }

        // 4. Populate the 37 internal modulation sources -> evaluate S&H and 33-point Tracking Gen
        let mut srcs = [0.0_f32; 37];
        srcs[mod_src::NOTE_ON_VEL as usize] = self.velocity;
        srcs[mod_src::RELEASE_VEL as usize] = self.rel_velocity;
        srcs[mod_src::KEY_TRACK as usize] = clamp_f32(self.note_pitch_voct * 0.25_f32, -1.0_f32, 1.0_f32);
        srcs[mod_src::M1_WHEEL as usize] = m1;
        srcs[mod_src::M2_WHEEL as usize] = clamp_f32(wheels[2], 0.0_f32, 1.0_f32);
        srcs[mod_src::PITCH_WHEEL as usize] = clamp_f32(wheels[0], -1.0_f32, 1.0_f32);
        srcs[mod_src::SUSTAIN_PEDAL as usize] = if midi_cc[63] >= 64 { 1.0_f32 } else { 0.0_f32 };
        srcs[mod_src::EXPRESSION_PEDAL as usize] = (midi_cc[10] as f32) * (1.0_f32 / 127.0_f32);
        srcs[mod_src::ENV1_AMP as usize] = e1;
        srcs[mod_src::ENV2_FILTER as usize] = e2;
        srcs[mod_src::ENV3_PITCH_MOD as usize] = e3;
        let mut q = 0;
        while q < 8 {
            srcs[(mod_src::LFO1_SINE as usize) + q] = lfo_waves[0][q];
            srcs[(mod_src::LFO2_SINE as usize) + q] = lfo_waves[1][q];
            q += 1;
        }
        srcs[mod_src::VOICE_RANDOM as usize] = (self.voice_rand_q7 as f32) * (1.0_f32 / 127.0_f32);
        srcs[mod_src::GLOBAL_RANDOM as usize] = xorshift32_bipolar(&mut self.noise_rng);
        srcs[mod_src::PORTA_LEVEL as usize] = clamp_f32(self.note_pitch_voct * 0.25_f32, -1.0_f32, 1.0_f32);
        srcs[mod_src::PORTA_EFFECT as usize] = clamp_f32(porta_err, -1.0_f32, 1.0_f32);
        srcs[mod_src::CHAN_AFTERTOUCH as usize] = clamp_f32(aftertouch, 0.0_f32, 1.0_f32);
        srcs[mod_src::POLY_AFTERTOUCH as usize] = clamp_f32(aftertouch, 0.0_f32, 1.0_f32);

        // Tracking Generator can warp any source; S&H can sample Tracking Generator or vice versa
        let tg_in = lookup_mod_source(prog.tracking.input_src, &srcs, midi_cc);
        srcs[mod_src::TRACKING_GEN as usize] = eval_tracking_gen(&prog.tracking, tg_in);

        let sh_rate = clamp_f32(prog.sh_rate_hz, 0.01_f32, 1000.0_f32);
        self.sh_phase += sh_rate * inv_sr;
        if self.sh_phase >= 1.0_f32 {
            self.sh_phase = wrap_unit(self.sh_phase);
            let sh_in = if prog.sh_input_src == 0 {
                srcs[mod_src::GLOBAL_RANDOM as usize]
            } else {
                lookup_mod_source(prog.sh_input_src, &srcs, midi_cc)
            };
            self.sh_held = sh_in;
        }
        if prog.sh_smooth <= 1.0e-4_f32 {
            self.sh_slewed = self.sh_held;
        } else {
            let slew_hz = 500.0_f32 * fast_exp2(-6.5_f32 * clamp_f32(prog.sh_smooth, 0.0_f32, 1.0_f32));
            let sc = clamp_f32(slew_hz * inv_sr, 0.000_05_f32, 1.0_f32);
            self.sh_slewed = flush_denormal(self.sh_slewed + sc * (self.sh_held - self.sh_slewed));
        }
        srcs[mod_src::SAMPLE_HOLD as usize] = self.sh_slewed;
        // Refresh Tracking Generator if its input was S&H
        if prog.tracking.input_src == mod_src::SAMPLE_HOLD {
            srcs[mod_src::TRACKING_GEN as usize] = eval_tracking_gen(&prog.tracking, self.sh_slewed);
        }

        // 5. Evaluate 12-Slot Modulation Matrix additively across all voice & part destinations
        let mut osc_mods = IonOscModInputs {
            pitch_wheel_oct: clamp_f32(wheels[0], -1.0_f32, 1.0_f32) * (2.0_f32 / 12.0_f32),
            osc_pitch_mod_oct: [unison_detune_oct; 3],
            osc_shape_mod: [0.0_f32; 3],
            fm_amt: prog.fm_amt,
            analog_drift: prog.analog_drift,
        };
        let mut mix_mods = IonMixFilterMods {
            ext_in,
            voice_pitch_voct: self.note_pitch_voct,
            filter_env: e2,
            amp_env: e1,
            pre_level: prog.pre_level,
            pre_f1_f2_bal: prog.pre_f1_f2_bal,
            series_routing: prog.series_routing,
            cutoff_mod_oct: [0.0_f32; 2],
            res_mod: [0.0_f32; 2],
            post_level: prog.post_level,
            post_pan: prog.post_pan,
            amp_mod_scale: 1.0_f32,
        };
        let mut drive_mod = 0.0_f32;
        let mut fx1_mix_mod = 0.0_f32;

        let mut slot_i = 0;
        while slot_i < 12 {
            let slot = &prog.mod_matrix[slot_i];
            if slot.dst != mod_dst::NONE && (slot.src != mod_src::NONE || abs_f32(slot.offset) > 1.0e-6_f32) {
                let s_val = lookup_mod_source(slot.src, &srcs, midi_cc);
                let amt = s_val * slot.level + slot.offset;
                match slot.dst {
                    mod_dst::VOICE_PITCH => {
                        osc_mods.osc_pitch_mod_oct[0] += amt * 4.0_f32;
                        osc_mods.osc_pitch_mod_oct[1] += amt * 4.0_f32;
                        osc_mods.osc_pitch_mod_oct[2] += amt * 4.0_f32;
                        mix_mods.voice_pitch_voct += amt * 4.0_f32;
                    }
                    mod_dst::OSC1_PITCH_FULL => osc_mods.osc_pitch_mod_oct[0] += amt * 4.0_f32,
                    mod_dst::OSC2_PITCH_FULL => osc_mods.osc_pitch_mod_oct[1] += amt * 4.0_f32,
                    mod_dst::OSC3_PITCH_FULL => osc_mods.osc_pitch_mod_oct[2] += amt * 4.0_f32,
                    mod_dst::OSC1_PITCH_NARROW => osc_mods.osc_pitch_mod_oct[0] += amt * (2.0_f32 / 12.0_f32),
                    mod_dst::OSC2_PITCH_NARROW => osc_mods.osc_pitch_mod_oct[1] += amt * (2.0_f32 / 12.0_f32),
                    mod_dst::OSC3_PITCH_NARROW => osc_mods.osc_pitch_mod_oct[2] += amt * (2.0_f32 / 12.0_f32),
                    mod_dst::OSC1_SHAPE => osc_mods.osc_shape_mod[0] += amt * 2.0_f32,
                    mod_dst::OSC2_SHAPE => osc_mods.osc_shape_mod[1] += amt * 2.0_f32,
                    mod_dst::OSC3_SHAPE => osc_mods.osc_shape_mod[2] += amt * 2.0_f32,
                    mod_dst::FM_LEVEL => osc_mods.fm_amt += amt,
                    mod_dst::PRE_OSC1_LVL..=mod_dst::PRE_EXT_LVL => {
                        mix_mods.pre_level[(slot.dst - mod_dst::PRE_OSC1_LVL) as usize] += amt;
                    }
                    mod_dst::PRE_OSC1_BAL..=mod_dst::PRE_EXT_BAL => {
                        mix_mods.pre_f1_f2_bal[(slot.dst - mod_dst::PRE_OSC1_BAL) as usize] += amt * 2.0_f32;
                    }
                    mod_dst::SERIES_F1_TO_F2 => mix_mods.series_routing += amt,
                    mod_dst::F1_CUTOFF => mix_mods.cutoff_mod_oct[0] += amt * 7.0_f32,
                    mod_dst::F1_RESONANCE => mix_mods.res_mod[0] += amt,
                    mod_dst::F2_CUTOFF => mix_mods.cutoff_mod_oct[1] += amt * 7.0_f32,
                    mod_dst::F2_RESONANCE => mix_mods.res_mod[1] += amt,
                    mod_dst::POST_F1_LVL..=mod_dst::POST_UNFLT_LVL => {
                        mix_mods.post_level[(slot.dst - mod_dst::POST_F1_LVL) as usize] += amt;
                    }
                    mod_dst::POST_F1_PAN..=mod_dst::POST_UNFLT_PAN => {
                        mix_mods.post_pan[(slot.dst - mod_dst::POST_F1_PAN) as usize] += amt * 2.0_f32;
                    }
                    mod_dst::VOICE_AMP_LVL => mix_mods.amp_mod_scale = clamp_f32(mix_mods.amp_mod_scale + amt, 0.0_f32, 2.0_f32),
                    mod_dst::DRIVE_LEVEL => drive_mod += amt,
                    mod_dst::FX1_MIX => fx1_mix_mod += amt,
                    _ => {}
                }
            }
            slot_i += 1;
        }

        // 6. Step 3x Morphing Oscillators -> Pre/Post-Filter Mix & Dual 20-Mode Filters
        let osc_out = self.tick_oscillators(&prog.oscs, prog.sync_mode, prog.fm_alg, &osc_mods, inv_sr);
        let (left, right) = self.tick_mix_and_filters(
            &osc_out,
            prog.noise_pink,
            &prog.filters,
            &prog.post_polarity_inv,
            prog.unfiltered_src,
            &mix_mods,
            sample_rate,
            inv_sr,
        );
        IonVoiceOut { left, right, drive_mod, fx1_mix_mod }
    }
}

// ============================================================================
// 8. Six-Mode Stereo Drive, 40-Band SoA Vocoder, Master FX1 & Master FX2
// ============================================================================

impl IonDriveState {
    #[inline(always)]
    fn step_dc_block(&mut self, in_l: f32, in_r: f32, pole: f32) -> (f32, f32) {
        let out_l = flush_denormal(in_l - self.dc_x1_l + pole * self.dc_y1_l);
        self.dc_x1_l = in_l;
        self.dc_y1_l = out_l;
        let out_r = flush_denormal(in_r - self.dc_x1_r + pole * self.dc_y1_r);
        self.dc_x1_r = in_r;
        self.dc_y1_r = out_r;
        (out_l, out_r)
    }

    pub fn tick_drive(
        &mut self,
        in_l: f32,
        in_r: f32,
        kind: IonDriveType,
        drive_level: f32,
        program_level: f32,
        inv_sr: f32,
    ) -> (f32, f32) {
        let drv = clamp_f32(drive_level, 0.0_f32, 1.0_f32);
        let prg = clamp_f32(program_level, 0.0_f32, 1.0_f32);
        let dc_pole = clamp_f32(1.0_f32 - 94.247_78_f32 * inv_sr, 0.985_f32, 0.999_5_f32);

        let (wet_l, wet_r) = match kind {
            IonDriveType::Bypass => {
                self.env_rms = flush_denormal(self.env_rms * 0.995_f32);
                let _ = self.step_dc_block(0.0_f32, 0.0_f32, dc_pole);
                (in_l, in_r)
            }
            IonDriveType::Compressor => {
                let peak = if abs_f32(in_l) > abs_f32(in_r) { abs_f32(in_l) } else { abs_f32(in_r) };
                let c_atk = clamp_f32(285.0_f32 * inv_sr, 0.000_5_f32, 0.25_f32);
                let c_rel = clamp_f32(11.0_f32 * inv_sr, 0.000_05_f32, 0.05_f32);
                let coeff = if peak > self.env_rms { c_atk } else { c_rel };
                self.env_rms = flush_denormal(self.env_rms + coeff * (peak - self.env_rms));
                let over = fast_log2_pos(self.env_rms + 1.0e-6_f32) - (-0.5_f32 - 3.0_f32 * drv);
                let gr_oct = if over > 0.0_f32 { -0.75_f32 * drv * over } else { 0.0_f32 };
                let gain = fast_exp2(gr_oct) * (1.0_f32 + 1.35_f32 * drv);
                (1.15_f32 * fast_tanh(in_l * gain * 0.87_f32), 1.15_f32 * fast_tanh(in_r * gain * 0.87_f32))
            }
            IonDriveType::RmsLimiter => {
                let pwr = 0.5_f32 * (in_l * in_l + in_r * in_r);
                let c_atk = clamp_f32(62.0_f32 * inv_sr, 0.000_2_f32, 0.1_f32);
                let c_rel = clamp_f32(7.5_f32 * inv_sr, 0.000_02_f32, 0.02_f32);
                let coeff = if pwr > self.env_rms { c_atk } else { c_rel };
                self.env_rms = flush_denormal(self.env_rms + coeff * (pwr - self.env_rms));
                let over = 0.5_f32 * fast_log2_pos(self.env_rms + 1.0e-10_f32) - (-0.35_f32 - 2.4_f32 * drv);
                let gr_oct = if over > 0.0_f32 { -0.916_7_f32 * over } else { 0.0_f32 };
                let gain = fast_exp2(gr_oct) * (1.0_f32 + 2.25_f32 * drv);
                (0.98_f32 * fast_tanh(in_l * gain), 0.98_f32 * fast_tanh(in_r * gain))
            }
            IonDriveType::TubeOverdrive => {
                let g = 1.0_f32 + 7.0_f32 * drv;
                let bias = 0.18_f32 * drv;
                let bias_dc = fast_tanh(bias);
                let comp = 1.0_f32 / (1.0_f32 + 0.55_f32 * drv);
                self.step_dc_block((fast_tanh(in_l * g + bias) - bias_dc) * comp, (fast_tanh(in_r * g + bias) - bias_dc) * comp, dc_pole)
            }
            IonDriveType::Distortion => {
                let g = 1.0_f32 + 18.0_f32 * drv * (0.35_f32 + 0.65_f32 * drv);
                let comp = 1.0_f32 / (1.0_f32 + 0.85_f32 * drv);
                let shape_ch = |x: f32| -> f32 {
                    let c = clamp_f32(x * g, -1.5_f32, 1.5_f32);
                    (c - 0.148_148_15_f32 * c * c * c) * comp
                };
                (shape_ch(in_l), shape_ch(in_r))
            }
            IonDriveType::TubeAmp => {
                let peak = 0.5_f32 * (abs_f32(in_l) + abs_f32(in_r));
                let sag_c = clamp_f32(22.0_f32 * inv_sr, 0.000_1_f32, 0.05_f32);
                self.env_rms = flush_denormal(self.env_rms + sag_c * (peak - self.env_rms));
                let sag_headroom = 1.0_f32 / (1.0_f32 + 0.45_f32 * drv * self.env_rms);
                let pre_g = 1.0_f32 + 9.5_f32 * drv;
                let pwr_g = 1.0_f32 + 2.4_f32 * drv;
                let bias = 0.22_f32 * drv;
                let bias_dc = fast_tanh(bias);
                let comp = 0.92_f32 / (1.0_f32 + 0.65_f32 * drv);
                let amp_ch = |x: f32| -> f32 {
                    let stg1 = fast_tanh(x * pre_g + bias) - bias_dc;
                    fast_tanh(stg1 * pwr_g * sag_headroom) * (comp / sag_headroom)
                };
                self.step_dc_block(amp_ch(in_l), amp_ch(in_r), dc_pole)
            }
            IonDriveType::FuzzPedal => {
                let g = 1.0_f32 + 34.0_f32 * drv * (0.25_f32 + 0.75_f32 * drv);
                let oct_bite = 0.42_f32 * drv;
                let comp = 0.88_f32 / (1.0_f32 + 0.75_f32 * drv);
                let fuzz_ch = |x: f32| -> f32 {
                    let sq = fast_tanh(x * g);
                    fast_tanh((sq + oct_bite * (sq * abs_f32(sq) - 0.35_f32)) * 1.85_f32) * comp
                };
                self.step_dc_block(fuzz_ch(in_l), fuzz_ch(in_r), dc_pole)
            }
        };
        (flush_denormal(wet_l * prg), flush_denormal(wet_r * prg))
    }
}

impl IonVocoder40 {
    pub fn init_filterbank(&mut self, sample_rate: f32) {
        let inv_sr = 1.0_f32 / sample_rate;
        let nyq_cap = 0.455_f32 * sample_rate;
        const SPAN_OCT: f32 = 7.129_283_f32;
        const Q: f32 = 7.5_f32;
        let mut k = 0;
        while k < 40 {
            let t = (k as f32) * (1.0_f32 / 39.0_f32);
            let fc = clamp_f32(80.0_f32 * fast_exp2(SPAN_OCT * t), 40.0_f32, nyq_cap);
            let turns = fc * inv_sr;
            let sin_w0 = fast_sin_turns(turns);
            let cos_w0 = fast_sin_turns(turns + 0.25_f32);
            let alpha = sin_w0 / (2.0_f32 * Q);
            let inv_a0 = 1.0_f32 / (1.0_f32 + alpha);
            self.b0[k] = alpha * inv_a0;
            self.a1[k] = (-2.0_f32 * cos_w0) * inv_a0;
            self.a2[k] = (1.0_f32 - alpha) * inv_a0;
            k += 1;
        }
    }

    pub fn tick_vocoder(
        &mut self,
        mod_in: f32,
        car_l: f32,
        car_r: f32,
        analysis_gain: f32,
        sibilance_boost: f32,
        decay: f32,
        band_shift: f32,
        analysis_mix: f32,
        inv_sr: f32,
    ) -> (f32, f32) {
        let sib = clamp_f32(sibilance_boost, 0.0_f32, 1.0_f32);
        let hp_c = clamp_f32(1.0_f32 - 20_106.0_f32 * inv_sr, 0.45_f32, 0.96_f32);
        let lp_est = flush_denormal(self.sibilance_hp_z[0] + (1.0_f32 - hp_c) * (mod_in - self.sibilance_hp_z[0]));
        self.sibilance_hp_z[0] = lp_est;
        let hp_comp = mod_in - lp_est;
        self.sibilance_hp_z[1] = flush_denormal(self.sibilance_hp_z[1] + 0.08_f32 * (abs_f32(hp_comp) - self.sibilance_hp_z[1]));

        let ana_x = (mod_in + (3.5_f32 * sib) * hp_comp) * clamp_f32(analysis_gain, 0.0_f32, 4.0_f32);
        let c_atk = clamp_f32(550.0_f32 * inv_sr, 0.001_f32, 0.35_f32);
        let rel_hz = 330.0_f32 * fast_exp2(-6.2_f32 * clamp_f32(decay, 0.0_f32, 1.0_f32));
        let c_rel = clamp_f32(rel_hz * inv_sr, 0.000_05_f32, 0.25_f32);

        let mut k = 0;
        while k < 40 {
            let (b0, a1, a2) = (self.b0[k], self.a1[k], self.a2[k]);
            let y1 = b0 * ana_x + self.ana_z1[k];
            self.ana_z1[k] = flush_denormal(self.ana_z2[k] - a1 * y1);
            self.ana_z2[k] = flush_denormal(-b0 * ana_x - a2 * y1);
            let y2 = b0 * y1 + self.ana_z3[k];
            self.ana_z3[k] = flush_denormal(self.ana_z4[k] - a1 * y2);
            self.ana_z4[k] = flush_denormal(-b0 * y1 - a2 * y2);

            let rect = abs_f32(y2);
            let prev_e = self.env[k];
            let c = if rect > prev_e { c_atk } else { c_rel };
            self.env[k] = flush_denormal(prev_e + c * (rect - prev_e));
            k += 1;
        }

        let shift_bands = clamp_f32(band_shift, -1.0_f32, 1.0_f32) * 14.0_f32;
        let mut sum_l = 0.0_f32;
        let mut sum_r = 0.0_f32;
        let mut b = 0;
        while b < 40 {
            let src_pos = (b as f32) - shift_bands;
            let env_gain = if src_pos >= 0.0_f32 && src_pos <= 39.0_f32 {
                let i0 = src_pos as usize;
                let frac = src_pos - (i0 as f32);
                let e0 = self.env[i0];
                let e1 = if i0 < 39 { self.env[i0 + 1] } else { e0 };
                e0 + frac * (e1 - e0)
            } else {
                0.0_f32
            };
            let (b0, a1, a2) = (self.b0[b], self.a1[b], self.a2[b]);
            let sl = b0 * car_l + self.syn_z1_l[b];
            self.syn_z1_l[b] = flush_denormal(self.syn_z2_l[b] - a1 * sl);
            self.syn_z2_l[b] = flush_denormal(-b0 * car_l - a2 * sl);
            let sr = b0 * car_r + self.syn_z1_r[b];
            self.syn_z1_r[b] = flush_denormal(self.syn_z2_r[b] - a1 * sr);
            self.syn_z2_r[b] = flush_denormal(-b0 * car_r - a2 * sr);
            sum_l += sl * env_gain;
            sum_r += sr * env_gain;
            b += 1;
        }

        let ana_bleed = clamp_f32(analysis_mix, 0.0_f32, 1.0_f32) * mod_in;
        (
            flush_denormal(fast_tanh(sum_l * 5.5_f32) + ana_bleed),
            flush_denormal(fast_tanh(sum_r * 5.5_f32) + ana_bleed),
        )
    }
}

impl IonFx1State {
    #[inline(always)]
    fn read_wet_interp(buf: &[f32; 4096], write_pos: u16, delay_samples: f32) -> f32 {
        let d = clamp_f32(delay_samples, 1.0_f32, 4093.0_f32);
        let d_i = d as usize;
        let frac = d - (d_i as f32);
        let i0 = ((write_pos as usize) + 4096 - d_i) & 4095;
        let i1 = (i0 + 4095) & 4095;
        buf[i0] + frac * (buf[i1] - buf[i0])
    }

    #[inline(always)]
    fn step_allpass_chain(x_in: f32, g: f32, stages: usize, z: &mut [f32; 12]) -> f32 {
        let a1 = g / (1.0_f32 + g);
        let mut x = x_in;
        let mut s = 0;
        while s < stages {
            let v = (x - z[s]) * a1;
            let lp = v + z[s];
            z[s] = flush_denormal(lp + v);
            x = 2.0_f32 * lp - x;
            s += 1;
        }
        x
    }

    pub fn tick_fx1(
        &mut self,
        synth_l: f32,
        synth_r: f32,
        ext_mod_mono: f32,
        kind: IonFx1Type,
        fx1_mix: f32,
        params: &[f32; 6],
        sample_rate: f32,
        inv_sr: f32,
    ) -> (f32, f32) {
        let mix = clamp_f32(fx1_mix, 0.0_f32, 1.0_f32);
        if kind == IonFx1Type::Bypass || mix <= 1.0e-6_f32 {
            return (synth_l, synth_r);
        }
        if kind == IonFx1Type::Vocoder40 {
            let (vl, vr) = self.vocoder.tick_vocoder(
                ext_mod_mono, synth_l, synth_r,
                params[0], params[1], params[2], params[3], params[4], inv_sr,
            );
            return (synth_l + mix * (vl - synth_l), synth_r + mix * (vr - synth_r));
        }

        let rate_hz = clamp_f32(params[0], 0.0_f32, 25.0_f32);
        let depth = clamp_f32(params[1], 0.0_f32, 1.0_f32);
        let fb = clamp_f32(params[2], -0.94_f32, 0.94_f32);
        let center = clamp_f32(params[3], 0.0_f32, 1.0_f32);
        let spread = clamp_f32(params[4], 0.0_f32, 1.0_f32) * 0.25_f32;

        self.lfo_phase = wrap_unit(self.lfo_phase + rate_hz * inv_sr);
        let lfo_l = fast_sin_turns(self.lfo_phase);
        let lfo_r = fast_sin_turns(self.lfo_phase + spread);
        let w_pos = self.write_pos;

        let (wet_l, wet_r, dry_ref_l, dry_ref_r) = match kind {
            IonFx1Type::Chorus => {
                let base_smp = (0.008_f32 + 0.010_f32 * center) * sample_rate;
                let mod_smp = 0.005_f32 * depth * sample_rate;
                let dl = Self::read_wet_interp(&self.wet_buf_l, w_pos, base_smp + lfo_l * mod_smp);
                let dr = Self::read_wet_interp(&self.wet_buf_r, w_pos, base_smp + lfo_r * mod_smp);
                let idx = w_pos as usize;
                self.wet_buf_l[idx] = flush_denormal(fast_tanh(synth_l + 0.35_f32 * fb * dl));
                self.wet_buf_r[idx] = flush_denormal(fast_tanh(synth_r + 0.35_f32 * fb * dr));
                self.write_pos = ((idx + 1) & 4095) as u16;
                (dl, dr, synth_l, synth_r)
            }
            IonFx1Type::ThetaFlanger => {
                let base_smp = (0.000_8_f32 + 0.004_5_f32 * center) * sample_rate;
                let mod_smp = 0.003_2_f32 * depth * sample_rate;
                let tap_l = Self::read_wet_interp(&self.wet_buf_l, w_pos, base_smp + lfo_l * mod_smp);
                let tap_r = Self::read_wet_interp(&self.wet_buf_r, w_pos, base_smp + lfo_r * mod_smp);
                let f_ap_l = 450.0_f32 * fast_exp2(2.2_f32 * (center + 0.6_f32 * depth * lfo_l));
                let f_ap_r = 450.0_f32 * fast_exp2(2.2_f32 * (center + 0.6_f32 * depth * lfo_r));
                let wl = Self::step_allpass_chain(tap_l, tpt_g(f_ap_l, inv_sr), 4, &mut self.phaser_ap_l);
                let wr = Self::step_allpass_chain(tap_r, tpt_g(f_ap_r, inv_sr), 4, &mut self.phaser_ap_r);
                let idx = w_pos as usize;
                self.wet_buf_l[idx] = flush_denormal(fast_tanh(synth_l + fb * wl));
                self.wet_buf_r[idx] = flush_denormal(fast_tanh(synth_r + fb * wr));
                self.write_pos = ((idx + 1) & 4095) as u16;
                (wl, wr, synth_l, synth_r)
            }
            IonFx1Type::ThruZeroFlanger => {
                const ZERO_SMP: usize = 192;
                let tzf_w = self.tzf_write_pos as usize;
                self.tzf_dry_l[tzf_w] = synth_l;
                self.tzf_dry_r[tzf_w] = synth_r;
                let dry_idx = (tzf_w + 512 - ZERO_SMP) & 511;
                let d_ref_l = self.tzf_dry_l[dry_idx];
                let d_ref_r = self.tzf_dry_r[dry_idx];
                self.tzf_write_pos = ((tzf_w + 1) & 511) as u16;

                let sweep = (ZERO_SMP as f32 - 24.0_f32) * depth;
                let delay_l = (ZERO_SMP as f32) + lfo_l * sweep;
                let delay_r = (ZERO_SMP as f32) + lfo_r * sweep;

                let idx = w_pos as usize;
                let prev_l = Self::read_wet_interp(&self.wet_buf_l, w_pos, ZERO_SMP as f32);
                let prev_r = Self::read_wet_interp(&self.wet_buf_r, w_pos, ZERO_SMP as f32);
                self.wet_buf_l[idx] = flush_denormal(synth_l + 1.25_f32 * fast_tanh(0.8_f32 * fb * prev_l));
                self.wet_buf_r[idx] = flush_denormal(synth_r + 1.25_f32 * fast_tanh(0.8_f32 * fb * prev_r));
                let next_w = ((idx + 1) & 4095) as u16;
                self.write_pos = next_w;

                let wl = -Self::read_wet_interp(&self.wet_buf_l, next_w, delay_l + 1.0_f32);
                let wr = -Self::read_wet_interp(&self.wet_buf_r, next_w, delay_r + 1.0_f32);
                (wl, wr, d_ref_l, d_ref_r)
            }
            IonFx1Type::SuperPhaser => {
                let f_l = 220.0_f32 * fast_exp2(3.6_f32 * (center + 0.5_f32 * depth * lfo_l));
                let f_r = 220.0_f32 * fast_exp2(3.6_f32 * (center + 0.5_f32 * depth * lfo_r));
                let in_l = fast_tanh(synth_l - fb * self.phaser_ap_l[11]);
                let in_r = fast_tanh(synth_r - fb * self.phaser_ap_r[11]);
                let yl = Self::step_allpass_chain(in_l, tpt_g(f_l, inv_sr), 10, &mut self.phaser_ap_l);
                let yr = Self::step_allpass_chain(in_r, tpt_g(f_r, inv_sr), 10, &mut self.phaser_ap_r);
                self.phaser_ap_l[11] = flush_denormal(yl);
                self.phaser_ap_r[11] = flush_denormal(yr);
                (yl, yr, synth_l, synth_r)
            }
            IonFx1Type::StringPhaser => {
                let ens_l = 0.75_f32 * lfo_l + 0.25_f32 * fast_sin_turns(3.0_f32 * self.lfo_phase);
                let ens_r = 0.75_f32 * lfo_r + 0.25_f32 * fast_sin_turns(3.0_f32 * self.lfo_phase + 0.25_f32);
                let f_l = 340.0_f32 * fast_exp2(2.6_f32 * (center + 0.5_f32 * depth * ens_l));
                let f_r = 340.0_f32 * fast_exp2(2.6_f32 * (center + 0.5_f32 * depth * ens_r));
                let in_l = fast_tanh(synth_l - 0.75_f32 * fb * self.phaser_ap_l[11]);
                let in_r = fast_tanh(synth_r - 0.75_f32 * fb * self.phaser_ap_r[11]);
                let yl = Self::step_allpass_chain(in_l, tpt_g(f_l, inv_sr), 6, &mut self.phaser_ap_l);
                let yr = Self::step_allpass_chain(in_r, tpt_g(f_r, inv_sr), 6, &mut self.phaser_ap_r);
                self.phaser_ap_l[11] = flush_denormal(yl);
                self.phaser_ap_r[11] = flush_denormal(yr);
                (yl, yr, synth_l, synth_r)
            }
            IonFx1Type::Slapback => {
                let d_smp = clamp_f32((0.005_f32 + 0.075_f32 * center) * sample_rate, 8.0_f32, 3900.0_f32);
                let dl = Self::read_wet_interp(&self.wet_buf_l, w_pos, d_smp);
                let dr = Self::read_wet_interp(&self.wet_buf_r, w_pos, d_smp * (1.0_f32 + 0.06_f32 * spread));
                self.phaser_ap_l[0] = flush_denormal(self.phaser_ap_l[0] + 0.45_f32 * (dl - self.phaser_ap_l[0]));
                self.phaser_ap_r[0] = flush_denormal(self.phaser_ap_r[0] + 0.45_f32 * (dr - self.phaser_ap_r[0]));
                let idx = w_pos as usize;
                self.wet_buf_l[idx] = flush_denormal(fast_tanh(synth_l + fb * self.phaser_ap_l[0]));
                self.wet_buf_r[idx] = flush_denormal(fast_tanh(synth_r + fb * self.phaser_ap_r[0]));
                self.write_pos = ((idx + 1) & 4095) as u16;
                (dl, dr, synth_l, synth_r)
            }
            IonFx1Type::Bypass | IonFx1Type::Vocoder40 => (synth_l, synth_r, synth_l, synth_r),
        };
        (
            flush_denormal((1.0_f32 - mix) * dry_ref_l + mix * wet_l),
            flush_denormal((1.0_f32 - mix) * dry_ref_r + mix * wet_r),
        )
    }
}

const FDN_OFFSETS: [usize; 8] = [0, 1103, 2464, 4071, 5948, 8085, 10484, 13171];
const FDN_HALL_LEN: [usize; 8] = [1103, 1361, 1607, 1877, 2137, 2399, 2687, 2999];
const FDN_PLATE_LEN: [usize; 8] = [751, 929, 1093, 1277, 1453, 1637, 1823, 2039];
const FDN_ROOM_LEN: [usize; 8] = [419, 521, 613, 719, 811, 911, 1021, 1139];

impl IonFx2State {
    #[inline(always)]
    fn read_dly_ring(buf: &[f32; 32768], w_pos: u16, delay_smp: usize) -> f32 {
        let d = if delay_smp < 1 { 1 } else if delay_smp > 32766 { 32766 } else { delay_smp };
        buf[((w_pos as usize) + 32768 - d) & 32767]
    }

    pub fn tick_fx2(
        &mut self,
        in_l: f32,
        in_r: f32,
        kind: IonFx2Type,
        wet_mix: f32,
        params: &[f32; 6],
        sample_rate: f32,
    ) -> (f32, f32) {
        let mix = clamp_f32(wet_mix, 0.0_f32, 1.0_f32);
        if kind == IonFx2Type::Bypass || mix <= 1.0e-6_f32 {
            return (in_l, in_r);
        }
        let w = self.dly_write;
        let w_idx = w as usize;

        let (wet_l, wet_r) = match kind {
            IonFx2Type::MonoDelay => {
                let tot_smp = (clamp_f32(params[0], 0.002_f32, 1.36_f32) * sample_rate) as usize;
                let fb = clamp_f32(params[2], 0.0_f32, 0.96_f32);
                let damp = 0.15_f32 + 0.75_f32 * (1.0_f32 - clamp_f32(params[3], 0.0_f32, 1.0_f32));
                let bridge = Self::read_dly_ring(&self.dly_l, w, 32766);
                let tap = if tot_smp <= 32766 {
                    Self::read_dly_ring(&self.dly_l, w, tot_smp)
                } else {
                    Self::read_dly_ring(&self.dly_r, w, tot_smp - 32766)
                };
                self.dly_fb_lp_l = flush_denormal(self.dly_fb_lp_l + damp * (tap - self.dly_fb_lp_l));
                self.dly_l[w_idx] = flush_denormal(fast_tanh(0.5_f32 * (in_l + in_r) + fb * self.dly_fb_lp_l));
                self.dly_r[w_idx] = bridge;
                self.dly_write = ((w_idx + 1) & 32767) as u16;
                (tap, tap)
            }
            IonFx2Type::StereoDelay | IonFx2Type::SplitLrDelay => {
                let t_l = clamp_f32(params[0], 0.002_f32, 0.68_f32);
                let t_r = if kind == IonFx2Type::SplitLrDelay { clamp_f32(params[1], 0.002_f32, 0.68_f32) } else { t_l };
                let fb = clamp_f32(params[2], 0.0_f32, 0.96_f32);
                let damp = 0.15_f32 + 0.75_f32 * (1.0_f32 - clamp_f32(params[3], 0.0_f32, 1.0_f32));
                let xfeed = if kind == IonFx2Type::SplitLrDelay { clamp_f32(params[4], 0.0_f32, 1.0_f32) } else { 0.0_f32 };

                let tl = Self::read_dly_ring(&self.dly_l, w, (t_l * sample_rate) as usize);
                let tr = Self::read_dly_ring(&self.dly_r, w, (t_r * sample_rate) as usize);
                self.dly_fb_lp_l = flush_denormal(self.dly_fb_lp_l + damp * (tl - self.dly_fb_lp_l));
                self.dly_fb_lp_r = flush_denormal(self.dly_fb_lp_r + damp * (tr - self.dly_fb_lp_r));

                let fb_l = (1.0_f32 - xfeed) * self.dly_fb_lp_l + xfeed * self.dly_fb_lp_r;
                let fb_r = (1.0_f32 - xfeed) * self.dly_fb_lp_r + xfeed * self.dly_fb_lp_l;
                self.dly_l[w_idx] = flush_denormal(fast_tanh(in_l + fb * fb_l));
                self.dly_r[w_idx] = flush_denormal(fast_tanh(in_r + fb * fb_r));
                self.dly_write = ((w_idx + 1) & 32767) as u16;
                (tl, tr)
            }
            IonFx2Type::HallReverb | IonFx2Type::PlateReverb | IonFx2Type::RoomReverb => {
                let lengths = match kind {
                    IonFx2Type::HallReverb => &FDN_HALL_LEN,
                    IonFx2Type::PlateReverb => &FDN_PLATE_LEN,
                    _ => &FDN_ROOM_LEN,
                };
                let decay_param = clamp_f32(params[0], 0.0_f32, 1.0_f32);
                let (g_min, g_span, base_damp) = match kind {
                    IonFx2Type::HallReverb => (0.74_f32, 0.235_f32, 0.35_f32),
                    IonFx2Type::PlateReverb => (0.76_f32, 0.220_f32, 0.16_f32),
                    _ => (0.62_f32, 0.280_f32, 0.48_f32),
                };
                let g_fb = g_min + g_span * decay_param;
                let damp_c = clamp_f32(1.0_f32 - (base_damp + 0.45_f32 * clamp_f32(params[1], 0.0_f32, 1.0_f32)), 0.08_f32, 0.92_f32);

                let pre_smp = (clamp_f32(params[2], 0.0_f32, 0.10_f32) * sample_rate) as usize;
                self.dly_l[w_idx] = in_l;
                self.dly_r[w_idx] = in_r;
                let pre_l = if pre_smp == 0 { in_l } else { Self::read_dly_ring(&self.dly_l, w, pre_smp) };
                let pre_r = if pre_smp == 0 { in_r } else { Self::read_dly_ring(&self.dly_r, w, pre_smp) };
                self.dly_write = ((w_idx + 1) & 32767) as u16;

                let mut outs = [0.0_f32; 8];
                let mut sum_all = 0.0_f32;
                let mut i = 0;
                while i < 8 {
                    let len_i = lengths[i];
                    let mut cur = self.rev_idx[i] as usize;
                    if cur >= len_i { cur = 0; }
                    let raw = self.rev_tank[FDN_OFFSETS[i] + cur];
                    let lp = flush_denormal(self.rev_lp[i] + damp_c * (raw - self.rev_lp[i]));
                    self.rev_lp[i] = lp;
                    outs[i] = lp;
                    sum_all += lp;
                    i += 1;
                }

                let house_term = 0.25_f32 * sum_all;
                let mut out_l = 0.0_f32;
                let mut out_r = 0.0_f32;
                let mut j = 0;
                while j < 8 {
                    let len_j = lengths[j];
                    let mut cur = self.rev_idx[j] as usize;
                    if cur >= len_j { cur = 0; }
                    let reflected = outs[j] - house_term;
                    let inject = if (j & 1) == 0 { pre_l } else { pre_r };
                    let sign = if (j & 2) == 0 { 0.35_f32 } else { -0.35_f32 };
                    self.rev_tank[FDN_OFFSETS[j] + cur] = flush_denormal(fast_tanh(inject * sign + g_fb * reflected));
                    self.rev_idx[j] = (if cur + 1 >= len_j { 0 } else { cur + 1 }) as u16;
                    if (j & 1) == 0 { out_l += outs[j]; } else { out_r += outs[j]; }
                    j += 1;
                }
                (out_l * 0.45_f32, out_r * 0.45_f32)
            }
            IonFx2Type::Bypass => (in_l, in_r),
        };
        (
            flush_denormal(in_l + mix * (wet_l - in_l)),
            flush_denormal(in_r + mix * (wet_r - in_r)),
        )
    }
}

// ============================================================================
// 9. Clean-Room 434-Byte `'7of8'` Alesis Micron / Ion Single-Program SysEx Codec
// ============================================================================

#[inline(always)]
fn read_be_u16(buf: &[u8], idx: usize) -> u16 {
    u16::from_be_bytes([buf[idx], buf[idx + 1]])
}

#[inline(always)]
fn read_be_i16(buf: &[u8], idx: usize) -> i16 {
    i16::from_be_bytes([buf[idx], buf[idx + 1]])
}

#[inline(always)]
fn read_be_u32(buf: &[u8], idx: usize) -> u32 {
    u32::from_be_bytes([buf[idx], buf[idx + 1], buf[idx + 2], buf[idx + 3]])
}

#[inline]
pub const fn build_ion_patch_request(bank: u8, slot: u8) -> [u8; 10] {
    [0xF0, 0x00, 0x00, 0x0E, 0x22, 0x41, bank & 0x07, 0x00, slot & 0x7F, 0xF7]
}

pub fn unpack_alesis_7of8(midi_payload: &[u8], dst: &mut [u8; ION_UNPACKED_FRAME_LEN]) -> Result<(), IonSysexError> {
    if midi_payload.len() != 424 {
        return Err(IonSysexError::InvalidLength);
    }
    let mut pkt = 0;
    while pkt < 53 {
        let m_base = pkt * 8;
        let d_base = 7 + pkt * 7;
        let msbs = midi_payload[m_base];
        if (msbs & 0x80) != 0 {
            return Err(IonSysexError::NonDataByteInPayload);
        }
        let mut k = 0;
        while k < 7 {
            let lo = midi_payload[m_base + 1 + k];
            if (lo & 0x80) != 0 {
                return Err(IonSysexError::NonDataByteInPayload);
            }
            dst[d_base + k] = lo | (((msbs >> (6 - k)) & 0x01) << 7);
            k += 1;
        }
        pkt += 1;
    }
    Ok(())
}

pub fn pack_alesis_7of8(unpacked: &[u8; ION_UNPACKED_FRAME_LEN], midi_out: &mut [u8; 424]) {
    let mut pkt = 0;
    while pkt < 53 {
        let d_base = 7 + pkt * 7;
        let m_base = pkt * 8;
        let mut msbs = 0_u8;
        let mut k = 0;
        while k < 7 {
            let b = unpacked[d_base + k];
            msbs |= ((b >> 7) & 0x01) << (6 - k);
            midi_out[m_base + 1 + k] = b & 0x7F;
            k += 1;
        }
        midi_out[m_base] = msbs;
        pkt += 1;
    }
}

pub fn parse_ion_program_sysex(
    sysex: &[u8],
    out_name: &mut [u8; 15],
    out: &mut IonProgram,
) -> Result<(), IonSysexError> {
    if sysex.len() != ION_SINGLE_PATCH_SYSEX_LEN {
        return Err(IonSysexError::InvalidLength);
    }
    if sysex[0] != 0xF0 || sysex[ION_SINGLE_PATCH_SYSEX_LEN - 1] != 0xF7 {
        return Err(IonSysexError::MissingFraming);
    }
    if sysex[1] != 0x00 || sysex[2] != 0x00 || sysex[3] != 0x0E || sysex[4] != 0x22 {
        return Err(IonSysexError::WrongManufacturerOrModel);
    }

    let mut raw = [0_u8; ION_UNPACKED_FRAME_LEN];
    raw[0..7].copy_from_slice(&sysex[2..9]);
    unpack_alesis_7of8(&sysex[9..433], &mut raw)?;

    if &raw[7..15] != b"Q01SYNTH" {
        return Err(IonSysexError::MissingQ01SynthTag);
    }
    if read_be_u32(&raw, 51) != 315 {
        return Err(IonSysexError::InvalidPatchSizeField);
    }

    let header_sum = read_be_u32(&raw, 15);
    let mut body_sum = 0_u32;
    let mut off = 63;
    while off < 371 {
        body_sum = body_sum.wrapping_add(read_be_u32(&raw, off));
        off += 4;
    }
    if header_sum.wrapping_add(body_sum) != 0 {
        return Err(IonSysexError::ChecksumMismatch);
    }

    out_name.copy_from_slice(&raw[63..78]);
    out_name[14] = 0;

    let v_flags = raw[78];
    let unison_on = (v_flags & 0x02) == 0;
    out.unison_voices = if !unison_on {
        1
    } else {
        match (v_flags >> 2) & 0x03 { 0 => 2, 1 => 4, _ => 8 }
    };
    let porta_on = (raw[79] & 0x80) == 0;
    let porta_raw = raw[80];
    out.porta_time_s = if !porta_on {
        0.0_f32
    } else if porta_raw >= 127 {
        10.0_f32
    } else {
        fast_exp((porta_raw as f32) * (1.0_f32 / 18.385_14_f32)) * 0.010_f32
    };
    out.porta_legato = (raw[82] & 0x01) != 0;
    out.analog_drift = clamp_f32((raw[83] as f32) * 0.01_f32, 0.0_f32, 1.0_f32);

    let fine_1 = clamp_f32(read_be_i16(&raw, 87) as f32 * 0.1_f32, -100.0_f32, 100.0_f32);
    let fine_2 = clamp_f32(read_be_i16(&raw, 89) as f32 * 0.1_f32, -100.0_f32, 100.0_f32);
    let fine_3 = clamp_f32(read_be_i16(&raw, 91) as f32 * 0.1_f32, -100.0_f32, 100.0_f32);
    let decode_shape = |b: u8| -> f32 { clamp_f32(((b as i8) as f32) * 0.01_f32, -1.0_f32, 1.0_f32) };
    let oct_semi = |packed: u8| -> (i8, i8) {
        let oct = clamp_f32(((packed & 0x07) as i8 - 3) as f32, -3.0_f32, 3.0_f32) as i8;
        let semi = clamp_f32((((packed >> 4) & 0x0F) as i8 - 7) as f32, -7.0_f32, 7.0_f32) as i8;
        (oct, semi)
    };
    let (oct1, semi1) = oct_semi(raw[96]);
    let (oct2, semi2) = oct_semi(raw[101]);
    let (oct3, semi3) = oct_semi(raw[102]);

    out.oscs[0] = IonOscParams {
        wave: IonOscWave::from_u8(raw[97] & 0x03),
        octave: oct1, semitone: semi1,
        pitch_wheel_enable: ((raw[97] >> 2) & 0x0F) > 0,
        fine_cents: fine_1, shape: decode_shape(raw[93]),
    };
    out.oscs[1] = IonOscParams {
        wave: IonOscWave::from_u8((raw[98] >> 4) & 0x03),
        octave: oct2, semitone: semi2,
        pitch_wheel_enable: (raw[103] & 0x0F) > 0,
        fine_cents: fine_2, shape: decode_shape(raw[94]),
    };
    out.oscs[2] = IonOscParams {
        wave: IonOscWave::from_u8((raw[98] >> 6) & 0x03),
        octave: oct3, semitone: semi3,
        pitch_wheel_enable: ((raw[103] >> 4) & 0x0F) > 0,
        fine_cents: fine_3, shape: decode_shape(raw[95]),
    };

    let sync_on = (raw[97] & 0x40) == 0;
    let sync_both = (raw[97] & 0x80) != 0;
    let sync_hard = (raw[98] & 0x01) != 0;
    out.sync_mode = match (sync_on, sync_hard, sync_both) {
        (false, _, _) => IonSyncMode::Off,
        (true, true, false) => IonSyncMode::Hard2To1,
        (true, true, true) => IonSyncMode::Hard2And3To1,
        (true, false, false) => IonSyncMode::Soft2To1,
        (true, false, true) => IonSyncMode::Soft2And3To1,
    };

    out.fm_amt = clamp_f32(read_be_u16(&raw, 104) as f32 * 0.001_f32, 0.0_f32, 1.0_f32);
    let fm_topo = (raw[98] >> 2) & 0x03;
    let fm_is_exp = (raw[100] & 0x80) != 0;
    out.fm_alg = if out.fm_amt <= 1.0e-5_f32 {
        IonFmAlg::Off
    } else if !fm_is_exp {
        match fm_topo { 0 => IonFmAlg::Lin3To2To1, 1 => IonFmAlg::Lin2And3To1, _ => IonFmAlg::Lin2To1 }
    } else {
        match fm_topo { 0 => IonFmAlg::Exp3To2To1, _ => IonFmAlg::Exp2To1 }
    };

    out.pre_level[0] = clamp_f32(raw[108] as f32 * 0.01_f32, 0.0_f32, 1.0_f32);
    out.pre_level[1] = clamp_f32(raw[109] as f32 * 0.01_f32, 0.0_f32, 1.0_f32);
    out.pre_level[2] = clamp_f32(raw[110] as f32 * 0.01_f32, 0.0_f32, 1.0_f32);
    out.pre_level[3] = clamp_f32(raw[111] as f32 * 0.01_f32, 0.0_f32, 1.0_f32);
    out.pre_level[4] = clamp_f32((raw[120] & 0x7F) as f32 * 0.01_f32, 0.0_f32, 1.0_f32);
    out.pre_level[5] = clamp_f32(raw[112] as f32 * 0.01_f32, 0.0_f32, 1.0_f32);
    out.noise_pink = (raw[121] & 0x80) == 0;

    let decode_bal50 = |b: u8| -> f32 { clamp_f32(-((b as i8) as f32) * 0.02_f32, -1.0_f32, 1.0_f32) };
    out.pre_f1_f2_bal[0] = decode_bal50(raw[113]);
    out.pre_f1_f2_bal[1] = decode_bal50(raw[114]);
    out.pre_f1_f2_bal[2] = decode_bal50(raw[115]);
    out.pre_f1_f2_bal[3] = decode_bal50(raw[116]);
    out.pre_f1_f2_bal[4] = decode_bal50(raw[118]);
    out.pre_f1_f2_bal[5] = clamp_f32((raw[117] as i8) as f32 * 0.01_f32, -1.0_f32, 1.0_f32);
    out.series_routing = clamp_f32(raw[119] as f32 * 0.01_f32, 0.0_f32, 1.0_f32);

    let decode_cutoff = |w: u16| -> f32 {
        if w >= 1023 { 20_000.0_f32 } else { clamp_f32(fast_exp((w as f32) * (1.0_f32 / 147.933_65_f32)) * 20.0_f32, 20.0_f32, 20_000.0_f32) }
    };
    let f2_is_offset = (raw[138] & 0x01) != 0;
    let f2_val = if f2_is_offset {
        clamp_f32(read_be_i16(&raw, 141) as f32 * 0.01_f32, -4.0_f32, 4.0_f32)
    } else {
        decode_cutoff(read_be_u16(&raw, 128))
    };
    out.filters[0] = IonFilterParams {
        kind: IonFilterType::from_sysex_u8(raw[139]), offset_link: false, _pad: [0; 2],
        cutoff_hz: decode_cutoff(read_be_u16(&raw, 126)),
        resonance: clamp_f32(raw[130] as f32 * 0.01_f32, 0.0_f32, 1.0_f32),
        keytrack: clamp_f32(read_be_i16(&raw, 134) as f32 * 0.01_f32, -1.0_f32, 2.0_f32),
        env_amt: clamp_f32((raw[132] as i8) as f32 * 0.01_f32, -1.0_f32, 1.0_f32),
    };
    out.filters[1] = IonFilterParams {
        kind: IonFilterType::from_sysex_u8(raw[140]), offset_link: f2_is_offset, _pad: [0; 2],
        cutoff_hz: f2_val,
        resonance: clamp_f32(raw[131] as f32 * 0.01_f32, 0.0_f32, 1.0_f32),
        keytrack: clamp_f32(read_be_i16(&raw, 136) as f32 * 0.01_f32, -1.0_f32, 2.0_f32),
        env_amt: clamp_f32((raw[133] as i8) as f32 * 0.01_f32, -1.0_f32, 1.0_f32),
    };

    out.post_level[0] = clamp_f32(raw[146] as f32 * 0.01_f32, 0.0_f32, 1.0_f32);
    out.post_level[1] = clamp_f32(raw[147] as f32 * 0.01_f32, 0.0_f32, 1.0_f32);
    out.post_level[2] = clamp_f32(raw[148] as f32 * 0.01_f32, 0.0_f32, 1.0_f32);
    out.unfiltered_src = IonUnfilteredSrc::from_u8(raw[149]);
    out.post_polarity_inv[0] = (raw[150] & 0x01) != 0;
    out.post_polarity_inv[1] = (raw[150] & 0x02) != 0;
    out.post_pan[0] = clamp_f32((raw[151] as i8) as f32 * 0.01_f32, -1.0_f32, 1.0_f32);
    out.post_pan[1] = clamp_f32((raw[152] as i8) as f32 * 0.01_f32, -1.0_f32, 1.0_f32);
    out.post_pan[2] = clamp_f32((raw[153] as i8) as f32 * 0.01_f32, -1.0_f32, 1.0_f32);

    out.drive_level = clamp_f32(raw[159] as f32 * 0.01_f32, 0.0_f32, 1.0_f32);
    out.drive_type = IonDriveType::from_u8(raw[160]);
    out.program_level = if raw[161] == 0 { 1.0_f32 } else { clamp_f32(raw[161] as f32 * 0.01_f32, 0.0_f32, 1.0_f32) };

    let decode_ad = |b: u8| -> f32 { clamp_f32(0.000_5_f32 * fast_exp((b as f32) * (1.0_f32 / 23.177_415_f32)), 0.000_5_f32, 30.0_f32) };
    let decode_rel = |w: u16| -> f32 {
        if w >= 255 { 30.0_f32 } else { clamp_f32(0.001_f32 * fast_exp((w as f32) * (1.0_f32 / 25.518_867_f32)), 0.000_5_f32, 30.0_f32) }
    };
    let mut e = 0;
    while e < 3 {
        let sus_lvl = if e == 0 {
            clamp_f32(raw[174] as f32 * 0.01_f32, 0.0_f32, 1.0_f32)
        } else {
            clamp_f32((raw[174 + e] as i8) as f32 * 0.01_f32, -1.0_f32, 1.0_f32)
        };
        let sus_t_raw = read_be_u16(&raw, 177 + e * 2);
        let slopes = raw[195 + e];
        out.envs[e] = IonAdssrParams {
            attack_s: decode_ad(raw[168 + e]),
            decay_s: decode_ad(raw[171 + e]),
            sustain_lvl: sus_lvl,
            sustain_time_s: if sus_t_raw >= 255 { 100.0_f32 } else { decode_rel(sus_t_raw) },
            release_s: decode_rel(read_be_u16(&raw, 183 + e * 2)),
            velocity_amt: clamp_f32(raw[189 + e] as f32 * 0.01_f32, 0.0_f32, 1.0_f32),
            rel_vel_amt: 0.0_f32,
            atk_slope: IonEnvSlope::from_u8(slopes & 0x03),
            dec_slope: IonEnvSlope::from_u8((slopes >> 4) & 0x03),
            rel_slope: IonEnvSlope::from_u8((slopes >> 6) & 0x03),
            loop_mode: IonEnvLoop::Off,
            free_run: (raw[192 + e] & 0x02) != 0,
            legato_reset: (raw[192 + e] & 0x01) == 0,
            _pad: [0; 2],
        };
        e += 1;
    }

    let decode_lfo_hz = |w: u16| -> f32 {
        if w >= 1023 { 1000.0_f32 } else { clamp_f32(0.01_f32 * fast_exp((w as f32) * (1.0_f32 / 88.856_77_f32)), 0.01_f32, 1000.0_f32) }
    };
    out.lfos[0] = IonLfoParams {
        rate_hz: decode_lfo_hz(read_be_u16(&raw, 203)),
        m1_slider_amt: clamp_f32(raw[207] as f32 * 0.01_f32, 0.0_f32, 1.0_f32),
        wave: 0, tempo_sync: (raw[213] & 0x01) == 0, key_reset: (raw[210] & 0x01) != 0, _pad: 0,
    };
    out.lfos[1] = IonLfoParams {
        rate_hz: decode_lfo_hz(read_be_u16(&raw, 205)),
        m1_slider_amt: clamp_f32(raw[208] as f32 * 0.01_f32, 0.0_f32, 1.0_f32),
        wave: 0, tempo_sync: (raw[214] & 0x04) == 0, key_reset: (raw[211] & 0x01) != 0, _pad: 0,
    };
    out.sh_input_src = raw[209];
    out.sh_reset = raw[212] != 0;
    out.sh_smooth = clamp_f32(((raw[213] >> 1) & 0x7F) as f32 * 0.01_f32, 0.0_f32, 1.0_f32);
    out.sh_rate_hz = decode_lfo_hz(read_be_u16(&raw, 215));

    let mut m = 0;
    while m < 12 {
        out.mod_matrix[m] = IonModSlot {
            src: raw[230 + m], dst: raw[242 + m], _pad: [0; 2],
            level: clamp_f32(read_be_i16(&raw, 254 + m * 2) as f32 * 0.001_f32, -1.0_f32, 1.0_f32),
            offset: clamp_f32(read_be_i16(&raw, 278 + m * 2) as f32 * 0.001_f32, -1.0_f32, 1.0_f32),
        };
        m += 1;
    }

    out.tracking.input_src = raw[302];
    out.tracking.grid = if (raw[303] & 0x01) == 0 { IonTrackingGrid::Points12 } else { IonTrackingGrid::Points16 };
    let mut pt = 0;
    while pt < 33 {
        out.tracking.points[pt] = clamp_f32((raw[304 + pt] as i8) as f32 * 0.01_f32, -1.0_f32, 1.0_f32);
        pt += 1;
    }

    out.fx1_type = IonFx1Type::from_sysex_u8(raw[342]);
    out.fx1_mix = clamp_f32(raw[343] as f32 * 0.01_f32, 0.0_f32, 1.0_f32);
    let mut p = 0;
    while p < 6 {
        out.fx1_params[p] = clamp_f32((raw[344 + p] as i8) as f32 * 0.01_f32, -1.0_f32, 2.0_f32);
        p += 1;
    }
    out.fx2_bal = clamp_f32(raw[352] as f32 * 0.01_f32, 0.0_f32, 1.0_f32);
    out.fx2_type = IonFx2Type::from_sysex_u8(raw[353]);
    out.fx2_params[0] = clamp_f32(read_be_u16(&raw, 154) as f32 * 0.001_f32, 0.0_f32, 1.36_f32);
    out.fx2_params[1] = clamp_f32(read_be_u16(&raw, 156) as f32 * 0.001_f32, 0.0_f32, 1.0_f32);
    out.fx2_params[2] = clamp_f32(read_be_u16(&raw, 198) as f32 * 0.001_f32, 0.0_f32, 1.0_f32);
    out.fx2_params[3] = clamp_f32(read_be_u16(&raw, 200) as f32 * 0.001_f32, 0.0_f32, 1.0_f32);
    out.fx2_params[4] = clamp_f32(raw[354] as f32 * 0.01_f32, 0.0_f32, 1.0_f32);
    out.fx2_params[5] = clamp_f32(raw[355] as f32 * 0.01_f32, 0.0_f32, 1.0_f32);

    Ok(())
}

// ============================================================================
// 10. Top-Level Default Init, IonLaneMachine (`SynthRack`) & IonSynth (`PatchHost`)
// ============================================================================

impl IonProgram {
    /// Populate a clean, musical analog-modeled Init Program in-place (zero stack return).
    pub fn init_default(&mut self) {
        self.oscs = [
            IonOscParams { wave: IonOscWave::TriSaw, octave: 0, semitone: 0, pitch_wheel_enable: true, fine_cents: -4.0_f32, shape: 1.0_f32 },
            IonOscParams { wave: IonOscWave::TriSaw, octave: 0, semitone: 0, pitch_wheel_enable: true, fine_cents: 4.5_f32, shape: 0.85_f32 },
            IonOscParams { wave: IonOscWave::Pulse, octave: -1, semitone: 0, pitch_wheel_enable: true, fine_cents: 0.0_f32, shape: 0.0_f32 },
        ];
        self.sync_mode = IonSyncMode::Off;
        self.fm_alg = IonFmAlg::Off;
        self.noise_pink = true;
        self.fm_amt = 0.0_f32;
        self.analog_drift = 0.25_f32;
        self.pre_level = [0.85_f32, 0.75_f32, 0.45_f32, 0.0_f32, 0.0_f32, 0.0_f32];
        self.pre_f1_f2_bal = [-1.0_f32, -1.0_f32, -1.0_f32, -1.0_f32, -1.0_f32, 0.0_f32];
        self.filters = [
            IonFilterParams { kind: IonFilterType::Mg4PoleLp, offset_link: false, _pad: [0; 2], cutoff_hz: 950.0_f32, resonance: 0.35_f32, keytrack: 0.5_f32, env_amt: 0.45_f32 },
            IonFilterParams { kind: IonFilterType::Bypass, offset_link: true, _pad: [0; 2], cutoff_hz: 1.0_f32, resonance: 0.0_f32, keytrack: 0.0_f32, env_amt: 0.0_f32 },
        ];
        self.series_routing = 0.0_f32;
        self.post_level = [1.0_f32, 0.0_f32, 0.0_f32];
        self.post_pan = [0.0_f32; 3];
        self.post_polarity_inv = [false; 2];
        self.unfiltered_src = IonUnfilteredSrc::Osc1;
        self.drive_type = IonDriveType::TubeOverdrive;
        self.drive_level = 0.20_f32;
        self.program_level = 0.85_f32;

        let default_env = IonAdssrParams {
            attack_s: 0.004_f32,
            decay_s: 0.35_f32,
            sustain_lvl: 0.65_f32,
            sustain_time_s: 100.0_f32, // Hold
            release_s: 0.22_f32,
            velocity_amt: 0.5_f32,
            rel_vel_amt: 0.0_f32,
            atk_slope: IonEnvSlope::ExpPositive,
            dec_slope: IonEnvSlope::ExpNegative,
            rel_slope: IonEnvSlope::ExpNegative,
            loop_mode: IonEnvLoop::Off,
            free_run: false,
            legato_reset: true,
            _pad: [0; 2],
        };
        self.envs = [default_env; 3];
        self.lfos = [
            IonLfoParams { rate_hz: 4.5_f32, m1_slider_amt: 1.0_f32, wave: 0, tempo_sync: false, key_reset: false, _pad: 0 },
            IonLfoParams { rate_hz: 0.6_f32, m1_slider_amt: 0.0_f32, wave: 0, tempo_sync: false, key_reset: false, _pad: 0 },
        ];
        self.sh_rate_hz = 8.0_f32;
        self.sh_smooth = 0.15_f32;
        self.sh_input_src = 0;
        self.sh_reset = false;
        self.unison_voices = 1;
        self.porta_legato = false;
        self.porta_time_s = 0.0_f32;
        self.mod_matrix = [IonModSlot { src: 0, dst: 0, _pad: [0; 2], level: 0.0_f32, offset: 0.0_f32 }; 12];
        // Default vibrato on M1 wheel (LFO1 Sine -> Voice Pitch) and filter open on M2 wheel
        self.mod_matrix[0] = IonModSlot { src: mod_src::LFO1_SINE, dst: mod_dst::VOICE_PITCH, _pad: [0; 2], level: 0.015_f32, offset: 0.0_f32 };
        self.mod_matrix[1] = IonModSlot { src: mod_src::M2_WHEEL, dst: mod_dst::F1_CUTOFF, _pad: [0; 2], level: 0.55_f32, offset: 0.0_f32 };

        self.tracking.input_src = mod_src::M2_WHEEL;
        self.tracking.grid = IonTrackingGrid::Points16;
        let mut pt = 0;
        while pt < 33 {
            self.tracking.points[pt] = ((pt as i32 - 16) as f32) * (1.0_f32 / 16.0_f32);
            pt += 1;
        }
        self.fx1_type = IonFx1Type::Bypass;
        self.fx2_type = IonFx2Type::Bypass;
        self.fx1_mix = 0.0_f32;
        self.fx2_bal = 0.5_f32;
        self.fx1_params = [0.8_f32, 0.5_f32, 0.35_f32, 0.5_f32, 0.5_f32, 0.0_f32];
        self.fx2_params = [0.35_f32, 0.25_f32, 0.45_f32, 0.35_f32, 0.5_f32, 0.0_f32];
    }
}

impl IonLaneMachine {
    /// PR #202 stack-safe in-place initialization for a compact 2-voice `SynthRack` tracker lane.
    ///
    /// # Safety
    /// `dst` must be a valid, 4-byte-aligned, non-null pointer to `size_of::<IonLaneMachine>()` bytes.
    pub unsafe fn init_in_place(dst: *mut Self, sample_rate: f32) {
        core::ptr::write_bytes(dst, 0, 1);
        (*dst).sample_rate = sample_rate;
        (*dst).inv_sr = 1.0_f32 / sample_rate;
        (*dst).program.init_default();
        let mut v = 0;
        while v < 2 {
            let seed = 0x517C_C1B7_u32.wrapping_mul((v as u32) + 1);
            (*dst).voices[v].noise_rng = seed;
            (*dst).voices[v].oscs[0].rng_state = seed ^ 0x1111_1111;
            (*dst).voices[v].oscs[1].rng_state = seed ^ 0x2222_2222;
            (*dst).voices[v].oscs[2].rng_state = seed ^ 0x3333_3333;
            (*dst).voices[v].oscs[0].soft_dir = 1.0_f32;
            (*dst).voices[v].oscs[1].soft_dir = 1.0_f32;
            (*dst).voices[v].oscs[2].soft_dir = 1.0_f32;
            v += 1;
        }
    }

    pub fn note_on(&mut self, note: u8, velocity: f32) {
        if self.program.unison_voices >= 2 {
            self.voices[0].trigger_note_on(0, note, velocity, &self.program);
            self.voices[1].trigger_note_on(0, note, velocity, &self.program);
        } else {
            let idx = (self.next_voice_rr & 1) as usize;
            self.next_voice_rr = self.next_voice_rr.wrapping_add(1);
            self.voices[idx].trigger_note_on(0, note, velocity, &self.program);
        }
    }

    pub fn note_off(&mut self, note: u8, rel_velocity: f32) {
        let mut v = 0;
        while v < 2 {
            if self.voices[v].active && self.voices[v].note == note {
                self.voices[v].trigger_note_off(rel_velocity, &self.program);
            }
            v += 1;
        }
    }

    pub fn tick_sample(&mut self, ext_in: f32) -> (f32, f32) {
        let blank_cc = [0_u8; 120];
        let uni = self.program.unison_voices >= 2;
        let mut bus_l = 0.0_f32;
        let mut bus_r = 0.0_f32;
        let mut drv_mod = 0.0_f32;
        let mut v = 0;
        while v < 2 {
            if self.voices[v].active {
                let det = if uni {
                    if v == 0 { -0.008_f32 } else { 0.008_f32 }
                } else {
                    0.0_f32
                };
                let vo = self.voices[v].tick_voice_full(
                    &self.program,
                    &self.wheels,
                    0.0_f32,
                    &blank_cc,
                    ext_in,
                    det,
                    self.sample_rate,
                    self.inv_sr,
                );
                bus_l += vo.left;
                bus_r += vo.right;
                drv_mod += vo.drive_mod;
            }
            v += 1;
        }
        let scale = if uni { 0.707_1_f32 } else { 1.0_f32 };
        self.drive.tick_drive(
            bus_l * scale,
            bus_r * scale,
            self.program.drive_type,
            self.program.drive_level + drv_mod,
            self.program.program_level,
            self.inv_sr,
        )
    }
}

impl IonSynth {
    /// PR #202 stack-safety invariant: initialize directly into pre-allocated heap memory
    /// off the audio thread without ever constructing or passing `IonSynth` on the stack.
    ///
    /// # Safety
    /// `dst` must be a valid, 4-byte-aligned, non-null pointer to `size_of::<IonSynth>()` bytes.
    pub unsafe fn init_in_place(dst: *mut Self, sample_rate: f32) {
        core::ptr::write_bytes(dst, 0, 1);
        (*dst).sample_rate = sample_rate;
        (*dst).inv_sr = 1.0_f32 / sample_rate;
        (*dst).fx1.vocoder.init_filterbank(sample_rate);

        let mut p = 0;
        while p < 8 {
            (*dst).parts[p].program.init_default();
            (*dst).parts[p].volume = 1.0_f32;
            (*dst).parts[p].pan = 0.0_f32;
            (*dst).parts[p].fx1_send = 1.0_f32;
            (*dst).parts[p].midi_cc[6] = 127;  // CC7 Volume
            (*dst).parts[p].midi_cc[10] = 127; // CC11 Expression
            (*dst).parts[p].enabled = p == 0;
            p += 1;
        }

        let mut v = 0;
        while v < 8 {
            let seed = 0x9E37_79B9_u32.wrapping_mul((v as u32) + 1);
            (*dst).voices[v].noise_rng = seed;
            (*dst).voices[v].oscs[0].rng_state = seed ^ 0x1111_1111;
            (*dst).voices[v].oscs[1].rng_state = seed ^ 0x2222_2222;
            (*dst).voices[v].oscs[2].rng_state = seed ^ 0x3333_3333;
            (*dst).voices[v].oscs[0].soft_dir = 1.0_f32;
            (*dst).voices[v].oscs[1].soft_dir = 1.0_f32;
            (*dst).voices[v].oscs[2].soft_dir = 1.0_f32;
            v += 1;
        }
    }

    pub fn load_program_sysex(
        &mut self,
        part_idx: usize,
        sysex: &[u8],
        out_name: &mut [u8; 15],
    ) -> Result<(), IonSysexError> {
        let p = part_idx & 7;
        self.parts[p].enabled = true;
        parse_ion_program_sysex(sysex, out_name, &mut self.parts[p].program)
    }

    fn allocate_voice(&self, part_idx: u8, note: u8) -> usize {
        // 1. Retrigger same note on same part if already sounding
        let mut i = 0;
        while i < 8 {
            if self.voices[i].active && self.voices[i].part_idx == part_idx && self.voices[i].note == note {
                return i;
            }
            i += 1;
        }
        // 2. First idle voice
        i = 0;
        while i < 8 {
            if !self.voices[i].active {
                return i;
            }
            i += 1;
        }
        // 3. Oldest released voice, otherwise oldest active voice
        let mut best_rel = None;
        let mut best_rel_age = 0_u32;
        let mut best_any = 0usize;
        let mut best_any_age = 0_u32;
        i = 0;
        while i < 8 {
            let v = &self.voices[i];
            if !v.envs[0].gate && v.age_ticks >= best_rel_age {
                best_rel = Some(i);
                best_rel_age = v.age_ticks;
            }
            if v.age_ticks >= best_any_age {
                best_any = i;
                best_any_age = v.age_ticks;
            }
            i += 1;
        }
        match best_rel {
            Some(idx) => idx,
            None => best_any,
        }
    }

    pub fn note_on(&mut self, part_idx: usize, note: u8, velocity: f32) {
        let p_idx = (part_idx & 7) as u8;
        if !self.parts[p_idx as usize].enabled {
            return;
        }
        let prog_copy = self.parts[p_idx as usize].program;
        let n_uni = match prog_copy.unison_voices {
            2 => 2usize,
            4 => 4usize,
            8 => 8usize,
            _ => 1usize,
        };
        if n_uni == 1 {
            let v_idx = self.allocate_voice(p_idx, note);
            self.voices[v_idx].trigger_note_on(p_idx, note, velocity, &prog_copy);
        } else {
            let mut u = 0;
            while u < n_uni {
                self.voices[u].trigger_note_on(p_idx, note, velocity, &prog_copy);
                u += 1;
            }
        }
    }

    pub fn note_off(&mut self, part_idx: usize, note: u8, rel_velocity: f32) {
        let p_idx = (part_idx & 7) as u8;
        let prog_copy = self.parts[p_idx as usize].program;
        let mut v = 0;
        while v < 8 {
            if self.voices[v].active && self.voices[v].part_idx == p_idx && self.voices[v].note == note {
                self.voices[v].trigger_note_off(rel_velocity, &prog_copy);
            }
            v += 1;
        }
    }

    /// Render one stereo sample of the full 8-Voice, 8-Part Alesis Ion / Micron / Miniak Engine.
    pub fn tick_sample(&mut self, ext_in_l: f32, ext_in_r: f32) -> (f32, f32) {
        let ext_mono = 0.5_f32 * (ext_in_l + ext_in_r);
        let mut part_bus_l = [0.0_f32; 8];
        let mut part_bus_r = [0.0_f32; 8];
        let mut part_drv_mod = [0.0_f32; 8];
        let mut fx1_mod_acc = 0.0_f32;

        // 1. Step all active voices and accumulate into their assigned multitimbral part buses
        let mut v = 0;
        while v < 8 {
            if self.voices[v].active {
                let p_idx = (self.voices[v].part_idx & 7) as usize;
                let part = &self.parts[p_idx];
                let uni_n = part.program.unison_voices;
                let det_oct = if uni_n > 1 {
                    let center = (uni_n as f32 - 1.0_f32) * 0.5_f32;
                    ((v as f32) - center) * 0.005_f32
                } else {
                    0.0_f32
                };
                let vo = self.voices[v].tick_voice_full(
                    &part.program,
                    &part.wheels,
                    part.aftertouch,
                    &part.midi_cc,
                    ext_mono,
                    det_oct,
                    self.sample_rate,
                    self.inv_sr,
                );
                part_bus_l[p_idx] += vo.left;
                part_bus_r[p_idx] += vo.right;
                part_drv_mod[p_idx] += vo.drive_mod;
                if p_idx == 0 {
                    fx1_mod_acc += vo.fx1_mix_mod;
                }
            }
            v += 1;
        }

        // 2. Per-Part Stereo Drive Stages -> Dry Master & FX1 Send Buses
        let mut dry_master_l = 0.0_f32;
        let mut dry_master_r = 0.0_f32;
        let mut fx1_in_l = 0.0_f32;
        let mut fx1_in_r = 0.0_f32;

        let mut p = 0;
        while p < 8 {
            if self.parts[p].enabled {
                let prg = &self.parts[p].program;
                let (dl, dr) = self.parts[p].drive.tick_drive(
                    part_bus_l[p],
                    part_bus_r[p],
                    prg.drive_type,
                    prg.drive_level + part_drv_mod[p],
                    prg.program_level * self.parts[p].volume,
                    self.inv_sr,
                );
                let (pl, pr) = equal_power_pan(self.parts[p].pan);
                let out_l = dl * pl * 1.414_213_5_f32;
                let out_r = dr * pr * 1.414_213_5_f32;
                let send = clamp_f32(self.parts[p].fx1_send, 0.0_f32, 1.0_f32);
                fx1_in_l += out_l * send;
                fx1_in_r += out_r * send;
                dry_master_l += out_l * (1.0_f32 - send);
                dry_master_r += out_r * (1.0_f32 - send);
            }
            p += 1;
        }

        // 3. Shared Master FX1 (controlled by Part A = parts[0], Ion Manual p. 80) + Master FX2
        let p0 = &self.parts[0].program;
        let fx1_mix = clamp_f32(p0.fx1_mix + fx1_mod_acc, 0.0_f32, 1.0_f32);
        let (fx1_l, fx1_r) = self.fx1.tick_fx1(
            fx1_in_l,
            fx1_in_r,
            ext_in_r, // External Right / Mic feeds Vocoder Analysis by default
            p0.fx1_type,
            fx1_mix,
            &p0.fx1_params,
            self.sample_rate,
            self.inv_sr,
        );

        let sum_l = dry_master_l + fx1_l;
        let sum_r = dry_master_r + fx1_r;
        let fx2_wet = clamp_f32(p0.fx2_bal, 0.0_f32, 1.0_f32);
        self.fx2.tick_fx2(sum_l, sum_r, p0.fx2_type, fx2_wet, &p0.fx2_params, self.sample_rate)
    }
}

// ============================================================================
// 11. End-to-End Integration & Byte-Budget Unit Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floor_wrap_clamp_basic_behavior() {
        assert_eq!(floor_f32(2.7_f32), 2.0_f32);
        assert_eq!(floor_f32(-0.5_f32), -1.0_f32);
        assert_eq!(wrap_unit(1.25_f32), 0.25_f32);
        assert_eq!(wrap_unit(-0.25_f32), 0.75_f32);
        assert_eq!(clamp_f32(5.0_f32, 0.0_f32, 1.0_f32), 1.0_f32);
        assert_eq!(clamp_f32(-5.0_f32, 0.0_f32, 1.0_f32), 0.0_f32);
        assert_eq!(clamp_f32(0.5_f32, 0.0_f32, 1.0_f32), 0.5_f32);
    }

    #[test]
    fn fast_sin_turns_bounded_and_deterministic() {
        for i in 0..64 {
            let phi = i as f32 * 0.03125_f32;
            let a = fast_sin_turns(phi);
            let b = fast_sin_turns(phi);
            assert_eq!(a, b);
            assert!(a.is_finite());
            // 5th-degree polynomial approximation; bounded with small tolerance.
            assert!(a.abs() <= 1.05_f32);
        }
    }

    #[test]
    fn fast_exp2_finite_on_moderate_inputs() {
        for i in -20..=20 {
            let x = i as f32 * 0.1_f32;
            assert!(fast_exp2(x).is_finite());
        }
    }

    #[test]
    fn flush_denormal_zero_is_zero() {
        assert_eq!(flush_denormal(0.0_f32), 0.0_f32);
        assert!(flush_denormal(1.0_f32).is_finite());
    }

    fn make_lane() -> Box<IonLaneMachine> {
        unsafe {
            let layout = std::alloc::Layout::new::<IonLaneMachine>();
            let ptr = std::alloc::alloc_zeroed(layout) as *mut IonLaneMachine;
            IonLaneMachine::init_in_place(ptr, 48_000.0_f32);
            Box::from_raw(ptr)
        }
    }

    fn make_synth() -> Box<IonSynth> {
        unsafe {
            let layout = std::alloc::Layout::new::<IonSynth>();
            let ptr = std::alloc::alloc_zeroed(layout) as *mut IonSynth;
            IonSynth::init_in_place(ptr, 48_000.0_f32);
            Box::from_raw(ptr)
        }
    }

    #[test]
    fn ion_lane_machine_note_on_produces_finite_output() {
        let mut s = make_lane();
        s.note_on(60, 1.0_f32);
        for _ in 0..256 {
            let (l, r) = s.tick_sample(0.0_f32);
            assert!(l.is_finite() && r.is_finite());
        }
    }

    #[test]
    fn ion_lane_machine_deterministic_same_input_sequence() {
        let mut a = make_lane();
        let mut b = make_lane();
        a.note_on(60, 1.0_f32);
        b.note_on(60, 1.0_f32);
        for _ in 0..256 {
            let (al, ar) = a.tick_sample(0.0_f32);
            let (bl, br) = b.tick_sample(0.0_f32);
            assert_eq!(al, bl);
            assert_eq!(ar, br);
        }
    }

    #[test]
    fn ion_lane_machine_note_off_keeps_output_finite() {
        let mut s = make_lane();
        s.note_on(60, 1.0_f32);
        for _ in 0..64 {
            let _ = s.tick_sample(0.0_f32);
        }
        s.note_off(60, 1.0_f32);
        for _ in 0..512 {
            let (l, r) = s.tick_sample(0.0_f32);
            assert!(l.is_finite() && r.is_finite());
        }
    }

    #[test]
    fn ion_synth_part_trigger_and_tick_finite() {
        let mut s = make_synth();
        s.note_on(0, 60, 1.0_f32);
        for _ in 0..256 {
            let (l, r) = s.tick_sample(0.0_f32, 0.0_f32);
            assert!(l.is_finite() && r.is_finite());
        }
    }

    #[test]
    fn verify_exact_byte_budgets_and_heap_in_place_init() {
        assert_eq!(size_of::<IonProgram>(), 664);
        assert_eq!(size_of::<IonAdssrState>(), 12);
        assert_eq!(size_of::<IonVocoder40>(), 1928);
        assert_eq!(size_of::<IonFx1State>(), 38896);
        assert_eq!(size_of::<IonFx2State>(), 327740);
        assert_eq!(size_of::<IonLaneMachine>(), 9500);
        assert!(6 * size_of::<IonLaneMachine>() < 262_144);
        assert_eq!(size_of::<IonSynth>(), 506804);
        assert_eq!(align_of::<IonSynth>(), 4);
    }

    #[test]
    fn verify_bipolar_adssr_tracking_gen_mod_matrix_and_poly_render() {
        let sr = 48_000.0_f32;
        let mut synth: Box<IonSynth> = unsafe {
            let layout = std::alloc::Layout::new::<IonSynth>();
            let ptr = std::alloc::alloc_zeroed(layout) as *mut IonSynth;
            IonSynth::init_in_place(ptr, sr);
            Box::from_raw(ptr)
        };

        // Configure bipolar negative sustain (-50%) on Filter Env + 1000 Hz LFO + Tracking Gen + FX1/FX2
        synth.parts[0].program.envs[1].attack_s = 0.005_f32;
        synth.parts[0].program.envs[1].decay_s = 0.015_f32;
        synth.parts[0].program.envs[1].sustain_lvl = -0.50_f32;
        synth.parts[0].program.envs[1].sustain_time_s = 0.040_f32; // Timed fade back to 0!
        synth.parts[0].program.lfos[0].rate_hz = 1000.0_f32;
        synth.parts[0].program.filters[0].kind = IonFilterType::Op4PoleHp;
        synth.parts[0].program.filters[1].kind = IonFilterType::Comb3;
        synth.parts[0].program.series_routing = 0.65_f32;
        synth.parts[0].program.post_level = [0.6_f32, 0.7_f32, 0.25_f32];
        synth.parts[0].program.fx1_type = IonFx1Type::ThetaFlanger;
        synth.parts[0].program.fx1_mix = 0.45_f32;
        synth.parts[0].program.fx2_type = IonFx2Type::HallReverb;
        synth.parts[0].program.fx2_bal = 0.35_f32;

        // Route Tracking Generator -> F1 Cutoff in Slot #2
        synth.parts[0].program.tracking.input_src = mod_src::LFO1_COSINE;
        synth.parts[0].program.mod_matrix[2] = IonModSlot {
            src: mod_src::TRACKING_GEN,
            dst: mod_dst::F1_CUTOFF,
            _pad: [0; 2],
            level: 0.35_f32,
            offset: 0.0_f32,
        };

        // Trigger a 4-note chord and verify bipolar filter envelope crosses positive then negative
        for &note in &[48_u8, 55, 60, 67] {
            synth.note_on(0, note, 0.9_f32);
        }

        let mut saw_pos_e2 = false;
        let mut saw_neg_e2 = false;
        let mut energy = 0.0_f32;
        for n in 0..4800 {
            if n == 3200 {
                for &note in &[48_u8, 55, 60, 67] {
                    synth.note_off(0, note, 0.7_f32);
                }
            }
            let (l, r) = synth.tick_sample(0.0, 0.0);
            assert!(l.is_finite() && r.is_finite() && l.abs() < 4.0_f32 && r.abs() < 4.0_f32);
            energy += l * l + r * r;
            let e2 = synth.voices[0].envs[1].level;
            if e2 > 0.75_f32 {
                saw_pos_e2 = true;
            }
            if e2 < -0.40_f32 {
                saw_neg_e2 = true;
            }
        }
        assert!(saw_pos_e2 && saw_neg_e2, "Filter ADSSR must reach +peak then -50% negative sustain");
        assert!(energy > 1.0_f32, "Polyphonic chord render produced insufficient audio energy");

        // Verify compact IonLaneMachine renders cleanly too
        let mut lane: Box<IonLaneMachine> = unsafe {
            let layout = std::alloc::Layout::new::<IonLaneMachine>();
            let ptr = std::alloc::alloc_zeroed(layout) as *mut IonLaneMachine;
            IonLaneMachine::init_in_place(ptr, sr);
            Box::from_raw(ptr)
        };
        lane.note_on(60, 0.85_f32);
        let mut lane_energy = 0.0_f32;
        for _ in 0..1024 {
            let (ll, lr) = lane.tick_sample(0.0_f32);
            assert!(ll.is_finite() && lr.is_finite());
            lane_energy += ll * ll + lr * lr;
        }
        assert!(lane_energy > 0.1_f32);
    }
}
