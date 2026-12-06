// SPDX-License-Identifier: BSD-3-Clause
// Copyright (c) 2026 Josiah Lee and Leviathan contributors.
//
// Clean-room Kurzweil K2000 V.A.S.T. (Variable Architecture Synthesis Technology)
// multi-layer synthesis core for `leviathan-dsp`.
//
// Provenance & Clean-Room Notice:
// - Implemented strictly from published behavioral documentation in the Kurzweil
//   K2000 / V.A.S.T. Musician's Guide, Reference Guide (Algorithms 1-31, 26 LFO
//   shapes, Control Source table, 7-stage looped envelopes, ASRs, VTRIGs, and
//   DSP block specifications), and published FUN equation definitions.
// - Contains zero Kurzweil operating system code, microcode, or copyrighted
//   WaveROM PCM dumps. Keymaps synthesize clean-room harmonic multi-roots or read
//   Leviathan's generated OTIS single-cycle tables, `SampleBank` / `ExtendedMemory`
//   user PCM, and live routed lane/capture streams ("Live Mode").
// - Hardware parity has not been established.

use core::f32::consts::{FRAC_1_PI, FRAC_2_PI, PI, TAU};

use crate::otis;
use crate::sampler::{ExtendedMemory, SampleBank, C4_HZ};
use leviathan_core::{SoundLock, SOUND_PARAMS};

#[path = "k2000_layers.rs"]
pub mod layers;
#[path = "k2000_layout.rs"]
pub mod layout;
#[path = "k2000_mono.rs"]
pub mod mono;
#[path = "k2000_multichannel.rs"]
pub mod multichannel;

/// Number of V.A.S.T. algorithms on the Kurzweil K2000 (`Algorithm 1`..=`Algorithm 31`).
pub const ALGORITHM_COUNT: usize = 31;

/// Standard K2000 programs combine up to 3 independent V.A.S.T. layers per voice.
pub const PROGRAM_LAYERS: usize = 3;

/// Drum-channel K2000 programs support up to 32 independent key/velocity-zoned layers.
pub const DRUM_PROGRAM_LAYERS: usize = 32;

/// Software keyboard note-slot budget; not hardware layer/oscillator allocation.
pub const K2000_KEYBOARD_VOICES: usize = 24;

/// Number of sequential FUN modulation processors per layer (`FUN1`..`FUN4`).
pub const FUN_UNITS: usize = 4;

/// Kurzweil hardware control-source / FUN evaluation rate (`20 ms` period = `50 Hz`).
pub const FUN_CONTROL_RATE_HZ: f32 = 50.0;

// ============================================================================
// Pure `#![no_std]` Mathematical Primitives
// ============================================================================

#[inline]
fn abs_f32(x: f32) -> f32 {
    f32::from_bits(x.to_bits() & 0x7fff_ffff)
}

#[inline]
fn floor_f32(x: f32) -> f32 {
    if !x.is_finite() {
        return 0.0;
    }
    let clamped = x.clamp(-1.0e7, 1.0e7);
    let i = clamped as i32;
    let f = i as f32;
    if f > clamped {
        f - 1.0
    } else {
        f
    }
}

#[inline]
fn wrap_unit(turns: f32) -> f32 {
    if !turns.is_finite() {
        return 0.0;
    }
    let r = turns % 1.0;
    if r < 0.0 { r + 1.0 } else { r }
}

/// Modulo wraparound into `[-1.0, 1.0]`, matching Kurzweil `WRAP` and `warp8` overflow.
#[inline]
pub fn wrap_bipolar(x: f32) -> f32 {
    if !x.is_finite() {
        return 0.0;
    }
    let u = wrap_unit((x + 1.0) * 0.5);
    2.0 * u - 1.0
}

#[inline]
fn sin_turns(turns: f32) -> f32 {
    let x = wrap_unit(turns) * TAU - PI;
    let y = x * FRAC_2_PI * (1.0 - abs_f32(x) * FRAC_1_PI);
    -(0.225 * (y * abs_f32(y) - y) + y)
}

#[inline]
fn cos_turns(turns: f32) -> f32 {
    sin_turns(turns + 0.25)
}

#[inline]
fn tri_turns(turns: f32) -> f32 {
    let p = wrap_unit(turns + 0.25);
    1.0 - 4.0 * abs_f32(p - 0.5)
}

#[inline]
fn fast_tanh_local(x: f32) -> f32 {
    if !x.is_finite() {
        return 0.0;
    }
    let c = x.clamp(-3.5, 3.5);
    let x2 = c * c;
    (c * (27.0 + x2) / (27.0 + 9.0 * x2)).clamp(-1.0, 1.0)
}

/// Polynomial approximation of `2^x` over `[-16, +16]`.
#[inline]
pub fn exp2_fast(x: f32) -> f32 {
    if !x.is_finite() {
        return 1.0;
    }
    let clamped = x.clamp(-16.0, 16.0);
    let whole = floor_f32(clamped) as i32;
    let frac = clamped - whole as f32;
    let poly = 1.0
        + frac
            * (0.693_147_2
                + frac
                    * (0.240_226_5
                        + frac
                            * (0.055_504_1
                                + frac * (0.009_618_13 + frac * (0.001_333_36 + frac * 0.000_154_04)))));
    let scale = if whole >= 0 {
        (1u32 << (whole as u32)) as f32
    } else {
        1.0 / ((1u32 << ((-whole) as u32)) as f32)
    };
    scale * poly
}

#[inline]
pub fn cents_to_ratio(cents: f32) -> f32 {
    exp2_fast(cents * (1.0 / 1200.0))
}

#[inline]
pub fn midi_key_to_hz(midi_note_cents_from_c4: f32) -> f32 {
    261.625_58 * exp2_fast(midi_note_cents_from_c4 * (1.0 / 1200.0))
}

#[inline]
pub fn db_to_linear(db: f32) -> f32 {
    if db <= -95.5 {
        0.0
    } else {
        exp2_fast(db.clamp(-96.0, 48.0) * 0.166_096_4)
    }
}

#[inline]
fn pow10_fast(x: f32) -> f32 {
    exp2_fast(x.clamp(-4.0, 4.0) * 3.321_928)
}

#[inline]
fn poly_blep(phase: f32, dt: f32) -> f32 {
    if dt <= 0.0 {
        0.0
    } else if phase < dt {
        let t = phase / dt;
        t + t - t * t - 1.0
    } else if phase > 1.0 - dt {
        let t = (phase - 1.0) / dt;
        t * t + t + t + 1.0
    } else {
        0.0
    }
}

#[inline]
fn bandlimited_saw(phase: f32, dt: f32) -> f32 {
    (2.0 * phase - 1.0 - poly_blep(phase, dt.min(0.49))).clamp(-1.0, 1.0)
}

#[inline]
fn bandlimited_square(phase: f32, dt: f32, width: f32) -> f32 {
    let w = width.clamp(0.05, 0.95);
    let raw = if phase < w { 1.0 } else { -1.0 };
    let mut s = raw + poly_blep(phase, dt.min(0.49));
    s -= poly_blep(wrap_unit(phase + 1.0 - w), dt.min(0.49));
    s.clamp(-1.0, 1.0)
}

#[inline]
fn tan_pi_fc(fc_over_sr: f32) -> f32 {
    let f = fc_over_sr.clamp(0.000_05, 0.465);
    let x = PI * f;
    let x2 = x * x;
    x * (15.0 - x2) / (15.0 - 6.0 * x2)
}

#[inline]
fn flush_denormal(x: f32) -> f32 {
    if !x.is_finite() || abs_f32(x) < 1.0e-20 {
        0.0
    } else {
        x
    }
}

#[inline]
fn next_rng(state: &mut u32) -> f32 {
    let mut x = if *state == 0 { 0x9e37_79b9 } else { *state };
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    *state = x;
    (x as i32 as f32) * (1.0 / 2_147_483_648.0)
}

// ============================================================================
// Compact Log-Time & Rate Lookup Helpers
// ============================================================================

/// Converts a compact 1-byte time index (`0..=255`) into seconds (`0.0 s` .. `60.0 s`).
#[inline]
pub fn decode_env_time_seconds(code: u8) -> f32 {
    if code == 0 {
        0.0
    } else if code <= 20 {
        code as f32 * 0.001
    } else {
        let norm = (code - 20) as f32 * (1.0 / 235.0);
        0.020 * exp2_fast(norm * 11.550_747)
    }
}

/// Encodes milliseconds (`0..=60_000 ms`) into the nearest `u8` envelope/ASR time byte.
pub fn encode_env_time_ms(ms: u32) -> u8 {
    if ms == 0 {
        return 0;
    }
    if ms <= 20 {
        return ms as u8;
    }
    let target_s = (ms as f32 * 0.001).min(60.0);
    let mut lo = 21u8;
    let mut hi = 255u8;
    while lo < hi {
        let mid = ((lo as u16 + hi as u16) / 2) as u8;
        if decode_env_time_seconds(mid) < target_s {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    lo
}

/// Converts a compact `u8` LFO rate byte (`0..=255`) into Hz (`0.00 Hz` .. `25.00 Hz`).
#[inline]
pub fn decode_lfo_rate_hz(code: u8) -> f32 {
    if code == 0 {
        0.0
    } else {
        let norm = code as f32 * (1.0 / 255.0);
        0.04 + 24.96 * norm * norm
    }
}

/// Encodes an LFO rate in Hz (`0.0..=25.0`) into a compact `u8` byte.
pub fn encode_lfo_rate_hz(hz: f32) -> u8 {
    if !hz.is_finite() || hz <= 0.01 {
        return 0;
    }
    let clamped = hz.clamp(0.04, 25.0);
    let mut best = 1u8;
    let mut best_err = 1.0e9_f32;
    let mut c = 1u8;
    loop {
        let err = abs_f32(decode_lfo_rate_hz(c) - clamped);
        if err < best_err {
            best_err = err;
            best = c;
        }
        if c == 255 {
            break;
        }
        c += 1;
    }
    best
}

// ============================================================================
// Control Sources, LFO Shapes, ASRs, Envelopes & All 55 FUN Equations
// ============================================================================

/// Kurzweil K2000 V.A.S.T. Control Source enumeration (`Src1`, `Src2`, `DptCtl`, `FUN` inputs).
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlSource {
    Off = 0,
    On = 1,
    NegOn = 2,
    ModWheel = 3,
    BiModWheel = 4,
    PitchWheel = 5,
    AbsPitchWheel = 6,
    DataSlider = 7,
    BiDataSlider = 8,
    FootPedal = 9,
    VolumeCc7 = 10,
    PanCc10 = 11,
    ExpressionCc11 = 12,
    AuxBend1 = 13,
    AuxBend2 = 14,
    SustainSw = 15,
    SostenutoSw = 16,
    FreezeSw = 17,
    MonoPressure = 18,
    BiMonoPressure = 19,
    PolyPressure = 20,
    BiPolyPressure = 21,
    KeyNum = 22,
    BiKeyNum = 23,
    AttVel = 24,
    BiAttVel = 25,
    RelVel = 26,
    VTrig1 = 27,
    VTrig2 = 28,
    NoteState = 29,
    KeyState = 30,
    ChanState = 31,
    LoopState = 32,
    PlaybackRate = 33,
    ChanCount = 34,
    RandV1 = 35,
    RandV2 = 36,
    GRandV1 = 37,
    GRandV2 = 38,
    Asr1 = 39,
    Asr2 = 40,
    Lfo1 = 41,
    Lfo1Phase = 42,
    Lfo2 = 43,
    Lfo2Phase = 44,
    AmpEnv = 45,
    Env2 = 46,
    Env3 = 47,
    Fun1 = 48,
    Fun2 = 49,
    Fun3 = 50,
    Fun4 = 51,
    /// Clean-room Leviathan integration: unipolar 8-bit ByteBus word (`0..255` -> `0.0..1.0`).
    ByteBus = 52,
    /// Clean-room Leviathan integration: bipolar 8-bit ByteBus word (`0..255` -> `-1.0..+1.0`).
    BiByteBus = 53,
    ConstNeg75 = 54,
    ConstNeg50 = 55,
    ConstNeg25 = 56,
    ConstPos10 = 57,
    ConstPos25 = 58,
    ConstPos50 = 59,
    ConstPos75 = 60,
    ConstPos90 = 61,
}

impl Default for ControlSource {
    fn default() -> Self {
        Self::Off
    }
}

impl ControlSource {
    #[inline]
    pub const fn is_unipolar(self) -> bool {
        matches!(
            self,
            Self::Off
                | Self::On
                | Self::ModWheel
                | Self::AbsPitchWheel
                | Self::DataSlider
                | Self::FootPedal
                | Self::VolumeCc7
                | Self::ExpressionCc11
                | Self::SustainSw
                | Self::SostenutoSw
                | Self::FreezeSw
                | Self::MonoPressure
                | Self::PolyPressure
                | Self::KeyNum
                | Self::AttVel
                | Self::RelVel
                | Self::VTrig1
                | Self::VTrig2
                | Self::NoteState
                | Self::KeyState
                | Self::ChanState
                | Self::LoopState
                | Self::ChanCount
                | Self::Asr1
                | Self::Asr2
                | Self::AmpEnv
                | Self::ByteBus
                | Self::ConstPos10
                | Self::ConstPos25
                | Self::ConstPos50
                | Self::ConstPos75
                | Self::ConstPos90
        )
    }
}

/// All 26 Kurzweil K2000 LFO waveform shapes (`Chapter 4: LFO Shapes` in Reference Guide).
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LfoShape {
    None = 0,
    Sine = 1,
    PosSine = 2,
    Square = 3,
    PosSquare = 4,
    Triangle = 5,
    PosTriangle = 6,
    RiseSaw = 7,
    PosRiseSaw = 8,
    FallSaw = 9,
    PosFallSaw = 10,
    Step3 = 11,
    PosStep3 = 12,
    Step4 = 13,
    PosStep4 = 14,
    Step5 = 15,
    PosStep5 = 16,
    Step6 = 17,
    PosStep6 = 18,
    Step7 = 19,
    PosStep7 = 20,
    Step8 = 21,
    PosStep8 = 22,
    Step10 = 23,
    PosStep10 = 24,
    Step12 = 25,
    PosStep12 = 26,
}

impl Default for LfoShape {
    fn default() -> Self {
        Self::Sine
    }
}

impl LfoShape {
    #[inline]
    pub fn evaluate(self, phase_turns: f32) -> f32 {
        let p = wrap_unit(phase_turns);
        let step_bipolar = |n: u32| -> f32 {
            let idx = ((p * n as f32) as u32).min(n - 1);
            if n <= 1 {
                0.0
            } else {
                2.0 * (idx as f32 / (n - 1) as f32) - 1.0
            }
        };
        let to_pos = |b: f32| 0.5 * (b + 1.0);
        match self {
            Self::None => 0.0,
            Self::Sine => sin_turns(p),
            Self::PosSine => to_pos(sin_turns(p)),
            Self::Square => if p < 0.5 { 1.0 } else { -1.0 },
            Self::PosSquare => if p < 0.5 { 1.0 } else { 0.0 },
            Self::Triangle => tri_turns(p),
            Self::PosTriangle => to_pos(tri_turns(p)),
            Self::RiseSaw => 2.0 * p - 1.0,
            Self::PosRiseSaw => p,
            Self::FallSaw => 1.0 - 2.0 * p,
            Self::PosFallSaw => 1.0 - p,
            Self::Step3 => step_bipolar(3),
            Self::PosStep3 => to_pos(step_bipolar(3)),
            Self::Step4 => step_bipolar(4),
            Self::PosStep4 => to_pos(step_bipolar(4)),
            Self::Step5 => step_bipolar(5),
            Self::PosStep5 => to_pos(step_bipolar(5)),
            Self::Step6 => step_bipolar(6),
            Self::PosStep6 => to_pos(step_bipolar(6)),
            Self::Step7 => step_bipolar(7),
            Self::PosStep7 => to_pos(step_bipolar(7)),
            Self::Step8 => step_bipolar(8),
            Self::PosStep8 => to_pos(step_bipolar(8)),
            Self::Step10 => step_bipolar(10),
            Self::PosStep10 => to_pos(step_bipolar(10)),
            Self::Step12 => step_bipolar(12),
            Self::PosStep12 => to_pos(step_bipolar(12)),
        }
    }
}

/// Kurzweil ASR sustain mode (`Normal`, `Hold`, `Repeat`).
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AsrMode {
    Normal = 0,
    Hold = 1,
    Repeat = 2,
}

impl Default for AsrMode {
    fn default() -> Self {
        Self::Hold
    }
}

/// 7-stage envelope loop behavior (`Off`, `Forward 1..3`, `BiDirectional 1..3`).
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnvLoopMode {
    Off = 0,
    Forward1 = 1,
    Forward2 = 2,
    Forward3 = 3,
    BiDir1 = 4,
    BiDir2 = 5,
    BiDir3 = 6,
}

impl Default for EnvLoopMode {
    fn default() -> Self {
        Self::Off
    }
}

/// Complete Kurzweil V.A.S.T. FUN Equation catalog (55 equations, evaluated in `[-1.0, +1.0]`).
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FunEquation {
    Add = 0,
    Sub = 1,
    HalfSum = 2,
    HalfAPlusB = 3,
    QuarterAPlusHalfB = 4,
    APlusTwoBDiv3 = 5,
    Mul = 6,
    NegMul = 7,
    Exp10 = 8,
    AbsSum = 9,
    AbsDiff = 10,
    Min = 11,
    Max = 12,
    QuantizeBToA = 13,
    Lowpass = 14,
    Hipass = 15,
    BDivOneMinusA = 16,
    ABMinusY = 17,
    SumSquared = 18,
    SinSum = 19,
    CosSum = 20,
    TriSum = 21,
    Warp1 = 22,
    Warp2 = 23,
    Warp3 = 24,
    Warp4 = 25,
    Warp5 = 26,
    Warp6 = 27,
    Warp7 = 28,
    Warp8 = 29,
    And = 30,
    Or = 31,
    Xor = 32,
    BGreaterA = 33,
    RampAdd = 34,
    RampSub = 35,
    RampHalfSum = 36,
    RampQuarterSum = 37,
    RampMul = 38,
    RampNegMul = 39,
    RampExp10 = 40,
    ChaosAYPlusB = 41,
    ChaosAYLinearB = 42,
    ChaosAPlus1YPlusB = 43,
    ChaosYPlusAYPlusB = 44,
    ChaosAAbsYPlusB = 45,
    SampleBOnA = 46,
    SampleBOnNotA = 47,
    TrackBWhileA = 48,
    TrackBWhileNotA = 49,
    DiodeSub = 50,
    DiodePlusHalf = 51,
    DiodeMinusHalf = 52,
    DiodePlusQuarter = 53,
    DiodeMinusQuarter = 54,
}

impl Default for FunEquation {
    fn default() -> Self {
        Self::Add
    }
}

impl FunEquation {
    pub const COUNT: usize = 55;

    pub fn from_index(idx: usize) -> Self {
        match idx % Self::COUNT {
            0 => Self::Add,
            1 => Self::Sub,
            2 => Self::HalfSum,
            3 => Self::HalfAPlusB,
            4 => Self::QuarterAPlusHalfB,
            5 => Self::APlusTwoBDiv3,
            6 => Self::Mul,
            7 => Self::NegMul,
            8 => Self::Exp10,
            9 => Self::AbsSum,
            10 => Self::AbsDiff,
            11 => Self::Min,
            12 => Self::Max,
            13 => Self::QuantizeBToA,
            14 => Self::Lowpass,
            15 => Self::Hipass,
            16 => Self::BDivOneMinusA,
            17 => Self::ABMinusY,
            18 => Self::SumSquared,
            19 => Self::SinSum,
            20 => Self::CosSum,
            21 => Self::TriSum,
            22 => Self::Warp1,
            23 => Self::Warp2,
            24 => Self::Warp3,
            25 => Self::Warp4,
            26 => Self::Warp5,
            27 => Self::Warp6,
            28 => Self::Warp7,
            29 => Self::Warp8,
            30 => Self::And,
            31 => Self::Or,
            32 => Self::Xor,
            33 => Self::BGreaterA,
            34 => Self::RampAdd,
            35 => Self::RampSub,
            36 => Self::RampHalfSum,
            37 => Self::RampQuarterSum,
            38 => Self::RampMul,
            39 => Self::RampNegMul,
            40 => Self::RampExp10,
            41 => Self::ChaosAYPlusB,
            42 => Self::ChaosAYLinearB,
            43 => Self::ChaosAPlus1YPlusB,
            44 => Self::ChaosYPlusAYPlusB,
            45 => Self::ChaosAAbsYPlusB,
            46 => Self::SampleBOnA,
            47 => Self::SampleBOnNotA,
            48 => Self::TrackBWhileA,
            49 => Self::TrackBWhileNotA,
            50 => Self::DiodeSub,
            51 => Self::DiodePlusHalf,
            52 => Self::DiodeMinusHalf,
            53 => Self::DiodePlusQuarter,
            _ => Self::DiodeMinusQuarter,
        }
    }
}

// ============================================================================
// All K2000 V.A.S.T. DSP Function Blocks & 31-Algorithm Flags
// ============================================================================

/// Selectable DSP functions for V.A.S.T. algorithm blocks (`F1`..`F4`).
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DspFunc {
    None = 0,
    // 3-Slot Blocks (Algorithm 1)
    HiFreqStimulator = 1,
    ParametricEq = 2,
    SteepResonantBass = 3,
    FourPoleLowpassSep = 4,
    FourPoleHighpassSep = 5,
    TwinPeaksBandpass = 6,
    DoubleNotchSep = 7,
    // 2-Slot Filter / Tone / Shaper / ModOsc Blocks
    TwoPoleLowpass = 8,
    BandpassFilt = 9,
    NotchFilter = 10,
    TwoPoleAllpass = 11,
    ParaBass = 12,
    ParaTreble = 13,
    ParaMid = 14,
    TwoParamShaper = 15,
    ShapeModOsc = 16,
    AmpModOsc = 17,
    PlusShapeModOsc = 18,
    MulShapeModOsc = 19,
    // 2-Slot Split-Output Final Blocks (F3..F4)
    AmpUAmpL = 20,
    BalAmp = 21,
    // 1-Slot Filters
    Lopass = 22,
    Hipass = 23,
    Alpass = 24,
    LpClip = 25,
    Lp2Res = 26,
    Lopas2 = 27,
    Hipas2 = 28,
    Band2 = 29,
    Notch2 = 30,
    LpGate = 31,
    // 1-Slot Nonlinearities
    Shaper = 32,
    Shape2 = 33,
    Dist = 34,
    Wrap = 35,
    Pwm = 36,
    // 1-Slot Waveforms & Added Waveforms
    Sine = 37,
    LfSin = 38,
    Saw = 39,
    LfSaw = 40,
    Square = 41,
    LfSqr = 42,
    SinePlus = 43,
    SawPlus = 44,
    NoisePlus = 45,
    SwShp = 46,
    SwDst = 47,
    SyncMaster = 48,
    SyncSlave = 49,
    // 1-Slot Gain, Panner, Crossfade & Nonlinear Mixers
    Gain = 50,
    Panner = 51,
    XFade = 52,
    PlusGain = 53,
    MulGain = 54,
    AmpMod = 55,
    // Final 1-Slot Amp / Mixer Blocks (F4)
    Amp = 56,
    PlusAmp = 57,
    MulAmp = 58,
    ShaperAmp = 59,
}

impl Default for DspFunc {
    fn default() -> Self {
        Self::None
    }
}

/// Returns `true` when `alg` (`1..=31`) is one of the 9 K2000 split-wire stereo output algorithms:
/// `Algorithms 2, 3, 13, 14, 15, 24, 25, 26, 31`.
#[inline]
pub const fn algorithm_is_split_output(alg: u8) -> bool {
    matches!(alg, 2 | 3 | 13 | 14 | 15 | 24 | 25 | 26 | 31)
}

/// Returns `true` when `alg` (`1..=31`) is one of the 6 Hard-Sync algorithms (`Algorithms 26..=31`).
#[inline]
pub const fn algorithm_is_hard_sync(alg: u8) -> bool {
    alg >= 26 && alg <= 31
}

// ============================================================================
// Keymaps, Layer Zones, Compact Control Pages & 3-Layer Program Structure
// ============================================================================

/// Clean-room Keymap IDs (`1..=19` synthesized multi-root / OTIS WaveROM + `100..=115` SampleBank).
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeymapId {
    Silence = 0,
    GrandPiano = 1,
    DualElecPiano = 2,
    Clavinet = 3,
    DrawbarOrgan = 4,
    EnsembleStrings = 5,
    VocalChoir = 6,
    AcousticGuitar = 7,
    ElecPickBass = 8,
    SlapBass = 9,
    SynthBrass = 10,
    CrystalBell = 11,
    OtisTranswaveBright = 12,
    OtisTranswaveWarm = 13,
    Sawtooth = 14,
    SquareWave = 15,
    SineWave = 16,
    TriangleWave = 17,
    SuperSaw = 18,
    WhiteNoise = 19,
    SampleBank0 = 100,
    SampleBank1 = 101,
    SampleBank2 = 102,
    SampleBank3 = 103,
}

impl Default for KeymapId {
    fn default() -> Self {
        Self::GrandPiano
    }
}

/// Keymap playback direction / source mode (`KEYMAP` page `PlayBackMode`).
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaybackMode {
    Normal = 0,
    Reverse = 1,
    BiDirectional = 2,
    Noise = 3,
    LiveInput = 4,
}

impl Default for PlaybackMode {
    fn default() -> Self {
        Self::Normal
    }
}

/// Layer `OUTPUT` pan mode (`Fixed`, `+MIDI`, `Auto` key-spread, `Reverse` key-spread).
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanMode {
    Fixed = 0,
    PlusMidi = 1,
    AutoKey = 2,
    ReverseKey = 3,
}

impl Default for PanMode {
    fn default() -> Self {
        Self::PlusMidi
    }
}

/// Compact 12-byte K2000 DSP Control Page (`PITCH`, `F1`, `F2`, `F3`, `F4 AMP`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ControlPage {
    pub coarse: i16,
    pub src1_depth: i16,
    pub fine: i8,
    pub key_trk: i8,
    pub vel_trk: i8,
    pub min_depth: i8,
    pub max_depth: i8,
    pub src1: ControlSource,
    pub src2: ControlSource,
    pub dpt_ctl: ControlSource,
}

impl ControlPage {
    pub const fn pitch_default() -> Self {
        Self {
            coarse: 0,
            src1_depth: 0,
            fine: 0,
            key_trk: 0,
            vel_trk: 0,
            min_depth: 0,
            max_depth: 0,
            src1: ControlSource::Off,
            src2: ControlSource::Off,
            dpt_ctl: ControlSource::ModWheel,
        }
    }

    pub const fn amp_default() -> Self {
        Self {
            coarse: 60,
            src1_depth: 0,
            fine: 0,
            key_trk: 0,
            vel_trk: 40,
            min_depth: 0,
            max_depth: 0,
            src1: ControlSource::Off,
            src2: ControlSource::Off,
            dpt_ctl: ControlSource::ModWheel,
        }
    }

    pub const fn freq_cents(cents_from_c4: i16, key_trk_2ct: i8) -> Self {
        Self {
            coarse: cents_from_c4,
            src1_depth: 0,
            fine: 0,
            key_trk: key_trk_2ct,
            vel_trk: 0,
            min_depth: 0,
            max_depth: 0,
            src1: ControlSource::Off,
            src2: ControlSource::Off,
            dpt_ctl: ControlSource::Off,
        }
    }
}

/// 15-byte 7-stage K2000 envelope (`Att1..Att3`, `Dec1`, `Rel1..Rel3` + `Loop` + `Natural`/`User`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Envelope7 {
    pub times: [u8; 7],
    pub levels: [i8; 7],
    /// Bits `0..3`: `EnvLoopMode`, bits `3..6`: loop count (`0 = Inf`, `1..=7`),
    /// bit `6`: `natural`, bit `7`: `exponential_attack`.
    pub cfg: u8,
}

impl Default for Envelope7 {
    fn default() -> Self {
        Self::amp_default()
    }
}

impl Envelope7 {
    pub const fn amp_default() -> Self {
        Self {
            times: [5, 0, 0, 140, 95, 0, 0],
            levels: [100, 100, 100, 85, 0, 0, 0],
            cfg: 0x80, // User + exponential attack
        }
    }

    pub const fn bipolar_idle() -> Self {
        Self {
            times: [0; 7],
            levels: [0; 7],
            cfg: 0,
        }
    }

    #[inline]
    pub const fn with_loop(mut self, mode: EnvLoopMode, count: u8) -> Self {
        let c = if count > 7 { 7 } else { count };
        self.cfg = (self.cfg & 0xc0) | (mode as u8 & 0x07) | (c << 3);
        self
    }

    #[inline]
    pub const fn loop_mode(self) -> EnvLoopMode {
        match self.cfg & 0x07 {
            1 => EnvLoopMode::Forward1,
            2 => EnvLoopMode::Forward2,
            3 => EnvLoopMode::Forward3,
            4 => EnvLoopMode::BiDir1,
            5 => EnvLoopMode::BiDir2,
            6 => EnvLoopMode::BiDir3,
            _ => EnvLoopMode::Off,
        }
    }

    #[inline]
    pub const fn loop_count(self) -> u8 {
        (self.cfg >> 3) & 0x07
    }

    #[inline]
    pub const fn is_natural(self) -> bool {
        self.cfg & 0x40 != 0
    }

    #[inline]
    pub const fn is_exp_attack(self) -> bool {
        self.cfg & 0x80 != 0
    }
}

/// 5-byte LFO specification (`LFO1`, `LFO2`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LfoSpec {
    pub min_rate: u8,
    pub max_rate: u8,
    pub rate_ctl: ControlSource,
    pub shape: LfoShape,
    pub phase: u8,
}

/// 5-byte ASR specification (`ASR1`, `ASR2`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AsrSpec {
    pub trig_ctl: ControlSource,
    pub mode: AsrMode,
    pub delay: u8,
    pub attack: u8,
    pub release: u8,
}

/// 3-byte FUN unit specification (`FUN1`..`FUN4`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FunSpec {
    pub input_a: ControlSource,
    pub input_b: ControlSource,
    pub equation: FunEquation,
}

/// 8-byte `KEYMAP` page specification.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeymapSpec {
    pub keymap1: KeymapId,
    pub keymap2: KeymapId,
    pub xpose_st: i8,
    pub timbre_shift_st: i8,
    pub key_trk_2ct: i8,
    pub vel_trk_st: i8,
    pub mode_flags: u8,
    pub alt_ctl: ControlSource,
}

impl Default for KeymapSpec {
    fn default() -> Self {
        Self {
            keymap1: KeymapId::GrandPiano,
            keymap2: KeymapId::Silence,
            xpose_st: 0,
            timbre_shift_st: 0,
            key_trk_2ct: 50,
            vel_trk_st: 0,
            mode_flags: 0,
            alt_ctl: ControlSource::Off,
        }
    }
}

impl KeymapSpec {
    #[inline]
    pub const fn playback_mode(self) -> PlaybackMode {
        match self.mode_flags & 0x07 {
            1 => PlaybackMode::Reverse,
            2 => PlaybackMode::BiDirectional,
            3 => PlaybackMode::Noise,
            4 => PlaybackMode::LiveInput,
            _ => PlaybackMode::Normal,
        }
    }

    #[inline]
    pub const fn is_stereo(self) -> bool {
        self.mode_flags & 0x08 != 0
    }

    #[inline]
    pub const fn is_alt_continuous(self) -> bool {
        self.mode_flags & 0x10 != 0
    }
}

/// Layer zone & pedal/trigger flags (`LAYER` page, 10 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LayerZone {
    pub lo_key: u8,
    pub hi_key: u8,
    pub lo_vel: u8,
    pub hi_vel: u8,
    pub enable_ctl: ControlSource,
    pub enable_min: u8,
    pub enable_max: u8,
    pub delay_ctl: ControlSource,
    pub max_delay: u8,
    pub flags: u8,
}

impl Default for LayerZone {
    fn default() -> Self {
        Self::enabled_full_range()
    }
}

impl LayerZone {
    pub const FLAG_ACTIVE: u8 = 1 << 0;
    pub const FLAG_OPAQUE: u8 = 1 << 1;
    pub const FLAG_ENABLE_REV: u8 = 1 << 2;
    pub const FLAG_TRIG_REV: u8 = 1 << 3;
    pub const FLAG_SUSTAIN: u8 = 1 << 4;
    pub const FLAG_SOSTENUTO: u8 = 1 << 5;
    pub const FLAG_FREEZE: u8 = 1 << 6;
    pub const FLAG_HOLD_THROUGH_ATTACK: u8 = 1 << 7;

    pub const fn enabled_full_range() -> Self {
        Self {
            lo_key: 0,
            hi_key: 127,
            lo_vel: 1,
            hi_vel: 127,
            enable_ctl: ControlSource::On,
            enable_min: 64,
            enable_max: 127,
            delay_ctl: ControlSource::Off,
            max_delay: 0,
            flags: Self::FLAG_ACTIVE
                | Self::FLAG_SUSTAIN
                | Self::FLAG_SOSTENUTO
                | Self::FLAG_FREEZE,
        }
    }

    pub const fn disabled() -> Self {
        Self {
            flags: 0,
            ..Self::enabled_full_range()
        }
    }

    #[inline]
    pub const fn is_populated(self) -> bool {
        self.flags & Self::FLAG_ACTIVE != 0
    }
}

/// 6-byte `OUTPUT` page routing (dual-wire Upper/Lower panning, gains, crossfade & bus pair).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LayerOutput {
    pub upper_pan: i8,
    pub lower_pan: i8,
    pub upper_gain_db: i8,
    pub lower_gain_db: i8,
    pub pan_mode_pair: u8,
    pub xfade_ctl: ControlSource,
}

impl Default for LayerOutput {
    fn default() -> Self {
        Self {
            upper_pan: 0,
            lower_pan: 0,
            upper_gain_db: 0,
            lower_gain_db: 0,
            pan_mode_pair: PanMode::PlusMidi as u8,
            xfade_ctl: ControlSource::Off,
        }
    }
}

impl LayerOutput {
    #[inline]
    pub const fn pan_mode(self) -> PanMode {
        match self.pan_mode_pair & 0x03 {
            0 => PanMode::Fixed,
            1 => PanMode::PlusMidi,
            2 => PanMode::AutoKey,
            _ => PanMode::ReverseKey,
        }
    }

    #[inline]
    pub const fn out_pair(self) -> u8 {
        (self.pan_mode_pair >> 2) & 0x03
    }
}

/// 6-byte `ENVCTL` envelope rate modulation + 20 ms `Impact` transient boost.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EnvControl {
    pub att_rate_adj: i8,
    pub dec_rate_adj: i8,
    pub rel_rate_adj: i8,
    pub rate_src: ControlSource,
    pub rate_depth: i8,
    pub impact_half_db: i8,
}

/// Complete single K2000 V.A.S.T. Layer specification (`172` bytes exact, `#[repr(C)]`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct K2000Layer {
    pub pages: [ControlPage; 5],
    pub envs: [Envelope7; 3],
    pub funs: [FunSpec; FUN_UNITS],
    pub lfos: [LfoSpec; 2],
    pub asrs: [AsrSpec; 2],
    pub keymap: KeymapSpec,
    pub zone: LayerZone,
    pub output: LayerOutput,
    pub env_ctl: EnvControl,
    pub algorithm: u8,
    pub blocks: [DspFunc; 4],
    pub block_pads: u8,
    pub vtrigs: u8,
    pub pb_override_st: i8,
}

const _: () = assert!(core::mem::size_of::<K2000Layer>() <= 176);

impl Default for K2000Layer {
    fn default() -> Self {
        Self::default_program_199()
    }
}

impl K2000Layer {
    pub const fn default_program_199() -> Self {
        Self {
            pages: [
                ControlPage::pitch_default(),
                ControlPage::freq_cents(0, 0),
                ControlPage::freq_cents(0, 0),
                ControlPage::freq_cents(0, 0),
                ControlPage::amp_default(),
            ],
            envs: [
                Envelope7::amp_default(),
                Envelope7::bipolar_idle(),
                Envelope7::bipolar_idle(),
            ],
            funs: [
                FunSpec {
                    input_a: ControlSource::Off,
                    input_b: ControlSource::Off,
                    equation: FunEquation::Add,
                };
                FUN_UNITS
            ],
            lfos: [
                LfoSpec {
                    min_rate: 80,
                    max_rate: 140,
                    rate_ctl: ControlSource::Off,
                    shape: LfoShape::Sine,
                    phase: 0,
                },
                LfoSpec {
                    min_rate: 45,
                    max_rate: 95,
                    rate_ctl: ControlSource::Off,
                    shape: LfoShape::Triangle,
                    phase: 64,
                },
            ],
            asrs: [
                AsrSpec {
                    trig_ctl: ControlSource::On,
                    mode: AsrMode::Hold,
                    delay: 0,
                    attack: 40,
                    release: 60,
                },
                AsrSpec {
                    trig_ctl: ControlSource::On,
                    mode: AsrMode::Repeat,
                    delay: 0,
                    attack: 70,
                    release: 70,
                },
            ],
            keymap: KeymapSpec {
                keymap1: KeymapId::GrandPiano,
                keymap2: KeymapId::Silence,
                xpose_st: 0,
                timbre_shift_st: 0,
                key_trk_2ct: 50,
                vel_trk_st: 0,
                mode_flags: 0,
                alt_ctl: ControlSource::Off,
            },
            zone: LayerZone::enabled_full_range(),
            output: LayerOutput {
                upper_pan: 0,
                lower_pan: 0,
                upper_gain_db: 0,
                lower_gain_db: 0,
                pan_mode_pair: PanMode::PlusMidi as u8,
                xfade_ctl: ControlSource::Off,
            },
            env_ctl: EnvControl {
                att_rate_adj: 0,
                dec_rate_adj: 0,
                rel_rate_adj: 0,
                rate_src: ControlSource::Off,
                rate_depth: 0,
                impact_half_db: 0,
            },
            algorithm: 1,
            blocks: [DspFunc::None, DspFunc::None, DspFunc::None, DspFunc::Amp],
            block_pads: 0,
            vtrigs: 0x44,
            pb_override_st: 0,
        }
    }

    pub const fn unpopulated() -> Self {
        let mut l = Self::default_program_199();
        l.zone = LayerZone::disabled();
        l
    }

    #[inline]
    pub const fn pad_gain(self, slot_f1_to_f4: usize) -> f32 {
        let code = (self.block_pads >> ((slot_f1_to_f4 & 3) * 2)) & 0x03;
        match code {
            0 => 1.0,
            1 => 0.501_187_2,
            2 => 0.251_188_6,
            _ => 0.125_892_5,
        }
    }
}

/// Program-wide `COMMON` page parameters (`6` bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProgramCommon {
    pub flags: u8,
    pub portamento_rate: u8,
    pub bend_range_st: i8,
    pub out_gain_db: i8,
    pub intonation: u8,
    pub intonation_key: u8,
}

impl Default for ProgramCommon {
    fn default() -> Self {
        Self {
            flags: Self::FLAG_ATTACK_PORTAMENTO,
            portamento_rate: 135, // approximately 70 keys/second in the software encoding
            bend_range_st: 2,
            out_gain_db: 0,
            intonation: 0,
            intonation_key: 0,
        }
    }
}

impl ProgramCommon {
    pub const FLAG_GLOBALS: u8 = 1 << 0;
    pub const FLAG_MONOPHONIC: u8 = 1 << 1;
    pub const FLAG_LEGATO: u8 = 1 << 2;
    pub const FLAG_PORTAMENTO: u8 = 1 << 3;
    pub const FLAG_ATTACK_PORTAMENTO: u8 = 1 << 4;

    /// Software logarithmic index, not a Kurzweil program-file byte.
    /// 0 = 1 key/s; 255 = 3000 keys/s.
    pub fn portamento_keys_per_second(self)->f32 {decode_portamento_rate(self.portamento_rate)}
}

pub fn decode_portamento_rate(code:u8)->f32{
    if code==255{return 3000.0;}
    exp2_fast(11.550747* f32::from(code)/255.0)
}
pub fn encode_portamento_rate(keys_per_second:f32)->u8{
    if !keys_per_second.is_finite(){return 135;}
    let target=keys_per_second.clamp(1.0,3000.0);
    let mut best=0;let mut error=f32::INFINITY;
    for i in 0..=255u8{
        let e=abs_f32(decode_portamento_rate(i)-target);
        if e<error{best=i;error=e;}
    }
    best
}

/// Complete 3-layer Kurzweil K2000 Program (`522` bytes, sized for the per-lane `SynthRack` voice state).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct K2000Program {
    pub layers: [K2000Layer; PROGRAM_LAYERS],
    pub common: ProgramCommon,
}

const _: () = assert!(core::mem::size_of::<K2000Program>() <= 544);

impl Default for K2000Program {
    fn default()->Self {Self{layers:[K2000Layer::default(),K2000Layer::unpopulated(),K2000Layer::unpopulated()],common:ProgramCommon::default()}}
}

impl K2000Program {
    pub fn is_valid(&self) -> bool {
        self.layers
            .iter()
            .all(|l| (1..=31).contains(&l.algorithm) && l.zone.lo_key <= l.zone.hi_key
                && l.zone.hi_key<=127 && l.zone.lo_vel<=l.zone.hi_vel && l.zone.hi_vel<=127
                && l.zone.enable_min<=l.zone.enable_max && l.zone.enable_max<=127
                && (!l.zone.is_populated() || (l.zone.flags & LayerZone::FLAG_TRIG_REV == 0 && layout::validate(l.algorithm,l.blocks).is_ok()))
                && l.envs.iter().all(|e| e.levels.iter().all(|v|(-100..=100).contains(v))))
    }

    pub fn from_preset(preset: K2000Preset) -> Self {
        preset.build()
    }

    /// Synthesizes a single-layer K2000 program mapped from `VastFunSynth`'s 8 tracker controls,
    /// spanning all 31 V.A.S.T. algorithms and all 55 FUN equations.
    pub fn from_vast_macros(params: &[f32; SOUND_PARAMS]) -> Self {
        let [alg_p, warp_p, eq_p, depth_p, lfo_p, cut_p, res_p, dec_p] = *params;
        let alg = (1 + ((alg_p.clamp(0.0, 0.9999) * 31.0) as u8)).clamp(1, 31);
        let eq = FunEquation::from_index((eq_p.clamp(0.0, 0.9999) * 55.0) as usize);
        let mut layer = K2000Layer::default_program_199();
        layer.algorithm = alg;
        layer.keymap.keymap1 = KeymapId::OtisTranswaveBright;
        layer.lfos[0].min_rate = encode_lfo_rate_hz(0.08 + 18.0 * lfo_p * lfo_p);
        layer.lfos[0].shape = LfoShape::Sine;
        layer.funs[0] = FunSpec {
            input_a: ControlSource::Lfo1,
            input_b: ControlSource::AmpEnv,
            equation: eq,
        };
        let dec_ms = (25.0 + 2800.0 * dec_p * dec_p) as u32;
        layer.envs[0].times = [
            4,
            0,
            0,
            encode_env_time_ms(dec_ms),
            encode_env_time_ms(dec_ms / 2 + 40),
            0,
            0,
        ];
        layer.envs[0].levels = [100, 100, 100, 45, 0, 0, 0];

        let cut_cents = (-2400.0 + 7800.0 * cut_p.clamp(0.0, 1.0)) as i16;
        let res_tenth_db = (res_p.clamp(0.0, 1.0) * 240.0) as i16;
        let drive_milli = (120.0 + 880.0 * warp_p.clamp(0.0, 1.0)) as i16;
        let fun_cents = (depth_p.clamp(0.0, 1.0) * 3600.0) as i16;

        populate_default_blocks_for_algorithm(
            &mut layer,
            alg,
            cut_cents,
            res_tenth_db,
            drive_milli,
            fun_cents,
        );

        Self {
            layers: [layer, K2000Layer::unpopulated(), K2000Layer::unpopulated()],
            common: ProgramCommon::default(),
        }
    }
}

fn populate_default_blocks_for_algorithm(
    layer: &mut K2000Layer,
    alg: u8,
    cut_cents: i16,
    res_tenth_db: i16,
    drive_milli: i16,
    fun_cents: i16,
) {
    layer.pages[1] = ControlPage {
        coarse: cut_cents,
        src1_depth: fun_cents,
        src1: ControlSource::Fun1,
        key_trk: 25,
        ..ControlPage::default()
    };
    layer.pages[2] = ControlPage {
        coarse: res_tenth_db,
        src1_depth: (fun_cents / 24).clamp(-120, 120),
        src1: ControlSource::Fun1,
        ..ControlPage::default()
    };
    layer.pages[3] = ControlPage {
        coarse: drive_milli,
        src1_depth: (fun_cents / 6).clamp(-600, 600),
        src1: ControlSource::Fun1,
        ..ControlPage::default()
    };
    layer.pages[4] = ControlPage::amp_default();

    layer.blocks = match alg {
        1 => [
            DspFunc::FourPoleLowpassSep,
            DspFunc::None,
            DspFunc::None,
            DspFunc::Amp,
        ],
        2 => {
            layer.pages[3].coarse = 0;
            layer.pages[3].src1 = ControlSource::Lfo1;
            layer.pages[3].src1_depth = 800;
            layer.output.upper_pan = -56;
            layer.output.lower_pan = 56;
            [
                DspFunc::TwoPoleLowpass,
                DspFunc::None,
                DspFunc::Panner,
                DspFunc::Amp,
            ]
        }
        3 => {
            layer.output.upper_pan = -52;
            layer.output.lower_pan = 52;
            layer.pages[3].coarse = 0;
            layer.pages[3].src1 = ControlSource::Fun1;
            layer.pages[3].src1_depth = 750;
            [
                DspFunc::TwoPoleLowpass,
                DspFunc::None,
                DspFunc::BalAmp,
                DspFunc::Amp,
            ]
        }
        4 => {
            layer.pages[3].coarse = drive_milli;
            [
                DspFunc::TwoPoleLowpass,
                DspFunc::None,
                DspFunc::Shaper,
                DspFunc::Amp,
            ]
        }
        5 => [
            DspFunc::TwoParamShaper,
            DspFunc::None,
            DspFunc::Lp2Res,
            DspFunc::Amp,
        ],
        6 | 7 => [
            DspFunc::TwoPoleLowpass,
            DspFunc::None,
            DspFunc::Shaper,
            DspFunc::PlusAmp,
        ],
        8 => {
            layer.pages[1].coarse = drive_milli;
            layer.pages[2].coarse = cut_cents;
            layer.pages[3].coarse = cut_cents + 600;
            [
                DspFunc::Shaper,
                DspFunc::Lopass,
                DspFunc::SwShp,
                DspFunc::Amp,
            ]
        }
        9 => {
            layer.pages[1].coarse = 500;
            layer.pages[2].coarse = 120;
            layer.pages[3].coarse = cut_cents;
            [DspFunc::Pwm, DspFunc::Dist, DspFunc::Lp2Res, DspFunc::Amp]
        }
        10 | 11 | 12 => {
            layer.pages[1].coarse = 0;
            layer.pages[1].key_trk = 50;
            layer.pages[2].coarse = 700;
            layer.pages[2].key_trk = 50;
            layer.pages[3].coarse = cut_cents;
            [
                DspFunc::SawPlus,
                DspFunc::Sine,
                DspFunc::Lopass,
                DspFunc::MulAmp,
            ]
        }
        13 => {
            layer.pages[1].coarse = drive_milli;
            layer.pages[2].coarse = cut_cents;
            layer.pages[3].coarse = 0;
            layer.pages[3].src1 = ControlSource::Lfo1;
            layer.pages[3].src1_depth = 850;
            layer.output.upper_pan = -60;
            layer.output.lower_pan = 60;
            [
                DspFunc::Shaper,
                DspFunc::Lopass,
                DspFunc::Panner,
                DspFunc::Amp,
            ]
        }
        14 | 15 => {
            layer.pages[1].coarse = cut_cents;
            layer.pages[2].coarse = drive_milli;
            layer.pages[3].coarse = 0;
            layer.output.upper_pan = -55;
            layer.output.lower_pan = 55;
            [
                DspFunc::Lopass,
                DspFunc::Shaper,
                DspFunc::BalAmp,
                DspFunc::Amp,
            ]
        }
        16 => {
            layer.pages[1].coarse = drive_milli;
            layer.pages[2].coarse = -1200;
            layer.pages[3].coarse = 90;
            [
                DspFunc::Wrap,
                DspFunc::ParaBass,
                DspFunc::None,
                DspFunc::Amp,
            ]
        }
        17 => {
            layer.pages[1].coarse = cut_cents;
            layer.pages[2].coarse = 0;
            layer.pages[2].key_trk = 50;
            [
                DspFunc::Lopass,
                DspFunc::ShapeModOsc,
                DspFunc::None,
                DspFunc::Amp,
            ]
        }
        18 => {
            layer.pages[1].coarse = drive_milli;
            layer.pages[2].coarse = 0;
            layer.pages[2].key_trk = 50;
            [
                DspFunc::Shaper,
                DspFunc::PlusShapeModOsc,
                DspFunc::None,
                DspFunc::Amp,
            ]
        }
        19 => {
            layer.pages[1].coarse = cut_cents;
            layer.pages[2].coarse = 0;
            layer.pages[2].key_trk = 50;
            [
                DspFunc::Lopas2,
                DspFunc::ShapeModOsc,
                DspFunc::None,
                DspFunc::Amp,
            ]
        }
        20 => {
            layer.pages[1].coarse = 1200;
            layer.pages[1].key_trk = 50;
            layer.pages[2].coarse = 0;
            layer.pages[3].coarse = cut_cents;
            [DspFunc::Saw, DspFunc::XFade, DspFunc::Lopass, DspFunc::Amp]
        }
        21 => {
            layer.pages[1].coarse = 700;
            layer.pages[1].key_trk = 50;
            layer.pages[2].coarse = 0;
            layer.pages[3].coarse = cut_cents;
            [
                DspFunc::Square,
                DspFunc::XFade,
                DspFunc::Lp2Res,
                DspFunc::Amp,
            ]
        }
        22 | 23 => {
            layer.pages[1].coarse = 0;
            layer.pages[1].key_trk = 50;
            layer.pages[2].coarse = 0;
            layer.pages[3].coarse = cut_cents;
            [
                DspFunc::SawPlus,
                DspFunc::PlusGain,
                DspFunc::Lopass,
                DspFunc::ShaperAmp,
            ]
        }
        24 => {
            layer.pages[1].coarse = 0;
            layer.pages[1].key_trk = 50;
            layer.pages[2].coarse = 0;
            layer.pages[3].coarse = 0;
            layer.pages[3].src1 = ControlSource::Fun1;
            layer.pages[3].src1_depth = 850;
            layer.output.upper_pan = -60;
            layer.output.lower_pan = 60;
            [
                DspFunc::SawPlus,
                DspFunc::XFade,
                DspFunc::Panner,
                DspFunc::Amp,
            ]
        }
        25 => {
            layer.pages[1].coarse = 0;
            layer.pages[1].key_trk = 50;
            layer.pages[2].coarse = 60;
            layer.pages[3].coarse = 0;
            layer.output.upper_pan = -58;
            layer.output.lower_pan = 58;
            [
                DspFunc::Sine,
                DspFunc::AmpMod,
                DspFunc::BalAmp,
                DspFunc::Amp,
            ]
        }
        26 => {
            layer.pages[1].coarse = 0;
            layer.pages[1].key_trk = 50;
            layer.pages[2].coarse = 1400;
            layer.pages[2].key_trk = 45;
            layer.pages[2].src1 = ControlSource::Fun1;
            layer.pages[2].src1_depth = fun_cents.max(900);
            layer.pages[3].coarse = 0;
            layer.pages[3].src1 = ControlSource::Lfo1;
            layer.pages[3].src1_depth = 800;
            layer.output.upper_pan = -58;
            layer.output.lower_pan = 58;
            [
                DspFunc::SyncMaster,
                DspFunc::SyncSlave,
                DspFunc::Panner,
                DspFunc::Amp,
            ]
        }
        27 => {
            layer.pages[1].coarse = 0;
            layer.pages[1].key_trk = 50;
            layer.pages[2].coarse = 1700;
            layer.pages[2].key_trk = 45;
            layer.pages[2].src1 = ControlSource::Fun1;
            layer.pages[2].src1_depth = fun_cents.max(900);
            layer.pages[3].coarse = cut_cents;
            [
                DspFunc::SyncMaster,
                DspFunc::SyncSlave,
                DspFunc::Lopass,
                DspFunc::Amp,
            ]
        }
        28 => {
            layer.pages[1].coarse = 0;
            layer.pages[1].key_trk = 50;
            layer.pages[2].coarse = 1900;
            layer.pages[2].key_trk = 45;
            layer.pages[2].src1 = ControlSource::Fun1;
            layer.pages[2].src1_depth = fun_cents.max(900);
            layer.pages[3].coarse = cut_cents;
            [
                DspFunc::SyncMaster,
                DspFunc::SyncSlave,
                DspFunc::Lp2Res,
                DspFunc::Amp,
            ]
        }
        29 | 30 => {
            layer.pages[1].coarse = 0;
            layer.pages[1].key_trk = 50;
            layer.pages[2].coarse = 1500;
            layer.pages[2].key_trk = 45;
            layer.pages[2].src1 = ControlSource::Fun1;
            layer.pages[2].src1_depth = fun_cents.max(900);
            layer.pages[3].coarse = cut_cents;
            [
                DspFunc::SyncMaster,
                DspFunc::SyncSlave,
                DspFunc::Lopass,
                DspFunc::ShaperAmp,
            ]
        }
        _ => {
            layer.pages[1].coarse = 0;
            layer.pages[1].key_trk = 50;
            layer.pages[2].coarse = 1900;
            layer.pages[2].key_trk = 45;
            layer.pages[2].src1 = ControlSource::Fun1;
            layer.pages[2].src1_depth = fun_cents.max(900);
            layer.pages[3].coarse = 0;
            layer.output.upper_pan = -60;
            layer.output.lower_pan = 60;
            [
                DspFunc::SyncMaster,
                DspFunc::SyncSlave,
                DspFunc::BalAmp,
                DspFunc::Amp,
            ]
        }
    };
}

// ============================================================================
// 16 Authored Clean-Room K2000 Multi-Layer Factory Programs
// ============================================================================

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum K2000Preset {
    GrandAndStrings = 0,
    HybridOrbitPad = 1,
    StageEPianoSplit = 2,
    ShaperWrapLead = 3,
    HardSyncStereoLead = 4,
    TwinPeaksFormantPad = 5,
    SwShpFretlessBass = 6,
    ChaoticFunMatrix = 7,
    AnalogPwmBrass = 8,
    CrystalRingBell = 9,
    BiDirAllpassPad = 10,
    HiPassImpactClav = 11,
    RotaryTonewheel = 12,
    FourPoleSepBass = 13,
    ShapeModMetallic = 14,
    LiveModeProcessor = 15,
}

impl Default for K2000Preset {
    fn default() -> Self {
        Self::GrandAndStrings
    }
}

impl K2000Preset {
    pub const ALL: [Self; 16] = [
        Self::GrandAndStrings,
        Self::HybridOrbitPad,
        Self::StageEPianoSplit,
        Self::ShaperWrapLead,
        Self::HardSyncStereoLead,
        Self::TwinPeaksFormantPad,
        Self::SwShpFretlessBass,
        Self::ChaoticFunMatrix,
        Self::AnalogPwmBrass,
        Self::CrystalRingBell,
        Self::BiDirAllpassPad,
        Self::HiPassImpactClav,
        Self::RotaryTonewheel,
        Self::FourPoleSepBass,
        Self::ShapeModMetallic,
        Self::LiveModeProcessor,
    ];

    pub fn build(self) -> K2000Program {
        match self {
            Self::GrandAndStrings => {
                let mut l1 = K2000Layer::default_program_199();
                l1.algorithm = 1;
                l1.blocks = [
                    DspFunc::HiFreqStimulator,
                    DspFunc::None,
                    DspFunc::None,
                    DspFunc::Amp,
                ];
                l1.pages[1].coarse = 2400;
                l1.pages[2].coarse = 45;
                l1.pages[2].src1 = ControlSource::AttVel;
                l1.pages[2].src1_depth = 80;
                l1.pages[3].coarse = -40;
                l1.envs[0].times = [3, 0, 0, 175, 110, 0, 0];
                l1.envs[0].levels = [100, 100, 100, 35, 0, 0, 0];
                l1.env_ctl.impact_half_db = 6;

                let mut l2 = K2000Layer::default_program_199();
                l2.keymap.keymap1 = KeymapId::EnsembleStrings;
                l2.algorithm = 2;
                l2.blocks = [
                    DspFunc::TwoPoleLowpass,
                    DspFunc::None,
                    DspFunc::Panner,
                    DspFunc::Amp,
                ];
                l2.pages[1].coarse = 1800;
                l2.pages[1].src1 = ControlSource::ModWheel;
                l2.pages[1].src1_depth = 2400;
                l2.pages[2].coarse = 30;
                l2.pages[3].src1 = ControlSource::Lfo1;
                l2.pages[3].src1_depth = 550;
                l2.pages[4].coarse = -140;
                l2.pages[4].src1 = ControlSource::ModWheel;
                l2.pages[4].src1_depth = 160;
                l2.envs[0].times = [135, 0, 0, 180, 145, 0, 0];
                l2.envs[0].levels = [100, 100, 100, 92, 0, 0, 0];
                l2.output.upper_pan = -54;
                l2.output.lower_pan = 54;

                let mut l3 = K2000Layer::default_program_199();
                l3.keymap.keymap1 = KeymapId::EnsembleStrings;
                l3.keymap.xpose_st = 12;
                l3.pages[0].fine = 7;
                l3.algorithm = 1;
                l3.blocks = [
                    DspFunc::FourPoleLowpassSep,
                    DspFunc::None,
                    DspFunc::None,
                    DspFunc::Amp,
                ];
                l3.pages[1].coarse = 2200;
                l3.pages[2].coarse = 25;
                l3.pages[3].coarse = 700;
                l3.pages[4].coarse = -90;
                l3.envs[0].times = [150, 0, 0, 185, 155, 0, 0];
                l3.envs[0].levels = [100, 100, 100, 88, 0, 0, 0];
                l3.output.upper_pan = 24;

                K2000Program {
                    layers: [l1, l2, l3],
                    common: ProgramCommon::default(),
                }
            }
            Self::HybridOrbitPad => {
                let mut l1 = K2000Layer::default_program_199();
                l1.keymap.keymap1 = KeymapId::OtisTranswaveBright;
                l1.algorithm = 1;
                l1.blocks = [
                    DspFunc::FourPoleLowpassSep,
                    DspFunc::None,
                    DspFunc::None,
                    DspFunc::Amp,
                ];
                l1.lfos[0] = LfoSpec {
                    min_rate: encode_lfo_rate_hz(5.5),
                    max_rate: encode_lfo_rate_hz(11.0),
                    rate_ctl: ControlSource::ModWheel,
                    shape: LfoShape::PosSquare,
                    phase: 0,
                };
                l1.funs[0] = FunSpec {
                    input_a: ControlSource::Lfo1,
                    input_b: ControlSource::RandV1,
                    equation: FunEquation::SampleBOnA,
                };
                l1.funs[1] = FunSpec {
                    input_a: ControlSource::ConstPos25,
                    input_b: ControlSource::Fun1,
                    equation: FunEquation::Lowpass,
                };
                l1.envs[0].times = [85, 0, 0, 170, 145, 0, 0];
                l1.envs[0].levels = [100, 100, 100, 90, 0, 0, 0];
                l1.envs[1] = Envelope7 {
                    times: [95, 95, 95, 95, 90, 0, 0],
                    levels: [85, -45, 95, 10, 0, 0, 0],
                    cfg: 0,
                }
                .with_loop(EnvLoopMode::BiDir1, 0);
                l1.pages[1].coarse = 900;
                l1.pages[1].key_trk = 35;
                l1.pages[1].src1 = ControlSource::Env2;
                l1.pages[1].src1_depth = 2800;
                l1.pages[1].src2 = ControlSource::Fun2;
                l1.pages[1].dpt_ctl = ControlSource::On;
                l1.pages[1].min_depth = 8;
                l1.pages[1].max_depth = 18;
                l1.pages[2].coarse = 110;
                l1.pages[3].coarse = 900;
                l1.pages[4].coarse = 10;
                l1.output.upper_pan = -28;

                let mut l2 = K2000Layer::default_program_199();
                l2.keymap.keymap1 = KeymapId::OtisTranswaveWarm;
                l2.keymap.xpose_st = 12;
                l2.pages[0].fine = -6;
                l2.algorithm = 13;
                l2.blocks = [
                    DspFunc::Shaper,
                    DspFunc::Lopass,
                    DspFunc::Panner,
                    DspFunc::Amp,
                ];
                l2.lfos[0] = LfoSpec {
                    min_rate: encode_lfo_rate_hz(0.85),
                    max_rate: encode_lfo_rate_hz(3.4),
                    rate_ctl: ControlSource::ModWheel,
                    shape: LfoShape::Sine,
                    phase: 64,
                };
                l2.funs[0] = FunSpec {
                    input_a: ControlSource::Lfo1,
                    input_b: ControlSource::Env2,
                    equation: FunEquation::Warp1,
                };
                l2.envs[0].times = [115, 0, 0, 175, 150, 0, 0];
                l2.envs[0].levels = [100, 100, 100, 88, 0, 0, 0];
                l2.envs[1] = Envelope7 {
                    times: [110, 105, 110, 100, 90, 0, 0],
                    levels: [75, -60, 85, 0, 0, 0, 0],
                    cfg: 0,
                }
                .with_loop(EnvLoopMode::Forward1, 0);
                l2.pages[1].coarse = 240;
                l2.pages[1].src1 = ControlSource::Env2;
                l2.pages[1].src1_depth = 220;
                l2.pages[2].coarse = 2400;
                l2.pages[3].coarse = 0;
                l2.pages[3].src1 = ControlSource::Fun1;
                l2.pages[3].src1_depth = 900;
                l2.pages[4].coarse = -45;
                l2.output.upper_pan = -62;
                l2.output.lower_pan = 62;

                let mut l3 = K2000Layer::default_program_199();
                l3.keymap.keymap1 = KeymapId::CrystalBell;
                l3.keymap.xpose_st = 12;
                l3.algorithm = 1;
                l3.blocks = [
                    DspFunc::HiFreqStimulator,
                    DspFunc::None,
                    DspFunc::None,
                    DspFunc::Amp,
                ];
                l3.asrs[0] = AsrSpec {
                    trig_ctl: ControlSource::On,
                    mode: AsrMode::Repeat,
                    delay: encode_env_time_ms(180),
                    attack: encode_env_time_ms(420),
                    release: encode_env_time_ms(520),
                };
                l3.pages[1].coarse = 3000;
                l3.pages[2].coarse = 60;
                l3.pages[3].coarse = -20;
                l3.pages[4].coarse = -90;
                l3.pages[4].src1 = ControlSource::Asr1;
                l3.pages[4].src1_depth = 75;
                l3.envs[0].times = [15, 0, 0, 165, 140, 0, 0];
                l3.envs[0].levels = [100, 100, 100, 45, 0, 0, 0];
                l3.output.upper_pan = 30;

                K2000Program {
                    layers: [l1, l2, l3],
                    common: ProgramCommon::default(),
                }
            }
            Self::StageEPianoSplit => {
                let mut l1 = K2000Layer::default_program_199();
                l1.keymap.keymap1 = KeymapId::DualElecPiano;
                l1.zone.lo_key = 48;
                l1.algorithm = 2;
                l1.blocks = [
                    DspFunc::ParaTreble,
                    DspFunc::None,
                    DspFunc::Panner,
                    DspFunc::Amp,
                ];
                l1.lfos[0] = LfoSpec {
                    min_rate: encode_lfo_rate_hz(2.5),
                    max_rate: encode_lfo_rate_hz(5.6),
                    rate_ctl: ControlSource::SustainSw,
                    shape: LfoShape::Sine,
                    phase: 0,
                };
                l1.pages[1].coarse = 1800;
                l1.pages[2].coarse = 35;
                l1.pages[3].src1 = ControlSource::Lfo1;
                l1.pages[3].src1_depth = 850;
                l1.pages[4].coarse = 40;
                l1.envs[0].times = [3, 0, 0, 175, 110, 0, 0];
                l1.envs[0].levels = [100, 100, 100, 30, 0, 0, 0];
                l1.output.upper_pan = -58;
                l1.output.lower_pan = 58;

                let mut l2 = K2000Layer::default_program_199();
                l2.keymap.keymap1 = KeymapId::EnsembleStrings;
                l2.keymap.xpose_st = 12;
                l2.zone.lo_key = 48;
                l2.pages[4].coarse = -80;
                l2.pages[4].src1 = ControlSource::ModWheel;
                l2.pages[4].src1_depth = 120;
                l2.envs[0].times = [130, 0, 0, 185, 150, 0, 0];
                l2.envs[0].levels = [100, 100, 100, 95, 0, 0, 0];

                let mut l3 = K2000Layer::default_program_199();
                l3.keymap.keymap1 = KeymapId::ElecPickBass;
                l3.keymap.xpose_st = -12;
                l3.zone.hi_key = 47;
                l3.algorithm = 1;
                l3.blocks = [
                    DspFunc::SteepResonantBass,
                    DspFunc::None,
                    DspFunc::None,
                    DspFunc::Amp,
                ];
                l3.pages[1].coarse = -800;
                l3.pages[2].coarse = 65;
                l3.pages[3].coarse = 55;
                l3.pages[4].coarse = 50;
                l3.envs[0].times = [3, 0, 0, 155, 85, 0, 0];
                l3.envs[0].levels = [100, 100, 100, 45, 0, 0, 0];

                K2000Program {
                    layers: [l1, l2, l3],
                    common: ProgramCommon::default(),
                }
            }
            Self::ShaperWrapLead => {
                let mut l1 = K2000Layer::default_program_199();
                l1.keymap.keymap1 = KeymapId::Sawtooth;
                l1.algorithm = 5;
                l1.blocks = [
                    DspFunc::TwoParamShaper,
                    DspFunc::None,
                    DspFunc::Lp2Res,
                    DspFunc::Amp,
                ];
                l1.funs[0] = FunSpec {
                    input_a: ControlSource::Env2,
                    input_b: ControlSource::ConstPos25,
                    equation: FunEquation::Warp8,
                };
                l1.funs[1] = FunSpec {
                    input_a: ControlSource::AmpEnv,
                    input_b: ControlSource::ConstPos25,
                    equation: FunEquation::DiodeSub,
                };
                l1.envs[0].times = [4, 0, 0, 160, 95, 0, 0];
                l1.envs[0].levels = [100, 100, 100, 78, 0, 0, 0];
                l1.envs[1] = Envelope7 {
                    times: [55, 85, 0, 140, 80, 0, 0],
                    levels: [90, -35, 0, 25, 0, 0, 0],
                    cfg: 0,
                };
                l1.pages[1].coarse = 220;
                l1.pages[1].src1 = ControlSource::Fun1;
                l1.pages[1].src1_depth = 180;
                l1.pages[2].coarse = 160;
                l1.pages[2].src1 = ControlSource::ModWheel;
                l1.pages[2].src1_depth = 320;
                l1.pages[3].coarse = 1500;
                l1.pages[3].key_trk = 35;
                l1.pages[3].src1 = ControlSource::Fun2;
                l1.pages[3].src1_depth = 2200;
                l1.pages[4].coarse = 15;
                l1.output.upper_pan = -22;

                let mut l2 = K2000Layer::default_program_199();
                l2.keymap.keymap1 = KeymapId::SineWave;
                l2.pages[0].fine = 9;
                l2.algorithm = 8;
                l2.blocks = [
                    DspFunc::Wrap,
                    DspFunc::Lopass,
                    DspFunc::Shaper,
                    DspFunc::Amp,
                ];
                l2.envs[0] = l1.envs[0];
                l2.envs[1] = l1.envs[1];
                l2.pages[1].coarse = -210;
                l2.pages[1].src1 = ControlSource::Env2;
                l2.pages[1].src1_depth = 95;
                l2.pages[2].coarse = 2100;
                l2.pages[3].coarse = 260;
                l2.pages[4].coarse = -35;
                l2.output.upper_pan = 22;

                K2000Program {
                    layers: [l1, l2, K2000Layer::unpopulated()],
                    common: ProgramCommon::default(),
                }
            }
            Self::HardSyncStereoLead => {
                let mut l1 = K2000Layer::default_program_199();
                l1.algorithm = 26;
                l1.blocks = [
                    DspFunc::SyncMaster,
                    DspFunc::SyncSlave,
                    DspFunc::Panner,
                    DspFunc::Amp,
                ];
                l1.envs[0].times = [4, 0, 0, 160, 100, 0, 0];
                l1.envs[0].levels = [100, 100, 100, 82, 0, 0, 0];
                l1.envs[1] = Envelope7 {
                    times: [12, 115, 0, 145, 90, 0, 0],
                    levels: [100, 20, 0, 0, 0, 0, 0],
                    cfg: 0,
                };
                l1.pages[1].coarse = 0;
                l1.pages[1].key_trk = 50;
                l1.pages[2].coarse = 1400;
                l1.pages[2].key_trk = 42;
                l1.pages[2].src1 = ControlSource::Env2;
                l1.pages[2].src1_depth = 2200;
                l1.pages[2].src2 = ControlSource::ModWheel;
                l1.pages[2].dpt_ctl = ControlSource::On;
                l1.pages[2].max_depth = 19;
                l1.pages[3].src1 = ControlSource::Lfo1;
                l1.pages[3].src1_depth = 650;
                l1.pages[4].coarse = 10;
                l1.output.upper_pan = -55;
                l1.output.lower_pan = 55;

                let mut l2 = K2000Layer::default_program_199();
                l2.algorithm = 30;
                l2.blocks = [
                    DspFunc::SyncMaster,
                    DspFunc::SyncSlave,
                    DspFunc::Lopass,
                    DspFunc::ShaperAmp,
                ];
                l2.envs[0] = l1.envs[0];
                l2.envs[1] = l1.envs[1];
                l2.pages[1].coarse = -1200;
                l2.pages[1].fine = 5;
                l2.pages[1].key_trk = 50;
                l2.pages[2].coarse = 700;
                l2.pages[2].key_trk = 45;
                l2.pages[2].src1 = ControlSource::Env2;
                l2.pages[2].src1_depth = 1500;
                l2.pages[3].coarse = 1800;
                l2.pages[4].coarse = -45;

                K2000Program {
                    layers: [l1, l2, K2000Layer::unpopulated()],
                    common: ProgramCommon::default(),
                }
            }
            Self::TwinPeaksFormantPad => {
                let mut l1 = K2000Layer::default_program_199();
                l1.keymap.keymap1 = KeymapId::SuperSaw;
                l1.algorithm = 1;
                l1.blocks = [
                    DspFunc::TwinPeaksBandpass,
                    DspFunc::None,
                    DspFunc::None,
                    DspFunc::Amp,
                ];
                l1.lfos[0] = LfoSpec {
                    min_rate: encode_lfo_rate_hz(0.42),
                    max_rate: encode_lfo_rate_hz(1.8),
                    rate_ctl: ControlSource::ModWheel,
                    shape: LfoShape::Sine,
                    phase: 0,
                };
                l1.envs[0].times = [58, 0, 0, 180, 150, 0, 0];
                l1.envs[0].levels = [100, 100, 100, 92, 0, 0, 0];
                l1.pages[1].coarse = 1900;
                l1.pages[1].src1 = ControlSource::Lfo1;
                l1.pages[1].src1_depth = 750;
                l1.pages[2].coarse = 45;
                l1.pages[3].coarse = 1100;
                l1.pages[3].src1 = ControlSource::Lfo2;
                l1.pages[3].src1_depth = 500;
                l1.pages[4].coarse = 55;
                l1.output.upper_pan = -34;

                let mut l2 = l1;
                l2.keymap.keymap1 = KeymapId::VocalChoir;
                l2.blocks = [
                    DspFunc::DoubleNotchSep,
                    DspFunc::None,
                    DspFunc::None,
                    DspFunc::Amp,
                ];
                l2.pages[0].fine = -7;
                l2.pages[1].coarse = 2400;
                l2.pages[2].coarse = 65;
                l2.pages[3].coarse = 900;
                l2.pages[4].coarse = 20;
                l2.output.upper_pan = 34;

                K2000Program {
                    layers: [l1, l2, K2000Layer::unpopulated()],
                    common: ProgramCommon::default(),
                }
            }
            Self::SwShpFretlessBass => {
                let mut l1 = K2000Layer::default_program_199();
                l1.keymap.keymap1 = KeymapId::ElecPickBass;
                l1.keymap.xpose_st = -12;
                l1.algorithm = 8;
                l1.blocks = [
                    DspFunc::None,
                    DspFunc::Lopass,
                    DspFunc::SwShp,
                    DspFunc::Amp,
                ];
                l1.envs[0].times = [5, 0, 0, 155, 90, 0, 0];
                l1.envs[0].levels = [100, 100, 100, 55, 0, 0, 0];
                l1.pages[2].coarse = 1400;
                l1.pages[2].src1 = ControlSource::AttVel;
                l1.pages[2].src1_depth = 1600;
                l1.pages[3].coarse = 0;
                l1.pages[3].key_trk = 50;
                l1.pages[4].coarse = 20;

                let mut l2 = K2000Layer::default_program_199();
                l2.keymap.keymap1 = KeymapId::SineWave;
                l2.keymap.xpose_st = -12;
                l2.algorithm = 1;
                l2.blocks = [
                    DspFunc::SteepResonantBass,
                    DspFunc::None,
                    DspFunc::None,
                    DspFunc::Amp,
                ];
                l2.envs[0] = l1.envs[0];
                l2.pages[1].coarse = -900;
                l2.pages[2].coarse = 70;
                l2.pages[3].coarse = 45;
                l2.pages[4].coarse = -30;

                K2000Program {
                    layers: [l1, l2, K2000Layer::unpopulated()],
                    common: ProgramCommon::default(),
                }
            }
            Self::ChaoticFunMatrix => {
                let mut l1 = K2000Layer::default_program_199();
                l1.keymap.keymap1 = KeymapId::OtisTranswaveBright;
                l1.algorithm = 2;
                l1.blocks = [
                    DspFunc::TwoPoleLowpass,
                    DspFunc::None,
                    DspFunc::Panner,
                    DspFunc::Amp,
                ];
                l1.funs = [
                    FunSpec {
                        input_a: ControlSource::ConstPos75,
                        input_b: ControlSource::Lfo1,
                        equation: FunEquation::ChaosYPlusAYPlusB,
                    },
                    FunSpec {
                        input_a: ControlSource::On,
                        input_b: ControlSource::Fun1,
                        equation: FunEquation::Warp4,
                    },
                    FunSpec {
                        input_a: ControlSource::ConstPos50,
                        input_b: ControlSource::Fun2,
                        equation: FunEquation::QuantizeBToA,
                    },
                    FunSpec {
                        input_a: ControlSource::ConstPos50,
                        input_b: ControlSource::Fun3,
                        equation: FunEquation::Lowpass,
                    },
                ];
                l1.pages[0].src1 = ControlSource::Fun3;
                l1.pages[0].src1_depth = 700;
                l1.pages[1].coarse = 1600;
                l1.pages[1].src1 = ControlSource::Fun4;
                l1.pages[1].src1_depth = 2600;
                l1.pages[2].coarse = 95;
                l1.pages[3].src1 = ControlSource::Fun2;
                l1.pages[3].src1_depth = 850;
                l1.pages[4].coarse = 25;
                l1.output.upper_pan = -60;
                l1.output.lower_pan = 60;

                K2000Program {
                    layers: [l1, K2000Layer::unpopulated(), K2000Layer::unpopulated()],
                    common: ProgramCommon::default(),
                }
            }
            Self::AnalogPwmBrass => {
                let mut l1 = K2000Layer::default_program_199();
                l1.keymap.keymap1 = KeymapId::SineWave;
                l1.algorithm = 9;
                l1.blocks = [DspFunc::Pwm, DspFunc::Dist, DspFunc::Lp2Res, DspFunc::Amp];
                l1.lfos[0] = LfoSpec {
                    min_rate: encode_lfo_rate_hz(1.3),
                    max_rate: encode_lfo_rate_hz(4.0),
                    rate_ctl: ControlSource::ModWheel,
                    shape: LfoShape::Triangle,
                    phase: 0,
                };
                l1.envs[0].times = [35, 0, 0, 165, 105, 0, 0];
                l1.envs[0].levels = [100, 100, 100, 86, 0, 0, 0];
                l1.envs[1] = Envelope7 {
                    times: [45, 90, 0, 145, 95, 0, 0],
                    levels: [95, 55, 0, 40, 0, 0, 0],
                    cfg: 0,
                };
                l1.pages[1].coarse = 500;
                l1.pages[1].src1 = ControlSource::Lfo1;
                l1.pages[1].src1_depth = 280;
                l1.pages[2].coarse = 180;
                l1.pages[3].coarse = 800;
                l1.pages[3].key_trk = 40;
                l1.pages[3].src1 = ControlSource::Env2;
                l1.pages[3].src1_depth = 2600;
                l1.pages[4].coarse = 10;
                l1.output.upper_pan = -25;

                let mut l2 = K2000Layer::default_program_199();
                l2.keymap.keymap1 = KeymapId::Sawtooth;
                l2.pages[0].fine = 8;
                l2.algorithm = 1;
                l2.blocks = [
                    DspFunc::FourPoleLowpassSep,
                    DspFunc::None,
                    DspFunc::None,
                    DspFunc::Amp,
                ];
                l2.envs[0] = l1.envs[0];
                l2.envs[1] = l1.envs[1];
                l2.pages[1].coarse = 950;
                l2.pages[1].key_trk = 40;
                l2.pages[1].src1 = ControlSource::Env2;
                l2.pages[1].src1_depth = 2400;
                l2.pages[2].coarse = 55;
                l2.pages[3].coarse = 400;
                l2.pages[4].coarse = 0;
                l2.output.upper_pan = 25;

                K2000Program {
                    layers: [l1, l2, K2000Layer::unpopulated()],
                    common: ProgramCommon::default(),
                }
            }
            Self::CrystalRingBell => {
                let mut l1 = K2000Layer::default_program_199();
                l1.keymap.keymap1 = KeymapId::CrystalBell;
                l1.algorithm = 10;
                l1.blocks = [
                    DspFunc::Sine,
                    DspFunc::Sine,
                    DspFunc::Lopass,
                    DspFunc::MulAmp,
                ];
                l1.envs[0].times = [2, 0, 0, 165, 145, 0, 0];
                l1.envs[0].levels = [100, 100, 100, 15, 0, 0, 0];
                l1.pages[1].coarse = 1902;
                l1.pages[1].key_trk = 50;
                l1.pages[2].coarse = 0;
                l1.pages[2].key_trk = 50;
                l1.pages[3].coarse = 3600;
                l1.pages[4].coarse = 50;

                let mut l2 = K2000Layer::default_program_199();
                l2.keymap.keymap1 = KeymapId::CrystalBell;
                l2.algorithm = 2;
                l2.blocks = [
                    DspFunc::ParaTreble,
                    DspFunc::None,
                    DspFunc::Panner,
                    DspFunc::Amp,
                ];
                l2.envs[0] = l1.envs[0];
                l2.pages[1].coarse = 2400;
                l2.pages[2].coarse = 50;
                l2.pages[3].src1 = ControlSource::Lfo1;
                l2.pages[3].src1_depth = 700;
                l2.pages[4].coarse = 15;
                l2.output.upper_pan = -56;
                l2.output.lower_pan = 56;

                K2000Program {
                    layers: [l1, l2, K2000Layer::unpopulated()],
                    common: ProgramCommon::default(),
                }
            }
            Self::BiDirAllpassPad => {
                let mut l1 = K2000Layer::default_program_199();
                l1.keymap.keymap1 = KeymapId::SuperSaw;
                l1.algorithm = 2;
                l1.blocks = [
                    DspFunc::TwoPoleAllpass,
                    DspFunc::None,
                    DspFunc::Panner,
                    DspFunc::Amp,
                ];
                l1.envs[0] = Envelope7 {
                    times: [28, 95, 95, 130, 145, 0, 0],
                    levels: [95, 55, 100, 75, 0, 0, 0],
                    cfg: 0x80,
                }
                .with_loop(EnvLoopMode::BiDir1, 0);
                l1.pages[1].coarse = 1200;
                l1.pages[1].src1 = ControlSource::Lfo1;
                l1.pages[1].src1_depth = 2200;
                l1.pages[2].coarse = 80;
                l1.pages[3].src1 = ControlSource::Lfo2;
                l1.pages[3].src1_depth = 750;
                l1.pages[4].coarse = 15;
                l1.output.upper_pan = -58;
                l1.output.lower_pan = 58;

                K2000Program {
                    layers: [l1, K2000Layer::unpopulated(), K2000Layer::unpopulated()],
                    common: ProgramCommon::default(),
                }
            }
            Self::HiPassImpactClav => {
                let mut l1 = K2000Layer::default_program_199();
                l1.keymap.keymap1 = KeymapId::Clavinet;
                l1.algorithm = 1;
                l1.blocks = [
                    DspFunc::FourPoleHighpassSep,
                    DspFunc::None,
                    DspFunc::None,
                    DspFunc::Amp,
                ];
                l1.envs[0].times = [1, 0, 0, 145, 70, 0, 0];
                l1.envs[0].levels = [100, 100, 100, 25, 0, 0, 0];
                l1.env_ctl.impact_half_db = 12;
                l1.pages[1].coarse = -400;
                l1.pages[1].key_trk = 45;
                l1.pages[1].src1 = ControlSource::AttVel;
                l1.pages[1].src1_depth = 900;
                l1.pages[2].coarse = 85;
                l1.pages[3].coarse = 600;
                l1.pages[4].coarse = 35;

                K2000Program {
                    layers: [l1, K2000Layer::unpopulated(), K2000Layer::unpopulated()],
                    common: ProgramCommon::default(),
                }
            }
            Self::RotaryTonewheel => {
                let mut l1 = K2000Layer::default_program_199();
                l1.keymap.keymap1 = KeymapId::DrawbarOrgan;
                l1.algorithm = 13;
                l1.blocks = [
                    DspFunc::Dist,
                    DspFunc::Lopass,
                    DspFunc::Panner,
                    DspFunc::Amp,
                ];
                l1.lfos[0] = LfoSpec {
                    min_rate: encode_lfo_rate_hz(0.95),
                    max_rate: encode_lfo_rate_hz(6.4),
                    rate_ctl: ControlSource::ModWheel,
                    shape: LfoShape::Sine,
                    phase: 0,
                };
                l1.envs[0].times = [2, 0, 0, 120, 45, 0, 0];
                l1.envs[0].levels = [100, 100, 100, 100, 0, 0, 0];
                l1.pages[0].src2 = ControlSource::Lfo1;
                l1.pages[0].dpt_ctl = ControlSource::ModWheel;
                l1.pages[0].min_depth = 0;
                l1.pages[0].max_depth = 1;
                l1.pages[1].coarse = 45;
                l1.pages[2].coarse = 2600;
                l1.pages[3].src1 = ControlSource::Lfo1;
                l1.pages[3].src1_depth = 850;
                l1.pages[4].coarse = 20;
                l1.output.upper_pan = -55;
                l1.output.lower_pan = 55;

                K2000Program {
                    layers: [l1, K2000Layer::unpopulated(), K2000Layer::unpopulated()],
                    common: ProgramCommon {
                        flags: ProgramCommon::FLAG_GLOBALS,
                        ..ProgramCommon::default()
                    },
                }
            }
            Self::FourPoleSepBass => {
                let mut l1 = K2000Layer::default_program_199();
                l1.keymap.keymap1 = KeymapId::Sawtooth;
                l1.keymap.xpose_st = -12;
                l1.algorithm = 1;
                l1.blocks = [
                    DspFunc::FourPoleLowpassSep,
                    DspFunc::None,
                    DspFunc::None,
                    DspFunc::Amp,
                ];
                l1.envs[0].times = [2, 0, 0, 145, 75, 0, 0];
                l1.envs[0].levels = [100, 100, 100, 50, 0, 0, 0];
                l1.envs[1] = Envelope7 {
                    times: [4, 95, 0, 110, 60, 0, 0],
                    levels: [100, 15, 0, 0, 0, 0, 0],
                    cfg: 0,
                };
                l1.pages[1].coarse = -600;
                l1.pages[1].key_trk = 30;
                l1.pages[1].src1 = ControlSource::Env2;
                l1.pages[1].src1_depth = 3400;
                l1.pages[2].coarse = 145;
                l1.pages[3].coarse = 500;
                l1.pages[4].coarse = 30;

                K2000Program {
                    layers: [l1, K2000Layer::unpopulated(), K2000Layer::unpopulated()],
                    common: ProgramCommon::default(),
                }
            }
            Self::ShapeModMetallic => {
                let mut l1 = K2000Layer::default_program_199();
                l1.keymap.keymap1 = KeymapId::OtisTranswaveBright;
                l1.algorithm = 17;
                l1.blocks = [
                    DspFunc::Lopass,
                    DspFunc::ShapeModOsc,
                    DspFunc::None,
                    DspFunc::Amp,
                ];
                l1.envs[0].times = [2, 0, 0, 145, 110, 0, 0];
                l1.envs[0].levels = [100, 100, 100, 25, 0, 0, 0];
                l1.pages[1].coarse = 2400;
                l1.pages[2].coarse = 700;
                l1.pages[2].key_trk = 50;
                l1.pages[4].coarse = 20;

                K2000Program {
                    layers: [l1, K2000Layer::unpopulated(), K2000Layer::unpopulated()],
                    common: ProgramCommon::default(),
                }
            }
            Self::LiveModeProcessor => {
                let mut l1 = K2000Layer::default_program_199();
                l1.keymap.mode_flags = PlaybackMode::LiveInput as u8;
                l1.algorithm = 2;
                l1.blocks = [
                    DspFunc::TwoPoleLowpass,
                    DspFunc::None,
                    DspFunc::Panner,
                    DspFunc::Amp,
                ];
                l1.envs[0].times = [2, 0, 0, 180, 95, 0, 0];
                l1.envs[0].levels = [100, 100, 100, 100, 0, 0, 0];
                l1.pages[1].coarse = 2200;
                l1.pages[1].src1 = ControlSource::ModWheel;
                l1.pages[1].src1_depth = 2400;
                l1.pages[2].coarse = 80;
                l1.pages[3].src1 = ControlSource::Lfo1;
                l1.pages[3].src1_depth = 600;
                l1.pages[4].coarse = 20;
                l1.output.upper_pan = -56;
                l1.output.lower_pan = 56;

                let mut l2 = K2000Layer::default_program_199();
                l2.keymap.mode_flags = PlaybackMode::LiveInput as u8;
                l2.algorithm = 1;
                l2.blocks = [
                    DspFunc::HiFreqStimulator,
                    DspFunc::None,
                    DspFunc::None,
                    DspFunc::Amp,
                ];
                l2.envs[0] = l1.envs[0];
                l2.pages[1].coarse = 2600;
                l2.pages[2].coarse = 65;
                l2.pages[3].coarse = -20;
                l2.pages[4].coarse = -30;

                K2000Program {
                    layers: [l1, l2, K2000Layer::unpopulated()],
                    common: ProgramCommon::default(),
                }
            }
        }
    }
}

// ============================================================================
// Live Performance Controllers & Intonation Tables
// ============================================================================

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct K2000Controllers {
    pub mod_wheel: u8,
    pub data_slider: u8,
    pub foot_pedal: u8,
    pub volume_cc7: u8,
    pub pan_cc10: u8,
    pub expression_cc11: u8,
    pub mono_pressure: u8,
    pub poly_pressure: u8,
    pub pitch_wheel: i8,
    pub aux_bend1: i8,
    pub aux_bend2: i8,
    pub pedals: u8,
}

impl Default for K2000Controllers {
    fn default() -> Self {
        Self {
            mod_wheel: 0,
            data_slider: 64,
            foot_pedal: 0,
            volume_cc7: 127,
            pan_cc10: 64,
            expression_cc11: 127,
            mono_pressure: 0,
            poly_pressure: 0,
            pitch_wheel: 0,
            aux_bend1: 0,
            aux_bend2: 0,
            pedals: 0,
        }
    }
}

impl K2000Controllers {
    pub const PEDAL_SUSTAIN: u8 = 1 << 0;
    pub const PEDAL_SOSTENUTO: u8 = 1 << 1;
    pub const PEDAL_FREEZE: u8 = 1 << 2;

    #[inline]
    pub const fn sustain(self) -> bool {
        self.pedals & Self::PEDAL_SUSTAIN != 0
    }

    #[inline]
    pub const fn sostenuto(self) -> bool {
        self.pedals & Self::PEDAL_SOSTENUTO != 0
    }

    #[inline]
    pub const fn freeze(self) -> bool {
        self.pedals & Self::PEDAL_FREEZE != 0
    }
}

/// External audio input mode for K2000 layers (compatible with `vast::Input` lane routing).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum K2000AudioInput {
    #[default]
    InternalKeymap,
    Gated([f32; 2]),
    Through([f32; 2]),
}

const INTONATION_CENTS: [[i8; 12]; 6] = [
    [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    [0, 12, 4, 16, -14, -2, -10, 2, 14, -16, 18, -12],
    [0, -10, -8, -6, -10, -2, -12, -4, -8, -12, -4, -8],
    [0, -6, -4, -2, -8, 2, -8, -2, -4, -6, 0, -10],
    [0, 0, 0, 0, -50, 0, 0, 0, 0, 0, -50, 0],
    [0, 5, 4, -2, -14, -29, 51, 2, 41, 6, -31, -12],
];

#[inline]
fn intonation_offset_cents(table: u8, root_key: u8, midi_note: u8) -> f32 {
    let t = (table as usize).min(INTONATION_CENTS.len() - 1);
    let deg = ((midi_note as usize + 120 - (root_key as usize % 12)) % 12) & 15;
    INTONATION_CENTS[t][deg.min(11)] as f32
}

// ============================================================================
// Running Per-Layer & Per-Voice DSP State
// ============================================================================

#[derive(Clone, Copy, Debug, Default)]
struct Svf2Pole {
    ic1eq: f32,
    ic2eq: f32,
}

impl Svf2Pole {
    #[inline]
    fn step_tpt(&mut self, input: f32, g: f32, k: f32) -> (f32, f32, f32, f32) {
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        let a3 = g * a2;
        let v3 = input - self.ic2eq;
        let v1 = a1 * self.ic1eq + a2 * v3;
        let v2 = self.ic2eq + a2 * self.ic1eq + a3 * v3;
        self.ic1eq = flush_denormal(2.0 * v1 - self.ic1eq);
        self.ic2eq = flush_denormal(2.0 * v2 - self.ic2eq);
        let lp = v2;
        let bp = v1;
        let hp = input - k * v1 - v2;
        let notch = hp + lp;
        (lp, bp, hp, notch)
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Env7State {
    level: f32,
    seg_start: f32,
    seg_progress: f32,
    stage: u8,
    dir: i8,
    loops_done: u8,
    released: bool,
}

impl Env7State {
    fn trigger(&mut self, spec: Envelope7, is_amp: bool) {
        self.level = 0.0;
        self.seg_start = 0.0;
        self.seg_progress = 0.0;
        self.stage = 0;
        self.dir = 1;
        self.loops_done = 0;
        self.released = false;
        if is_amp && spec.is_natural() {
            self.level = 1.0;
            self.seg_start = 1.0;
            self.stage = 3;
        }
    }

    fn begin_release(&mut self) {
        if !self.released && self.stage < 5 {
            self.released = true;
            self.seg_start = self.level;
            self.seg_progress = 0.0;
            self.stage = 5;
        }
    }

    #[inline]
    fn step(
        &mut self,
        spec: Envelope7,
        dt: f32,
        att_scale: f32,
        dec_scale: f32,
        rel_scale: f32,
        note_sustained: bool,
        freeze: bool,
        hold_thru_attack: bool,
        is_amp: bool,
    ) -> f32 {
        if freeze {
            return self.level;
        }
        if !note_sustained && !self.released {
            let in_attack = self.stage <= 2;
            if !(hold_thru_attack && in_attack) {
                self.begin_release();
            }
        }
        if self.stage >= 8 {
            return self.level;
        }
        if is_amp && spec.is_natural() && self.stage < 5 {
            let rate = (0.18 * dec_scale) * dt;
            self.level = flush_denormal((self.level - rate * 0.25 * self.level).max(0.0));
            return self.level;
        }

        for _ in 0..8 {
            match self.stage {
                0..=2 => {
                    let idx = self.stage as usize;
                    let t_byte = spec.times[idx];
                    if idx > 0 && t_byte == 0 {
                        if self.dir >= 0 {
                            self.stage += 1;
                            self.seg_start = self.level;
                            self.seg_progress = 0.0;
                            continue;
                        } else {
                            self.stage -= 1;
                            self.seg_start = self.level;
                            self.seg_progress = 0.0;
                            continue;
                        }
                    }
                    let raw_t = decode_env_time_seconds(t_byte);
                    let dur = raw_t / att_scale.max(0.05);
                    let target = self.target_for_stage(spec, idx, is_amp);
                    if dur <= 0.000_05 {
                        self.level = target;
                        self.advance_attack(spec, note_sustained);
                        continue;
                    }
                    self.seg_progress += dt / dur;
                    if self.seg_progress >= 1.0 {
                        self.level = target;
                        self.advance_attack(spec, note_sustained);
                        break;
                    } else {
                        let p = self.seg_progress.clamp(0.0, 1.0);
                        let shaped = if spec.is_exp_attack() && target > self.seg_start {
                            p * p
                        } else {
                            p
                        };
                        self.level = self.seg_start + (target - self.seg_start) * shaped;
                        break;
                    }
                }
                3 => {
                    let dur = decode_env_time_seconds(spec.times[3]) / dec_scale.max(0.05);
                    let target = self.target_for_stage(spec, 3, is_amp);
                    if dur <= 0.000_05 {
                        self.level = target;
                        self.stage = 4;
                        break;
                    }
                    self.seg_progress += dt / dur;
                    if self.seg_progress >= 1.0 {
                        self.level = target;
                        self.stage = 4;
                    } else {
                        self.level =
                            self.seg_start + (target - self.seg_start) * self.seg_progress;
                    }
                    break;
                }
                4 => {
                    if is_amp && self.level <= 0.000_01 {
                        self.level = 0.0;
                        self.stage = 8;
                    }
                    break;
                }
                5..=7 => {
                    let rel_idx = (self.stage - 5) as usize;
                    let spec_idx = 4 + rel_idx;
                    let t_byte = spec.times[spec_idx];
                    if rel_idx > 0 && t_byte == 0 {
                        if rel_idx == 2 {
                            self.level = if is_amp {
                                0.0
                            } else {
                                self.target_for_stage(spec, 6, false)
                            };
                            self.stage = 8;
                            break;
                        }
                        self.stage += 1;
                        self.seg_start = self.level;
                        self.seg_progress = 0.0;
                        continue;
                    }
                    let dur = decode_env_time_seconds(t_byte).max(0.002) / rel_scale.max(0.05);
                    let target = if is_amp && rel_idx == 2 {
                        0.0
                    } else {
                        self.target_for_stage(spec, spec_idx, is_amp)
                    };
                    self.seg_progress += dt / dur;
                    if self.seg_progress >= 1.0 {
                        self.level = target;
                        if rel_idx == 2 {
                            if is_amp {
                                self.level = 0.0;
                            }
                            self.stage = 8;
                        } else {
                            self.stage += 1;
                            self.seg_start = self.level;
                            self.seg_progress = 0.0;
                        }
                    } else {
                        let p = self.seg_progress;
                        let curve = if is_amp { 1.0 - (1.0 - p) * (1.0 - p) } else { p };
                        self.level = self.seg_start + (target - self.seg_start) * curve;
                    }
                    break;
                }
                _ => break,
            }
        }
        self.level
    }

    #[inline]
    fn target_for_stage(&self, spec: Envelope7, idx: usize, is_amp: bool) -> f32 {
        let raw = spec.levels[idx] as f32 * 0.01;
        if is_amp {
            raw.clamp(0.0, 1.0)
        } else {
            raw.clamp(-1.0, 1.0)
        }
    }

    fn advance_attack(&mut self, spec: Envelope7, note_sustained: bool) {
        let loop_mode = spec.loop_mode();
        let max_loops = spec.loop_count();
        let can_loop = loop_mode != EnvLoopMode::Off
            && note_sustained
            && (max_loops == 0 || self.loops_done < max_loops);

        let loop_start: u8 = match loop_mode {
            EnvLoopMode::Forward1 | EnvLoopMode::BiDir1 => 0,
            EnvLoopMode::Forward2 | EnvLoopMode::BiDir2 => 1,
            EnvLoopMode::Forward3 | EnvLoopMode::BiDir3 => 2,
            EnvLoopMode::Off => 3,
        };
        let is_bidir = matches!(
            loop_mode,
            EnvLoopMode::BiDir1 | EnvLoopMode::BiDir2 | EnvLoopMode::BiDir3
        );

        if self.dir >= 0 {
            if self.stage < 2 {
                self.stage += 1;
            } else if can_loop {
                self.loops_done = self.loops_done.saturating_add(1);
                if is_bidir {
                    self.dir = -1;
                    self.stage = 2u8.max(loop_start);
                } else {
                    self.stage = loop_start;
                }
            } else {
                self.stage = 3;
            }
        } else if self.stage > loop_start {
            self.stage -= 1;
        } else {
            self.dir = 1;
            if !can_loop {
                self.stage = 3;
            }
        }
        self.seg_start = self.level;
        self.seg_progress = 0.0;
    }

    #[inline]
    fn is_finished(&self) -> bool {
        self.stage >= 8
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct LfoState {
    phase: f32,
}

impl LfoState {
    #[inline]
    fn reset(&mut self, spec: LfoSpec) {
        self.phase = spec.phase as f32 * (1.0 / 256.0);
    }

    #[inline]
    fn step(&mut self, spec: LfoSpec, rate_ctl_val: f32, dt: f32) -> (f32, f32) {
        let min_hz = decode_lfo_rate_hz(spec.min_rate);
        let max_hz = decode_lfo_rate_hz(spec.max_rate);
        let t = if spec.rate_ctl == ControlSource::Off {
            0.0
        } else {
            rate_ctl_val.clamp(0.0, 1.0)
        };
        let hz = min_hz + (max_hz - min_hz) * t;
        self.phase = wrap_unit(self.phase + hz * dt);
        let val = spec.shape.evaluate(self.phase);
        let ph_val = sin_turns(self.phase);
        (val, ph_val)
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct AsrState {
    level: f32,
    timer: f32,
    stage: u8,
    prev_trig: bool,
}

impl AsrState {
    fn reset(&mut self) {
        *self = Self::default();
    }

    #[inline]
    fn step(&mut self, spec: AsrSpec, trig_high: bool, dt: f32) -> f32 {
        if trig_high && !self.prev_trig {
            self.timer = 0.0;
            self.stage = if spec.delay==0 {2}else{1};
        } else if !trig_high && self.prev_trig && self.stage != 0 && self.stage != 4 {
            self.stage = 4;
        }
        self.prev_trig = trig_high;

        match self.stage {
            1 => {
                let dly = decode_env_time_seconds(spec.delay);
                self.timer += dt;
                if self.timer >= dly {
                    self.stage = 2;
                }
            }
            2 => {
                let att = decode_env_time_seconds(spec.attack);
                self.level = if att==0.0{1.0}else{(self.level+dt/att).min(1.0)};
                if self.level >= 1.0 {
                    self.stage = match spec.mode {
                        AsrMode::Hold => 3,
                        AsrMode::Normal | AsrMode::Repeat => 4,
                    };
                }
            }
            3 => {
                self.level = 1.0;
            }
            4 => {
                let rel = decode_env_time_seconds(spec.release);
                self.level = if rel==0.0{0.0}else{(self.level-dt/rel).max(0.0)};
                if self.level <= 0.0 {
                    if trig_high && spec.mode == AsrMode::Repeat {
                        self.stage = 2;
                    } else {
                        self.stage = 0;
                    }
                }
            }
            _ => {}
        }
        self.level
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct FunBankState {
    output: [f32; FUN_UNITS],
    prev_b: [f32; FUN_UNITS],
    ramp_phase: [f32; FUN_UNITS],
    warp4_sign: [f32; FUN_UNITS],
    clock_accum: f32,
    a_high_mask: u8,
}

impl FunBankState {
    fn reset(&mut self) {
        self.output = [0.0; FUN_UNITS];
        self.prev_b = [0.0; FUN_UNITS];
        self.ramp_phase = [0.0; FUN_UNITS];
        self.warp4_sign = [1.0; FUN_UNITS];
        self.clock_accum = 1.0;
        self.a_high_mask = 0;
    }

    #[inline]
    fn evaluate_one(
        &mut self,
        idx: usize,
        eq: FunEquation,
        a: f32,
        b: f32,
        b_is_unipolar: bool,
        dt_tick: f32,
    ) -> f32 {
        let a = a.clamp(-1.0, 1.0);
        let b = b.clamp(-1.0, 1.0);
        let y = self.output[idx];
        let prev_b = self.prev_b[idx];
        self.prev_b[idx] = b;

        let bit = 1u8 << idx;
        let a_high = a > 0.5;
        let was_high = self.a_high_mask & bit != 0;
        if a_high {
            self.a_high_mask |= bit;
        } else {
            self.a_high_mask &= !bit;
        }
        let rising_a = a_high && !was_high;
        let falling_a = !a_high && was_high;

        let step_ramp = |phase: &mut f32, rate_scalar: f32| -> f32 {
            let hz = (rate_scalar * 25.0).clamp(-25.0, 25.0);
            *phase = wrap_unit(*phase + hz * dt_tick);
            2.0 * *phase - 1.0
        };

        let out = match eq {
            FunEquation::Add => (a + b).clamp(-1.0, 1.0),
            FunEquation::Sub => (a - b).clamp(-1.0, 1.0),
            FunEquation::HalfSum => 0.5 * (a + b),
            FunEquation::HalfAPlusB => (0.5 * a + b).clamp(-1.0, 1.0),
            FunEquation::QuarterAPlusHalfB => (0.25 * a + 0.5 * b).clamp(-1.0, 1.0),
            FunEquation::APlusTwoBDiv3 => ((a + 2.0 * b) * (1.0 / 3.0)).clamp(-1.0, 1.0),
            FunEquation::Mul => (a * b).clamp(-1.0, 1.0),
            FunEquation::NegMul => (-a * b).clamp(-1.0, 1.0),
            FunEquation::Exp10 => (a * pow10_fast(2.0 * b) * 0.01).clamp(-1.0, 1.0),
            FunEquation::AbsSum => abs_f32(a + b).min(1.0),
            FunEquation::AbsDiff => abs_f32(a - b).min(1.0),
            FunEquation::Min => a.min(b),
            FunEquation::Max => a.max(b),
            FunEquation::QuantizeBToA => {
                let steps = ((abs_f32(a) * 16.0) as u32 + 1).clamp(1, 16);
                if steps <= 1 {
                    b
                } else if b_is_unipolar {
                    let u = b.clamp(0.0, 1.0);
                    let q = floor_f32(u * steps as f32).min((steps - 1) as f32);
                    q / (steps - 1) as f32
                } else {
                    let u = (0.5 * (b + 1.0)).clamp(0.0, 0.999_99);
                    let bucket = floor_f32(u * steps as f32);
                    -1.0 + 2.0 * (bucket / (steps - 1) as f32)
                }
            }
            FunEquation::Lowpass => {
                let alpha = a.clamp(0.0, 1.0);
                let coeff = 0.02 + 0.98 * alpha * alpha;
                y + coeff * (b - y)
            }
            FunEquation::Hipass => {
                let alpha = a.clamp(0.0, 1.0);
                let pole = 1.0 - (0.04 + 0.92 * alpha);
                (pole * (y + b - prev_b)).clamp(-1.0, 1.0)
            }
            FunEquation::BDivOneMinusA => {
                let denom = 1.0 - a;
                if abs_f32(denom) < 0.02 {
                    if b >= 0.0 {
                        1.0
                    } else {
                        -1.0
                    }
                } else {
                    (b / denom).clamp(-1.0, 1.0)
                }
            }
            FunEquation::ABMinusY => (a * (b - y)).clamp(-1.0, 1.0),
            FunEquation::SumSquared => {
                let s = (a + b).clamp(-1.0, 1.0);
                s * s
            }
            FunEquation::SinSum => sin_turns(0.5 * (a + b)),
            FunEquation::CosSum => cos_turns(0.5 * (a + b)),
            FunEquation::TriSum => tri_turns(0.5 * (a + b)),
            FunEquation::Warp1 => {
                let u = 0.5 * (b + 1.0);
                let split = (1.0 - 0.5 * abs_f32(a)).clamp(0.05, 0.95);
                let m = if u < split {
                    u / split
                } else {
                    1.0 - (u - split) / (1.0 - split)
                };
                let tri = 2.0 * m - 1.0;
                let mix = abs_f32(a);
                ((1.0 - mix) * b + mix * tri).clamp(-1.0, 1.0)
            }
            FunEquation::Warp2 => {
                let gain = 1.0 + 12.0 * abs_f32(a);
                let bias = 0.5 * a;
                ((b + bias) * gain).clamp(-1.0, 1.0)
            }
            FunEquation::Warp3 => {
                let qa = (a * 32_767.0) as i16 as u16;
                let qb = (b * 32_767.0) as i16 as u16;
                let res = !(qa & qb);
                ((res ^ qa) as i16 as f32 * (1.0 / 32_768.0)).clamp(-1.0, 1.0)
            }
            FunEquation::Warp4 => {
                let mut sign = if self.warp4_sign[idx] == 0.0 {
                    1.0
                } else {
                    self.warp4_sign[idx]
                };
                if abs_f32(b - prev_b) > abs_f32(a) {
                    sign = -sign;
                }
                self.warp4_sign[idx] = sign;
                (b * sign).clamp(-1.0, 1.0)
            }
            FunEquation::Warp5 => {
                let x = (1.0 + 3.0 * abs_f32(a)) * b;
                sin_turns(0.5 * x)
            }
            FunEquation::Warp6 => {
                let k = 0.85 * a;
                ((b + k) / (1.0 + k * b).max(0.1)).clamp(-1.0, 1.0)
            }
            FunEquation::Warp7 => {
                let folds = 1.0 + 4.0 * abs_f32(a);
                tri_turns(0.5 * folds * b)
            }
            FunEquation::Warp8 => wrap_bipolar(a * b * 8.0),
            FunEquation::And => if a > 0.5 && b > 0.5 { 1.0 } else { 0.0 },
            FunEquation::Or => if a > 0.5 || b > 0.5 { 1.0 } else { 0.0 },
            FunEquation::Xor => if (a > 0.5) ^ (b > 0.5) { 1.0 } else { 0.0 },
            FunEquation::BGreaterA => if b > a { 1.0 } else { 0.0 },
            FunEquation::RampAdd => step_ramp(&mut self.ramp_phase[idx], a + b),
            FunEquation::RampSub => step_ramp(&mut self.ramp_phase[idx], a - b),
            FunEquation::RampHalfSum => step_ramp(&mut self.ramp_phase[idx], 0.5 * (a + b)),
            FunEquation::RampQuarterSum => step_ramp(&mut self.ramp_phase[idx], 0.25 * (a + b)),
            FunEquation::RampMul => step_ramp(&mut self.ramp_phase[idx], a * b),
            FunEquation::RampNegMul => step_ramp(&mut self.ramp_phase[idx], -a * b),
            FunEquation::RampExp10 => step_ramp(&mut self.ramp_phase[idx], a * pow10_fast(b)),
            FunEquation::ChaosAYPlusB => wrap_bipolar(a * (y + b)),
            FunEquation::ChaosAYLinearB => wrap_bipolar(a * y + b),
            FunEquation::ChaosAPlus1YPlusB => wrap_bipolar((a + 1.0) * y + b),
            FunEquation::ChaosYPlusAYPlusB => wrap_bipolar(y + a * (y + b)),
            FunEquation::ChaosAAbsYPlusB => wrap_bipolar(a * abs_f32(y) + b),
            FunEquation::SampleBOnA => if rising_a { b } else { y },
            FunEquation::SampleBOnNotA => if falling_a { b } else { y },
            FunEquation::TrackBWhileA => if a_high { b } else { y },
            FunEquation::TrackBWhileNotA => if !a_high { b } else { y },
            FunEquation::DiodeSub => (a - b).clamp(0.0, 1.0),
            FunEquation::DiodePlusHalf => (a - b + 0.5).clamp(0.0, 1.0),
            FunEquation::DiodeMinusHalf => (a - b - 0.5).clamp(0.0, 1.0),
            FunEquation::DiodePlusQuarter => (a - b + 0.25).clamp(0.0, 1.0),
            FunEquation::DiodeMinusQuarter => (a - b - 0.25).clamp(0.0, 1.0),
        };
        let clean = if out.is_finite() {
            out.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        self.output[idx] = clean;
        clean
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct LayerRuntime {
    sample_pos: f32,
    pcm_pos: f32,
    pcm_started: bool,
    pcm_finished: bool,
    sample_dir: i8,
    active: bool,
    key_down: bool,
    sostenuto_held: bool,
    loop_reached: bool,
    delay_samples: u32,
    osc_phase: [f32; 3],
    detune_phase: f32,
    svf: [Svf2Pole; 3],
    one_pole: [f32; 3],
    envs: [Env7State; 3],
    impact_env: f32,
    lfos: [LfoState; 2],
    lfo_out: [(f32, f32); 2],
    asrs: [AsrState; 2],
    asr_out: [f32; 2],
    funs: FunBankState,
    rand_v: [f32; 2],
    rng: u32,
    note_midi: u8,
    vel_u7: u8,
    rel_vel_u7: u8,
    glide_cents_from_c4: f32,
}

impl LayerRuntime {
    fn reset(&mut self, seed: u32) {
        *self = Self::default();
        self.rng = seed ^ 0x6c8e_9cf5;
        self.sample_dir = 1;
    }
}

/// Global modulation sources shared when `ProgramCommon::FLAG_GLOBALS` is set (`GLFO2`, `GASR2`, `GFUN2`, `GFUN4`).
#[derive(Clone, Copy, Debug, Default)]
pub struct K2000GlobalState {
    lfo2: LfoState,
    lfo2_out: (f32, f32),
    asr2: AsrState,
    asr2_out: f32,
    fun2_4: [f32; 2],
    grand_v: [f32; 2],
    rng: u32,
}

/// Complete three-layer voice with independent filter state per DSP slot.
/// Standalone memory limit only; rack integration is separate.
#[derive(Clone, Debug)]
pub struct K2000Voice {
    layers: [LayerRuntime; PROGRAM_LAYERS],
    global: K2000GlobalState,
    prev_midi_cents: f32,
    has_prev_note: bool,
    prev_sostenuto: bool,
    active_channel_notes: u8,
    external_globals: bool,
}

const _: () = assert!(core::mem::size_of::<K2000Voice>() <= 896);

impl Default for K2000Voice {
    fn default() -> Self {
        Self::new()
    }
}

impl K2000Voice {
    pub fn new() -> Self {
        let mut v = Self {
            layers: [LayerRuntime::default(); PROGRAM_LAYERS],
            global: K2000GlobalState {
                rng: 0xa5a5_5a5a,
                ..K2000GlobalState::default()
            },
            prev_midi_cents: 0.0,
            has_prev_note: false,
            prev_sostenuto: false,
            active_channel_notes: 1,
            external_globals: false,
        };
        v.reset();
        v
    }

    pub fn reset(&mut self) {
        for (i, l) in self.layers.iter_mut().enumerate() {
            l.reset(0x9e37_79b9u32.wrapping_mul((i as u32) + 1));
        }
        self.global = K2000GlobalState {
            rng: 0xa5a5_5a5a,
            ..K2000GlobalState::default()
        };
        self.has_prev_note = false;
        self.prev_sostenuto = false;
        self.active_channel_notes=1;
        self.external_globals=false;
    }

    #[inline]
    pub fn is_active(&self) -> bool {
        self.layers
            .iter()
            .any(|l| l.active && !l.envs[0].is_finished())
    }

    pub fn steal_priority(&self, controllers: K2000Controllers) -> f32 {
        if !self.is_active() {
            return 0.0;
        }
        let mut best = 0.0_f32;
        for l in &self.layers {
            if !l.active || l.envs[0].is_finished() {
                continue;
            }
            let state_weight = if l.key_down {
                100.0
            } else if controllers.sustain() || l.sostenuto_held {
                60.0
            } else {
                15.0
            };
            let low_key_bonus = (127u8.saturating_sub(l.note_midi)) as f32 * 0.15;
            let score = state_weight + 25.0 * l.envs[0].level + low_key_bonus;
            if score > best {
                best = score;
            }
        }
        best
    }

    pub fn note_on(
        &mut self,
        program: &K2000Program,
        midi_note: u8,
        velocity: u8,
        sample_rate: f32,
        controllers: K2000Controllers,
    ) {
        if velocity==0 {self.note_off(program,64,sample_rate,controllers);return;}
        if midi_note>127 || velocity>127 || !program.is_valid(){return;}
        let note = midi_note;
        let vel = velocity;
        let inton = intonation_offset_cents(
            program.common.intonation,
            program.common.intonation_key,
            note,
        );
        let target_cents = (note as i32 - 60) as f32 * 100.0 + inton;
        let mono=program.common.flags & ProgramCommon::FLAG_MONOPHONIC !=0;
        let overlapping=self.layers.iter().any(|l|l.active&&l.key_down);
        let glide=mono && program.common.flags&ProgramCommon::FLAG_PORTAMENTO!=0
            && self.has_prev_note && (overlapping||program.common.flags&ProgramCommon::FLAG_ATTACK_PORTAMENTO!=0);
        // Interrupted glides start at the actual rendered pitch, not the
        // previous target. Across detached notes remember the last target.
        let start_cents=if glide {
            if overlapping {
                self.layers.iter().find(|l|l.active&&l.key_down)
                    .map(|l|l.glide_cents_from_c4).unwrap_or(self.prev_midi_cents)
            } else {self.prev_midi_cents}
        } else {target_cents};
        self.prev_midi_cents = target_cents;
        self.has_prev_note = true;

        let mut opaque_blocked = false;
        for (idx, spec) in program.layers.iter().enumerate() {
            let rt = &mut self.layers[idx];
            if !spec.zone.is_populated() || (spec.zone.flags & LayerZone::FLAG_TRIG_REV != 0) {
                rt.active = false;
                continue;
            }
            if note < spec.zone.lo_key
                || note > spec.zone.hi_key
                || vel < spec.zone.lo_vel
                || vel > spec.zone.hi_vel
                || opaque_blocked
            {
                rt.active = false;
                continue;
            }
            if spec.zone.enable_ctl != ControlSource::On {
                // Read note-dependent enable sources from this incoming note.
                let mut candidate=*rt;
                candidate.note_midi=note;
                candidate.vel_u7=vel;
                candidate.key_down=true;
                let raw_ctl = read_control_source(
                    spec.zone.enable_ctl,
                    &candidate,
                    &self.global,
                    controllers,
                    None,
                    1.0,
                    self.active_channel_notes,
                    program.common.flags & ProgramCommon::FLAG_GLOBALS != 0,
                );
                let ctl_127 = ((raw_ctl.clamp(0.0, 1.0) * 127.0) + 0.5) as u8;
                let in_win = ctl_127 >= spec.zone.enable_min && ctl_127 <= spec.zone.enable_max;
                let enabled = if spec.zone.flags & LayerZone::FLAG_ENABLE_REV != 0 {
                    !in_win
                } else {
                    in_win
                };
                if !enabled {
                    rt.active = false;
                    continue;
                }
            }
            if spec.zone.flags & LayerZone::FLAG_OPAQUE != 0 {
                opaque_blocked = true;
            }

            let legato_retrig = mono && overlapping
                && (program.common.flags & ProgramCommon::FLAG_LEGATO != 0)
                && rt.active && rt.key_down
                && !rt.envs[0].is_finished();

            rt.active = true;
            rt.key_down = true;
            rt.sostenuto_held = false;
            if !legato_retrig {rt.loop_reached=false;}
            rt.note_midi = note;
            rt.vel_u7 = vel;
            rt.rel_vel_u7 = 64;
            rt.glide_cents_from_c4 = start_cents;

            if !legato_retrig {
                rt.pcm_pos=0.0;
                rt.pcm_started=false;
                rt.pcm_finished=false;
                rt.sample_pos = if spec.keymap.playback_mode() == PlaybackMode::Reverse {
                    0.9999
                } else {
                    0.0
                };
                rt.sample_dir = if spec.keymap.playback_mode() == PlaybackMode::Reverse {
                    -1
                } else {
                    1
                };
                rt.osc_phase = [0.0; 3];
                rt.detune_phase = 0.0;
                rt.svf = [Svf2Pole::default(); 3];
                rt.one_pole = [0.0; 3];
                rt.envs[0].trigger(spec.envs[0], true);
                rt.envs[1].trigger(spec.envs[1], false);
                rt.envs[2].trigger(spec.envs[2], false);
                rt.impact_env = if spec.env_ctl.impact_half_db > 0 {
                    1.0
                } else {
                    0.0
                };
                rt.lfos[0].reset(spec.lfos[0]);
                rt.lfos[1].reset(spec.lfos[1]);
                rt.asrs[0].reset();
                rt.asrs[1].reset();
                rt.funs.reset();

                let dly_scale = if spec.zone.delay_ctl == ControlSource::Off {
                    0.0
                } else {
                    read_control_source(
                        spec.zone.delay_ctl,
                        rt,
                        &self.global,
                        controllers,
                        None,
                        1.0,
                        self.active_channel_notes,
                        false,
                    )
                    .clamp(0.0, 1.0)
                };
                let dly_sec = decode_env_time_seconds(spec.zone.max_delay) * dly_scale;
                rt.delay_samples = (dly_sec * sample_rate.max(8_000.0)) as u32;
            }
        }
    }

    pub fn note_off(
        &mut self,
        program: &K2000Program,
        release_velocity: u8,
        sample_rate: f32,
        controllers: K2000Controllers,
    ) {
        let rvel = release_velocity.min(127);
        let _ = (sample_rate,controllers);
        for (idx, spec) in program.layers.iter().enumerate() {
            let rt = &mut self.layers[idx];
            // Reverse-trigger zones need a separate armed-note lifecycle.
            // is_valid rejects them instead of allowing stale-note ghosts.
            if spec.zone.flags & LayerZone::FLAG_TRIG_REV != 0 {continue;}
            if rt.active {
                rt.key_down = false;
                rt.rel_vel_u7 = rvel;
            }
        }
    }

    pub fn trigger_hz(
        &mut self,
        program: &K2000Program,
        hz: f32,
        velocity_norm: f32,
        sample_rate: f32,
        controllers: K2000Controllers,
    ) {
        if !hz.is_finite()||hz<=0.0||!velocity_norm.is_finite()||velocity_norm<=0.0{return;}
        let ratio = (hz.max(8.0) / C4_HZ).clamp(0.01, 64.0);
        let cents_from_c4 = approx_log2(ratio) * 1200.0;
        let midi_approx = ((60.0 + cents_from_c4 * 0.01 + 0.5) as i32).clamp(0, 127) as u8;
        let vel_u7 = ((velocity_norm.clamp(0.01, 1.0) * 127.0) + 0.5) as u8;
        self.note_on(program, midi_approx, vel_u7, sample_rate, controllers);
        for rt in &mut self.layers {
            if rt.active {
                rt.glide_cents_from_c4 = cents_from_c4;
            }
        }
        self.prev_midi_cents = cents_from_c4;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn step_stereo(
        &mut self,
        program: &K2000Program,
        sample_rate: f32,
        gate: bool,
        controllers: K2000Controllers,
        bus_word: Option<u8>,
        sample_bank: Option<&SampleBank>,
        extended_memory: Option<&dyn ExtendedMemory>,
        audio_input: K2000AudioInput,
        tracker_lock: Option<&SoundLock>,
    ) -> [f32; 2] {
        let sr = if sample_rate.is_finite(){sample_rate.clamp(8_000.0,384_000.0)}else{48_000.0};
        let dt = 1.0 / sr;

        let sos_now = controllers.sostenuto();
        if sos_now && !self.prev_sostenuto {
            for (idx, rt) in self.layers.iter_mut().enumerate() {
                if rt.active
                    && rt.key_down
                    && (program.layers[idx].zone.flags & LayerZone::FLAG_SOSTENUTO != 0)
                {
                    rt.sostenuto_held = true;
                }
            }
        } else if !sos_now && self.prev_sostenuto {
            for rt in &mut self.layers {
                rt.sostenuto_held = false;
            }
        }
        self.prev_sostenuto = sos_now;

        if !gate {
            for rt in &mut self.layers {
                rt.key_down = false;
            }
        }

        let globals_on = program.common.flags & ProgramCommon::FLAG_GLOBALS != 0;
        if globals_on && !self.external_globals {
            let l0 = &program.layers[0];
            let g_rate = if l0.lfos[1].rate_ctl == ControlSource::ModWheel {
                controllers.mod_wheel as f32 * (1.0 / 127.0)
            } else {
                0.0
            };
            self.global.lfo2_out = self.global.lfo2.step(l0.lfos[1], g_rate, dt);
            self.global.asr2_out = self.global.asr2.step(l0.asrs[1], gate, dt);
            self.global.grand_v[0] = next_rng(&mut self.global.rng);
            self.global.grand_v[1] =
                (0.995 * self.global.grand_v[1] + 0.05 * next_rng(&mut self.global.rng))
                    .clamp(-1.0, 1.0);
        }

        let mut mix_l = 0.0_f32;
        let mut mix_r = 0.0_f32;

        for layer_idx in 0..PROGRAM_LAYERS {
            let spec = &program.layers[layer_idx];
            let rt = &mut self.layers[layer_idx];
            if !rt.active && !matches!(audio_input, K2000AudioInput::Through(_)) {
                continue;
            }
            if !spec.zone.is_populated() {
                continue;
            }
            if rt.delay_samples > 0 {
                rt.delay_samples -= 1;
                continue;
            }

            if program.common.flags & (ProgramCommon::FLAG_MONOPHONIC|ProgramCommon::FLAG_PORTAMENTO) == (ProgramCommon::FLAG_MONOPHONIC|ProgramCommon::FLAG_PORTAMENTO) {
                let max_cents = 100.0*program.common.portamento_keys_per_second()*dt;
                let diff = self.prev_midi_cents - rt.glide_cents_from_c4;
                if abs_f32(diff) <= max_cents {
                    rt.glide_cents_from_c4 = self.prev_midi_cents;
                } else if diff > 0.0 {
                    rt.glide_cents_from_c4 += max_cents;
                } else {
                    rt.glide_cents_from_c4 -= max_cents;
                }
            }

            let sus_held = (spec.zone.flags & LayerZone::FLAG_SUSTAIN != 0) && controllers.sustain();
            let freeze_held =
                (spec.zone.flags & LayerZone::FLAG_FREEZE != 0) && controllers.freeze();
            let note_sustained = rt.key_down || sus_held || rt.sostenuto_held;
            let hold_thru_att = spec.zone.flags & LayerZone::FLAG_HOLD_THROUGH_ATTACK != 0;

            let ctl_rate_mod = if spec.env_ctl.rate_src == ControlSource::Off {
                0.0
            } else {
                read_control_source(
                    spec.env_ctl.rate_src,
                    rt,
                    &self.global,
                    controllers,
                    bus_word,
                    1.0,
                    self.active_channel_notes,
                    globals_on,
                ) * (spec.env_ctl.rate_depth as f32 * (1.0 / 32.0))
            };
            let vel_att_mod = (rt.vel_u7 as f32 - 64.0) * (1.0 / 128.0);
            let att_scale = exp2_fast(
                spec.env_ctl.att_rate_adj as f32 * (1.0 / 32.0) + ctl_rate_mod + 0.35 * vel_att_mod,
            );
            let dec_scale = exp2_fast(spec.env_ctl.dec_rate_adj as f32 * (1.0 / 32.0) + ctl_rate_mod);
            let rel_scale = exp2_fast(spec.env_ctl.rel_rate_adj as f32 * (1.0 / 32.0) + ctl_rate_mod);

            let amp_env = if matches!(audio_input, K2000AudioInput::Through(_)) {
                1.0
            } else {
                rt.envs[0].step(
                    spec.envs[0],
                    dt,
                    att_scale,
                    dec_scale,
                    rel_scale,
                    note_sustained,
                    freeze_held,
                    hold_thru_att,
                    true,
                )
            };
            let _env2 = rt.envs[1].step(
                spec.envs[1],
                dt,
                att_scale,
                dec_scale,
                rel_scale,
                note_sustained,
                freeze_held,
                false,
                false,
            );
            let _env3 = rt.envs[2].step(
                spec.envs[2],
                dt,
                att_scale,
                dec_scale,
                rel_scale,
                note_sustained,
                freeze_held,
                false,
                false,
            );

            if rt.envs[0].is_finished() && !matches!(audio_input, K2000AudioInput::Through(_)) {
                rt.active = false;
                continue;
            }

            let impact_gain = if rt.impact_env > 0.0 {
                rt.impact_env = (rt.impact_env - dt * 50.0).max(0.0);
                db_to_linear(spec.env_ctl.impact_half_db as f32 * 0.5 * rt.impact_env)
            } else {
                1.0
            };

            for lfo_i in 0..2 {
                if lfo_i==1 && globals_on && self.external_globals {continue;}
                let r_ctl = read_control_source(
                    spec.lfos[lfo_i].rate_ctl,
                    rt,
                    &self.global,
                    controllers,
                    bus_word,
                    1.0,
                    self.active_channel_notes,
                    globals_on,
                );
                rt.lfo_out[lfo_i] = rt.lfos[lfo_i].step(spec.lfos[lfo_i], r_ctl, dt);
            }
            for asr_i in 0..2 {
                if asr_i==1 && globals_on && self.external_globals {continue;}
                let trig_v = if spec.asrs[asr_i].trig_ctl == ControlSource::On {
                    if note_sustained {
                        1.0
                    } else {
                        0.0
                    }
                } else {
                    read_control_source(
                        spec.asrs[asr_i].trig_ctl,
                        rt,
                        &self.global,
                        controllers,
                        bus_word,
                        1.0,
                        self.active_channel_notes,
                        globals_on,
                    )
                };
                rt.asr_out[asr_i] = rt.asrs[asr_i].step(spec.asrs[asr_i], trig_v > 0.5, dt);
            }

            rt.funs.clock_accum += FUN_CONTROL_RATE_HZ * dt;
            if rt.funs.clock_accum >= 1.0 {
                rt.funs.clock_accum -= floor_f32(rt.funs.clock_accum);
                let r_raw = next_rng(&mut rt.rng);
                rt.rand_v[0] = r_raw;
                rt.rand_v[1] = (0.78 * rt.rand_v[1] + 0.45 * next_rng(&mut rt.rng)).clamp(-1.0, 1.0);
                let dt_tick = 1.0 / FUN_CONTROL_RATE_HZ;
                for f_idx in 0..FUN_UNITS {
                    if globals_on && self.external_globals && (f_idx==1||f_idx==3){continue;}
                    let f_spec = spec.funs[f_idx];
                    let val_a = read_control_source(
                        f_spec.input_a,
                        rt,
                        &self.global,
                        controllers,
                        bus_word,
                        1.0,
                        self.active_channel_notes,
                        globals_on,
                    );
                    let val_b = read_control_source(
                        f_spec.input_b,
                        rt,
                        &self.global,
                        controllers,
                        bus_word,
                        1.0,
                        self.active_channel_notes,
                        globals_on,
                    );
                    let out = rt.funs.evaluate_one(
                        f_idx,
                        f_spec.equation,
                        val_a,
                        val_b,
                        f_spec.input_b.is_unipolar(),
                        dt_tick,
                    );
                    if globals_on && layer_idx == 0 {
                        if f_idx == 1 {
                            self.global.fun2_4[0] = out;
                        } else if f_idx == 3 {
                            self.global.fun2_4[1] = out;
                        }
                    }
                }
            }

            let bend_st = if spec.pb_override_st != 0 {
                spec.pb_override_st as f32
            } else {
                program.common.bend_range_st as f32
            };
            let pwheel_cents = (controllers.pitch_wheel as f32 * (1.0 / 127.0)) * bend_st * 100.0;
            let key_offset_from_c4 = rt.glide_cents_from_c4 * 0.01;
            let km_cents = (spec.keymap.xpose_st as f32 * 100.0)
                + key_offset_from_c4 * (spec.keymap.key_trk_2ct as f32 * 2.0)
                + (rt.vel_u7 as f32 * (1.0 / 127.0)) * (spec.keymap.vel_trk_st as f32 * 100.0);

            let pitch_mod_cents = eval_pitch_page(
                &spec.pages[0],
                rt,
                &self.global,
                controllers,
                bus_word,
                key_offset_from_c4,
                globals_on,
                self.active_channel_notes,
            );
            let total_cents_from_c4 = km_cents + pitch_mod_cents + pwheel_cents;
            let base_hz = midi_key_to_hz(total_cents_from_c4).clamp(8.0, 20_000.0);
            let pb_rate = (base_hz / C4_HZ).clamp(0.0625, 16.0);

            let (lock_warp, lock_cut_cents, lock_res_db) = if let Some(lock) = tracker_lock {
                let w = if lock.has_param(1) {
                    (lock.values[1] - 0.5) * 600.0
                } else {
                    0.0
                };
                let c = if lock.has_param(5) {
                    (lock.values[5] - 0.5) * 4800.0
                } else {
                    0.0
                };
                let r = if lock.has_param(6) {
                    (lock.values[6] - 0.5) * 180.0
                } else {
                    0.0
                };
                (w, c, r)
            } else {
                (0.0, 0.0, 0.0)
            };

            if matches!(audio_input, K2000AudioInput::Through(_)) && rt.vel_u7 == 0 {
                rt.vel_u7 = 108;
            }
            let src_pair = step_keymap_source(
                spec,
                rt,
                base_hz,
                sr,
                pb_rate,
                sample_bank,
                extended_memory,
                audio_input,
            );
            let src_mono = if matches!(audio_input, K2000AudioInput::Through(_) | K2000AudioInput::Gated(_)) {
                src_pair[layer_idx & 1]
            } else {
                0.5 * (src_pair[0] + src_pair[1])
            };

            let (upper_wire, lower_wire, is_split) = step_vast_algorithm(
                spec,
                rt,
                &self.global,
                controllers,
                bus_word,
                globals_on,
                self.active_channel_notes,
                src_mono,
                key_offset_from_c4,
                pb_rate,
                amp_env * impact_gain,
                sr,
                lock_warp,
                lock_cut_cents,
                lock_res_db,
            );

            let xfade_gain = if spec.output.xfade_ctl == ControlSource::Off {
                1.0
            } else {
                read_control_source(
                    spec.output.xfade_ctl,
                    rt,
                    &self.global,
                    controllers,
                    bus_word,
                    pb_rate,
                    self.active_channel_notes,
                    globals_on,
                )
                .clamp(0.0, 1.0)
            };

            let pan_shift = match spec.output.pan_mode() {
                PanMode::Fixed => 0.0,
                PanMode::PlusMidi => (controllers.pan_cc10 as f32 - 64.0) * (1.0 / 64.0),
                PanMode::AutoKey => {
                    key_offset_from_c4 * (1.0 / 36.0)
                        + (controllers.pan_cc10 as f32 - 64.0) * (1.0 / 64.0)
                }
                PanMode::ReverseKey => {
                    -key_offset_from_c4 * (1.0 / 36.0)
                        + (controllers.pan_cc10 as f32 - 64.0) * (1.0 / 64.0)
                }
            };
            // PANNER controls internal wires, not MIDI output panning.

            let prog_gain = db_to_linear(program.common.out_gain_db as f32) * xfade_gain;
            let cc7_gain = (controllers.volume_cc7 as f32 * (1.0 / 127.0))
                * (controllers.expression_cc11 as f32 * (1.0 / 127.0));

            if is_split {
                let u_pan = ((spec.output.upper_pan as f32 * (1.0 / 64.0))
                    + pan_shift)
                    .clamp(-1.0, 1.0);
                let l_pan = ((spec.output.lower_pan as f32 * (1.0 / 64.0))
                    + pan_shift)
                    .clamp(-1.0, 1.0);
                let u_g = db_to_linear(spec.output.upper_gain_db as f32) * prog_gain * cc7_gain;
                let l_g = db_to_linear(spec.output.lower_gain_db as f32) * prog_gain * cc7_gain;
                let [ul, ur] = constant_power_pan(u_pan);
                let [ll, lr] = constant_power_pan(l_pan);
                mix_l += upper_wire * u_g * ul + lower_wire * l_g * ll;
                mix_r += upper_wire * u_g * ur + lower_wire * l_g * lr;
            } else if spec.keymap.is_stereo() {
                let u_pan =
                    ((spec.output.upper_pan as f32 * (1.0 / 64.0)) + pan_shift).clamp(-1.0, 1.0);
                let l_pan =
                    ((spec.output.lower_pan as f32 * (1.0 / 64.0)) + pan_shift).clamp(-1.0, 1.0);
                let g = db_to_linear(spec.output.upper_gain_db as f32) * prog_gain * cc7_gain;
                let [ul, ur] = constant_power_pan(u_pan);
                let [ll, lr] = constant_power_pan(l_pan);
                mix_l += upper_wire * g * 0.5 * (ul + ll);
                mix_r += upper_wire * g * 0.5 * (ur + lr);
            } else {
                let pan = ((spec.output.upper_pan as f32 * (1.0 / 64.0)) + pan_shift)
                    .clamp(-1.0, 1.0);
                let g = db_to_linear(spec.output.upper_gain_db as f32) * prog_gain * cc7_gain;
                let [pl, pr] = constant_power_pan(pan);
                mix_l += upper_wire * g * pl;
                mix_r += upper_wire * g * pr;
            }
        }

        // Return the linear stereo sum. Headroom/output limiting belongs
        // to the host, not an implicit instrument-dependent gain stage.
        [if mix_l.is_finite(){mix_l}else{0.0},if mix_r.is_finite(){mix_r}else{0.0}]
    }
}

#[inline]
fn constant_power_pan(pan: f32) -> [f32; 2] {
    // sqrt law: unity at the selected endpoint and constant squared gain.
    fn sqrt01(x: f32) -> f32 {
        if x <= 0.0 { return 0.0; }
        let mut y = f32::from_bits((x.to_bits() >> 1) + 0x1fc0_0000);
        for _ in 0..3 { y = 0.5 * (y + x / y); }
        y
    }
    let p = if pan.is_finite() { pan.clamp(-1.0,1.0) } else { 0.0 };
    [sqrt01(0.5*(1.0-p)),sqrt01(0.5*(1.0+p))]
}

#[inline]
fn approx_log2(x: f32) -> f32 {
    let bits = x.max(1.0e-12).to_bits();
    let exp = ((bits >> 23) as i32) - 127;
    let m = f32::from_bits((bits & 0x007f_ffff) | 0x3f80_0000);
    let t = (m - 1.0) / (m + 1.0);
    let t2 = t * t;
    let ln_m = 2.0 * t * (1.0 + t2 * (0.333_333_34 + t2 * 0.200_000_0));
    exp as f32 + ln_m * 1.442_695
}

// ============================================================================
// Control Source Reader & Common DSP Control Page Evaluators
// ============================================================================

#[allow(clippy::too_many_arguments)]
#[inline]
fn read_control_source(
    src: ControlSource,
    rt: &LayerRuntime,
    global: &K2000GlobalState,
    ctl: K2000Controllers,
    bus_word: Option<u8>,
    pb_rate: f32,
    chan_notes: u8,
    globals_on: bool,
) -> f32 {
    match src {
        ControlSource::Off => 0.0,
        ControlSource::On => 1.0,
        ControlSource::NegOn => -1.0,
        ControlSource::ModWheel => ctl.mod_wheel.min(127) as f32 * (1.0 / 127.0),
        ControlSource::BiModWheel => (ctl.mod_wheel.min(127) as f32 - 64.0) * (1.0 / 63.5),
        ControlSource::PitchWheel => (ctl.pitch_wheel as f32 * (1.0 / 127.0)).clamp(-1.0, 1.0),
        ControlSource::AbsPitchWheel => abs_f32(ctl.pitch_wheel as f32 * (1.0 / 127.0)).min(1.0),
        ControlSource::DataSlider => ctl.data_slider.min(127) as f32 * (1.0 / 127.0),
        ControlSource::BiDataSlider => (ctl.data_slider.min(127) as f32 - 64.0) * (1.0 / 63.5),
        ControlSource::FootPedal => ctl.foot_pedal.min(127) as f32 * (1.0 / 127.0),
        ControlSource::VolumeCc7 => ctl.volume_cc7.min(127) as f32 * (1.0 / 127.0),
        ControlSource::PanCc10 => (ctl.pan_cc10.min(127) as f32 - 64.0) * (1.0 / 63.5),
        ControlSource::ExpressionCc11 => ctl.expression_cc11.min(127) as f32 * (1.0 / 127.0),
        ControlSource::AuxBend1 => (ctl.aux_bend1 as f32 * (1.0 / 127.0)).clamp(-1.0, 1.0),
        ControlSource::AuxBend2 => (ctl.aux_bend2 as f32 * (1.0 / 127.0)).clamp(-1.0, 1.0),
        ControlSource::SustainSw => if ctl.sustain() { 1.0 } else { 0.0 },
        ControlSource::SostenutoSw => if ctl.sostenuto() { 1.0 } else { 0.0 },
        ControlSource::FreezeSw => if ctl.freeze() { 1.0 } else { 0.0 },
        ControlSource::MonoPressure => ctl.mono_pressure.min(127) as f32 * (1.0 / 127.0),
        ControlSource::BiMonoPressure => (ctl.mono_pressure.min(127) as f32 - 64.0) * (1.0 / 63.5),
        ControlSource::PolyPressure => ctl.poly_pressure.min(127) as f32 * (1.0 / 127.0),
        ControlSource::BiPolyPressure => (ctl.poly_pressure.min(127) as f32 - 64.0) * (1.0 / 63.5),
        ControlSource::KeyNum => rt.note_midi.min(127) as f32 * (1.0 / 127.0),
        ControlSource::BiKeyNum => (rt.note_midi.min(127) as f32 - 60.0) * (1.0 / 60.0),
        ControlSource::AttVel => rt.vel_u7.min(127) as f32 * (1.0 / 127.0),
        ControlSource::BiAttVel => (rt.vel_u7.min(127) as f32 - 64.0) * (1.0 / 63.5),
        ControlSource::RelVel => rt.rel_vel_u7.min(127) as f32 * (1.0 / 127.0),
        ControlSource::VTrig1 => if rt.vel_u7 >= 64 { 1.0 } else { 0.0 },
        ControlSource::VTrig2 => if rt.vel_u7 >= 96 { 1.0 } else { 0.0 },
        ControlSource::NoteState => {
            if rt.key_down || ctl.sustain() || rt.sostenuto_held {
                1.0
            } else {
                0.0
            }
        }
        ControlSource::KeyState => if rt.key_down { 1.0 } else { 0.0 },
        ControlSource::ChanState => if chan_notes > 0 { 1.0 } else { 0.0 },
        ControlSource::LoopState => if rt.loop_reached { 1.0 } else { 0.0 },
        ControlSource::PlaybackRate => (approx_log2(pb_rate) * 0.25).clamp(-1.0, 1.0),
        ControlSource::ChanCount => ((chan_notes.saturating_sub(1)) as f32 * (1.0 / 23.0)).min(1.0),
        ControlSource::RandV1 => rt.rand_v[0],
        ControlSource::RandV2 => rt.rand_v[1],
        ControlSource::GRandV1 => global.grand_v[0],
        ControlSource::GRandV2 => global.grand_v[1],
        ControlSource::Asr1 => rt.asr_out[0],
        ControlSource::Asr2 => if globals_on { global.asr2_out } else { rt.asr_out[1] },
        ControlSource::Lfo1 => rt.lfo_out[0].0,
        ControlSource::Lfo1Phase => rt.lfo_out[0].1,
        ControlSource::Lfo2 => if globals_on { global.lfo2_out.0 } else { rt.lfo_out[1].0 },
        ControlSource::Lfo2Phase => if globals_on { global.lfo2_out.1 } else { rt.lfo_out[1].1 },
        ControlSource::AmpEnv => rt.envs[0].level,
        ControlSource::Env2 => rt.envs[1].level,
        ControlSource::Env3 => rt.envs[2].level,
        ControlSource::Fun1 => rt.funs.output[0],
        ControlSource::Fun2 => if globals_on { global.fun2_4[0] } else { rt.funs.output[1] },
        ControlSource::Fun3 => rt.funs.output[2],
        ControlSource::Fun4 => if globals_on { global.fun2_4[1] } else { rt.funs.output[3] },
        ControlSource::ByteBus => bus_word.unwrap_or(0) as f32 * (1.0 / 255.0),
        ControlSource::BiByteBus => (bus_word.unwrap_or(128) as f32 - 127.5) * (1.0 / 127.5),
        ControlSource::ConstNeg75 => -0.75,
        ControlSource::ConstNeg50 => -0.50,
        ControlSource::ConstNeg25 => -0.25,
        ControlSource::ConstPos10 => 0.10,
        ControlSource::ConstPos25 => 0.25,
        ControlSource::ConstPos50 => 0.50,
        ControlSource::ConstPos75 => 0.75,
        ControlSource::ConstPos90 => 0.90,
    }
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn eval_src1_src2(
    page: &ControlPage,
    rt: &LayerRuntime,
    global: &K2000GlobalState,
    ctl: K2000Controllers,
    bus_word: Option<u8>,
    pb_rate: f32,
    globals_on: bool,
    chan_notes: u8,
    src2_unit_scale: f32,
) -> f32 {
    let s1 = if page.src1 == ControlSource::Off {
        0.0
    } else {
        read_control_source(
            page.src1, rt, global, ctl, bus_word, pb_rate, chan_notes, globals_on,
        ) * page.src1_depth as f32
    };
    let s2 = if page.src2 == ControlSource::Off {
        0.0
    } else {
        let mod_sig = read_control_source(
            page.src2, rt, global, ctl, bus_word, pb_rate, chan_notes, globals_on,
        );
        let d_ctl = if page.dpt_ctl == ControlSource::Off {
            0.0
        } else {
            read_control_source(
                page.dpt_ctl,
                rt,
                global,
                ctl,
                bus_word,
                pb_rate,
                chan_notes,
                globals_on,
            )
            .clamp(0.0, 1.0)
        };
        let min_d = page.min_depth as f32 * src2_unit_scale;
        let max_d = page.max_depth as f32 * src2_unit_scale;
        mod_sig * (min_d + (max_d - min_d) * d_ctl)
    };
    s1 + s2
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn eval_pitch_page(
    page: &ControlPage,
    rt: &LayerRuntime,
    global: &K2000GlobalState,
    ctl: K2000Controllers,
    bus_word: Option<u8>,
    key_from_c4: f32,
    globals_on: bool,
    chan_notes: u8,
) -> f32 {
    let base_cents = page.coarse as f32 + page.fine as f32;
    let kt_cents = key_from_c4 * (page.key_trk as f32 * 2.0);
    let vt_cents = (rt.vel_u7 as f32 * (1.0 / 127.0)) * (page.vel_trk as f32 * 100.0);
    let mod_cents = eval_src1_src2(
        page, rt, global, ctl, bus_word, 1.0, globals_on, chan_notes, 100.0,
    );
    base_cents + kt_cents + vt_cents + mod_cents
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn eval_freq_hz(
    page: &ControlPage,
    rt: &LayerRuntime,
    global: &K2000GlobalState,
    ctl: K2000Controllers,
    bus_word: Option<u8>,
    key_from_c4: f32,
    pb_rate: f32,
    globals_on: bool,
    chan_notes: u8,
    extra_cents: f32,
) -> f32 {
    let cents = page.coarse as f32
        + page.fine as f32
        + extra_cents
        + key_from_c4 * (page.key_trk as f32 * 2.0)
        + (rt.vel_u7 as f32 * (1.0 / 127.0)) * (page.vel_trk as f32 * 100.0)
        + eval_src1_src2(
            page, rt, global, ctl, bus_word, pb_rate, globals_on, chan_notes, 100.0,
        );
    midi_key_to_hz(cents).clamp(16.0, 20_000.0)
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn eval_db_page(
    page: &ControlPage,
    rt: &LayerRuntime,
    global: &K2000GlobalState,
    ctl: K2000Controllers,
    bus_word: Option<u8>,
    key_from_c4: f32,
    pb_rate: f32,
    globals_on: bool,
    chan_notes: u8,
    is_final_amp: bool,
    extra_tenth_db: f32,
) -> f32 {
    let vel_norm = rt.vel_u7 as f32 * (1.0 / 127.0);
    let vt_db = if is_final_amp {
        -(1.0 - vel_norm) * (page.vel_trk as f32 * 0.5)
    } else {
        vel_norm * (page.vel_trk as f32 * 0.5)
    };
    let tenth_db = page.coarse as f32
        + extra_tenth_db
        + eval_src1_src2(
            page, rt, global, ctl, bus_word, pb_rate, globals_on, chan_notes, 5.0,
        );
    (tenth_db * 0.1) + key_from_c4 * (page.key_trk as f32 * 0.02) + vt_db
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn eval_milli_page(
    page: &ControlPage,
    rt: &LayerRuntime,
    global: &K2000GlobalState,
    ctl: K2000Controllers,
    bus_word: Option<u8>,
    key_from_c4: f32,
    pb_rate: f32,
    globals_on: bool,
    chan_notes: u8,
    extra_milli: f32,
) -> f32 {
    let m = page.coarse as f32
        + extra_milli
        + key_from_c4 * (page.key_trk as f32 * 4.0)
        + (rt.vel_u7 as f32 * (1.0 / 127.0)) * (page.vel_trk as f32 * 10.0)
        + eval_src1_src2(
            page, rt, global, ctl, bus_word, pb_rate, globals_on, chan_notes, 10.0,
        );
    m * 0.001
}

// ============================================================================
// Clean-Room Multi-Root Keymap & SampleBank / OTIS / LiveInput Generator
// ============================================================================

#[allow(clippy::too_many_arguments)]
fn step_keymap_source(
    spec: &K2000Layer,
    rt: &mut LayerRuntime,
    hz: f32,
    sample_rate: f32,
    pb_rate: f32,
    sample_bank: Option<&SampleBank>,
    extended_memory: Option<&dyn ExtendedMemory>,
    audio_input: K2000AudioInput,
) -> [f32; 2] {
    match audio_input {
        K2000AudioInput::Gated(pair) | K2000AudioInput::Through(pair) => {
            return pair.map(|x|if x.is_finite(){x}else{0.0});
        }
        K2000AudioInput::InternalKeymap => {}
    }

    let pb_mode = spec.keymap.playback_mode();
    if pb_mode == PlaybackMode::Noise || spec.keymap.keymap1 == KeymapId::WhiteNoise {
        let n = next_rng(&mut rt.rng) * 0.5;
        return [n, n];
    }
    if pb_mode == PlaybackMode::LiveInput {
        return [0.0, 0.0];
    }

    let km_code = spec.keymap.keymap1 as u8;
    if km_code >= 100 {
        let bank_idx = (km_code - 100) as usize;
        let mem: Option<&dyn ExtendedMemory> = match extended_memory {
            Some(ext) => Some(ext),
            None => sample_bank.map(|sb| sb as &dyn ExtendedMemory),
        };
        let Some(sample)=mem.and_then(|m|m.bank(bank_idx)) else{return [0.0;2];};
        if sample.pcm.is_empty() || !sample.region.is_valid() || !sample.c4_rate.is_finite() || sample.c4_rate<=0.0{
            return [0.0;2];
        }
        let pcm=&sample.pcm[sample.region.frames(sample.pcm.len())];
        let advance=(sample.c4_rate/sample_rate)*pb_rate;
        let sample=read_pcm_region(rt,pcm,advance,pb_mode,sample.region.loop_enabled);
        return [sample,sample];
    }

    let dt = (hz / sample_rate).clamp(0.0, 0.48);
    let step_signed = if pb_mode == PlaybackMode::Reverse {
        -dt
    } else if pb_mode == PlaybackMode::BiDirectional {
        dt * rt.sample_dir as f32
    } else {
        dt
    };
    let next_p = rt.sample_pos + step_signed;
    if pb_mode == PlaybackMode::BiDirectional {
        if next_p >= 1.0 {
            rt.sample_pos = 1.0 - (next_p - 1.0).clamp(0.0, 1.0);
            rt.sample_dir = -1;
            rt.loop_reached = true;
        } else if next_p <= 0.0 {
            rt.sample_pos = (-next_p).clamp(0.0, 1.0);
            rt.sample_dir = 1;
            rt.loop_reached = true;
        } else {
            rt.sample_pos = next_p;
        }
    } else {
        if next_p >= 1.0 || next_p < 0.0 {
            rt.loop_reached = true;
        }
        rt.sample_pos = wrap_unit(next_p);
    }

    let p = rt.sample_pos;
    let timbre = ((spec.keymap.timbre_shift_st as f32 * 0.03) + 0.5).clamp(0.0, 1.0);
    let sample = match spec.keymap.keymap1 {
        KeymapId::Silence => 0.0,
        KeymapId::GrandPiano => {
            let vel = rt.vel_u7 as f32 * (1.0 / 127.0);
            let f1 = sin_turns(p);
            let f2 = sin_turns(2.0 * p + 0.08 * f1) * (0.42 + 0.22 * vel);
            let f3 = sin_turns(3.0 * p) * (0.18 + 0.20 * vel) * (1.0 - dt * 2.0).max(0.0);
            let f4 = sin_turns(4.0 * p + 0.05) * (0.10 * vel) * (1.0 - dt * 3.0).max(0.0);
            0.42 * (f1 + f2 + f3 + f4)
        }
        KeymapId::DualElecPiano => {
            let vel = rt.vel_u7 as f32 * (1.0 / 127.0);
            let body = sin_turns(p + (0.18 + 0.45 * vel * rt.envs[0].level) * sin_turns(p));
            let tine =
                sin_turns(7.0 * p) * 0.14 * vel * rt.envs[0].level * (1.0 - dt * 6.0).max(0.0);
            0.48 * (body + tine)
        }
        KeymapId::Clavinet => 0.48 * bandlimited_square(p, dt, 0.22 + 0.15 * timbre),
        KeymapId::DrawbarOrgan => {
            let s = 0.34 * sin_turns(0.5 * p)
                + 0.20 * sin_turns(1.5 * p)
                + 0.36 * sin_turns(p)
                + 0.22 * sin_turns(2.0 * p)
                + 0.12 * sin_turns(3.0 * p) * (1.0 - dt * 2.5).max(0.0)
                + 0.14 * sin_turns(4.0 * p) * (1.0 - dt * 3.5).max(0.0);
            0.42 * s
        }
        KeymapId::EnsembleStrings => {
            rt.detune_phase = wrap_unit(rt.detune_phase + dt * 1.0035);
            let s1 = bandlimited_saw(p, dt);
            let s2 = bandlimited_saw(rt.detune_phase, dt);
            0.34 * (s1 + s2 + 0.35 * otis::sample_rom(4, timbre, p))
        }
        KeymapId::VocalChoir => {
            0.52 * otis::sample_rom(5, (0.35 + 0.5 * timbre).clamp(0.0, 1.0), p)
        }
        KeymapId::AcousticGuitar => {
            0.46 * (0.65 * bandlimited_saw(p, dt) + 0.35 * bandlimited_square(p, dt, 0.32))
        }
        KeymapId::ElecPickBass => {
            0.48 * (0.55 * bandlimited_saw(p, dt) + 0.45 * bandlimited_square(p, dt, 0.28))
        }
        KeymapId::SlapBass => {
            let pop = sin_turns(3.0 * p + 0.6 * sin_turns(p)) * 0.4;
            0.46 * (bandlimited_saw(p, dt) * 0.7 + pop)
        }
        KeymapId::SynthBrass => 0.48 * bandlimited_saw(p, dt),
        KeymapId::CrystalBell => {
            let mod_idx = 1.35 * (0.3 + 0.7 * rt.envs[0].level);
            0.46 * sin_turns(p + mod_idx * sin_turns(3.5 * p) * (1.0 - dt * 3.0).max(0.0))
        }
        KeymapId::OtisTranswaveBright => {
            let tbl = ((spec.keymap.timbre_shift_st.unsigned_abs() as usize) % 4).min(3);
            0.52 * otis::sample_rom(tbl, (0.25 + 0.65 * rt.envs[0].level).clamp(0.0, 1.0), p)
        }
        KeymapId::OtisTranswaveWarm => {
            let tbl = 4 + ((spec.keymap.timbre_shift_st.unsigned_abs() as usize) % 4).min(3);
            0.52 * otis::sample_rom(tbl, (0.25 + 0.65 * rt.envs[0].level).clamp(0.0, 1.0), p)
        }
        KeymapId::Sawtooth => 0.50 * bandlimited_saw(p, dt),
        KeymapId::SquareWave => 0.50 * bandlimited_square(p, dt, 0.5),
        KeymapId::SineWave => 0.50 * sin_turns(p),
        KeymapId::TriangleWave => 0.50 * tri_turns(p),
        KeymapId::SuperSaw => {
            rt.detune_phase = wrap_unit(rt.detune_phase + dt * 1.006);
            0.32
                * (bandlimited_saw(p, dt)
                    + bandlimited_saw(rt.detune_phase, dt)
                    + sin_turns(p) * 0.4)
        }
        KeymapId::WhiteNoise => 0.50 * next_rng(&mut rt.rng),
        _ => 0.50 * sin_turns(p),
    };
    [sample, sample]
}

fn read_pcm_region(rt:&mut LayerRuntime,pcm:&[i16],advance:f32,mode:PlaybackMode,looping:bool)->f32 {
    if pcm.is_empty()||!advance.is_finite()||advance<=0.0||rt.pcm_finished{return 0.0;}
    let len=pcm.len() as f32;
    let last=len-1.0;
    if !rt.pcm_started{
        rt.pcm_started=true;
        rt.pcm_pos=if mode==PlaybackMode::Reverse{last}else{0.0};
        rt.sample_dir=if mode==PlaybackMode::Reverse{-1}else{1};
    }
    if !(0.0..len).contains(&rt.pcm_pos){rt.pcm_finished=true;return 0.0;}
    let index=rt.pcm_pos as usize;
    let fraction=rt.pcm_pos-index as f32;
    let a=f32::from(pcm[index]);
    let b=if index+1<pcm.len(){f32::from(pcm[index+1])}
        else if looping&&mode!=PlaybackMode::BiDirectional{f32::from(pcm[0])}
        else if looping{a}else{0.0};
    let sample=(a+(b-a)*fraction)*(1.0/32768.0);
    if looping && mode==PlaybackMode::BiDirectional {
        if last==0.0 {rt.pcm_pos=0.0;}
        else{
            let period=2.0*last;
            let along=if rt.sample_dir<0{period-rt.pcm_pos}else{rt.pcm_pos};
            let next=along+advance;
            rt.loop_reached|=next>=last;
            let phase=next%period;
            if phase>=last{rt.pcm_pos=period-phase;rt.sample_dir=-1;}
            else{rt.pcm_pos=phase;rt.sample_dir=1;}
        }
    }else{
        let next=rt.pcm_pos+advance*rt.sample_dir as f32;
        if next<0.0||next>=len{
            if looping{
                let rem=next%len;
                rt.pcm_pos=if rem<0.0{rem+len}else{rem};
                rt.loop_reached=true;
            }else{rt.pcm_finished=true;}
        }else{rt.pcm_pos=next;}
    }
    sample
}

// ============================================================================
// K2000 Nonlinear Shaper, DSP Function Evaluators & All 31 Algorithms
// ============================================================================

/// Kurzweil `SHAPER` transfer curve (`k2000_guide.pdf` p. 16-48).
#[inline]
pub fn kurzweil_shaper(input: f32, amt: f32) -> f32 {
    let a = abs_f32(amt).clamp(0.01, 6.0);
    let scaled = input * 4.0 * a;
    if a > 1.0 && abs_f32(input * a) > 1.0 {
        0.0
    } else {
        sin_turns(0.5 * scaled)
    }
}

#[allow(clippy::too_many_arguments)]
fn step_3slot_block(
    func: DspFunc,
    spec: &K2000Layer,
    rt: &mut LayerRuntime,
    global: &K2000GlobalState,
    ctl: K2000Controllers,
    bus_word: Option<u8>,
    globals_on: bool,
    chan_notes: u8,
    input: f32,
    key_from_c4: f32,
    pb_rate: f32,
    sr: f32,
    lock_cut_cents: f32,
    lock_res_db: f32,
) -> f32 {
    let x = input * spec.pad_gain(0);
    match func {
        DspFunc::None => x,
        DspFunc::FourPoleLowpassSep => {
            let f1 = eval_freq_hz(
                &spec.pages[1], rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on,
                chan_notes, lock_cut_cents,
            );
            let res_db = eval_db_page(
                &spec.pages[2], rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on,
                chan_notes, false, lock_res_db,
            );
            let sep_cents = spec.pages[3].coarse as f32
                + eval_src1_src2(
                    &spec.pages[3], rt, global, ctl, bus_word, pb_rate, globals_on, chan_notes,
                    100.0,
                );
            let f2 = (f1 * cents_to_ratio(sep_cents)).clamp(16.0, 20_000.0);
            let g1 = tan_pi_fc(f1 / sr);
            let g2 = tan_pi_fc(f2 / sr);
            let k1 = (2.0 / db_to_linear(res_db.clamp(-6.0, 28.0))).clamp(0.08, 2.0);
            let (lp1, _, _, _) = rt.svf[0].step_tpt(x, g1, k1);
            let (lp2, _, _, _) = rt.svf[1].step_tpt(lp1, g2, 1.15);
            lp2
        }
        DspFunc::FourPoleHighpassSep => {
            let f1 = eval_freq_hz(
                &spec.pages[1], rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on,
                chan_notes, lock_cut_cents,
            );
            let res_db = eval_db_page(
                &spec.pages[2], rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on,
                chan_notes, false, lock_res_db,
            );
            let sep_cents = spec.pages[3].coarse as f32
                + eval_src1_src2(
                    &spec.pages[3], rt, global, ctl, bus_word, pb_rate, globals_on, chan_notes,
                    100.0,
                );
            let f2 = (f1 * cents_to_ratio(sep_cents)).clamp(16.0, 20_000.0);
            let g1 = tan_pi_fc(f1 / sr);
            let g2 = tan_pi_fc(f2 / sr);
            let k1 = (1.6 / db_to_linear(res_db.clamp(-6.0, 26.0))).clamp(0.08, 1.8);
            let (_, _, hp1, _) = rt.svf[0].step_tpt(x, g1, k1);
            let (_, _, hp2, _) = rt.svf[1].step_tpt(hp1, g2, 1.1);
            hp2
        }
        DspFunc::TwinPeaksBandpass | DspFunc::DoubleNotchSep => {
            let fc = eval_freq_hz(
                &spec.pages[1], rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on,
                chan_notes, lock_cut_cents,
            );
            let wid_oct = (eval_milli_page(
                &spec.pages[2], rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on,
                chan_notes, 0.0,
            ) * 10.0)
                .clamp(0.08, 4.0);
            let sep_cents = spec.pages[3].coarse as f32
                + eval_src1_src2(
                    &spec.pages[3], rt, global, ctl, bus_word, pb_rate, globals_on, chan_notes,
                    100.0,
                );
            let half_sep = 0.5 * abs_f32(sep_cents);
            let f_lo = (fc * cents_to_ratio(-half_sep)).clamp(20.0, 19_500.0);
            let f_hi = (fc * cents_to_ratio(half_sep)).clamp(20.0, 19_500.0);
            let k = wid_oct.clamp(0.12, 2.0);
            let g_lo = tan_pi_fc(f_lo / sr);
            let g_hi = tan_pi_fc(f_hi / sr);
            if func == DspFunc::TwinPeaksBandpass {
                let (_, bp1, _, _) = rt.svf[0].step_tpt(x, g_lo, k);
                let (_, bp2, _, _) = rt.svf[1].step_tpt(x, g_hi, k);
                0.75 * (bp1 + bp2)
            } else {
                let (_, _, _, n1) = rt.svf[0].step_tpt(x, g_lo, k);
                let (_, _, _, n2) = rt.svf[1].step_tpt(n1, g_hi, k);
                n2
            }
        }
        DspFunc::HiFreqStimulator => {
            let fc = eval_freq_hz(
                &spec.pages[1], rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on,
                chan_notes, lock_cut_cents,
            );
            let drv_db = eval_db_page(
                &spec.pages[2], rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on,
                chan_notes, false, 0.0,
            );
            let wet_db = eval_db_page(
                &spec.pages[3], rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on,
                chan_notes, false, 0.0,
            );
            let g = tan_pi_fc(fc / sr);
            let (_, _, hp1, _) = rt.svf[0].step_tpt(x, g, 1.414);
            let excited = fast_tanh_local(hp1 * db_to_linear(drv_db + 6.0));
            let (_, _, hp2, _) = rt.svf[1].step_tpt(excited, g, 1.414);
            x + hp2 * db_to_linear(wet_db) * 0.55
        }
        DspFunc::ParametricEq => {
            let fc = eval_freq_hz(
                &spec.pages[1], rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on,
                chan_notes, lock_cut_cents,
            );
            let wid_oct = (eval_milli_page(
                &spec.pages[2], rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on,
                chan_notes, 0.0,
            ) * 10.0)
                .clamp(0.1, 4.0);
            let gain_db = eval_db_page(
                &spec.pages[3], rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on,
                chan_notes, false, 0.0,
            );
            let g = tan_pi_fc(fc / sr);
            let k = wid_oct.clamp(0.15, 2.2);
            let (_, bp, _, _) = rt.svf[0].step_tpt(x, g, k);
            x + bp * k * (db_to_linear(gain_db) - 1.0)
        }
        DspFunc::SteepResonantBass => {
            let fc = eval_freq_hz(
                &spec.pages[1], rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on,
                chan_notes, lock_cut_cents,
            );
            let res_db = eval_db_page(
                &spec.pages[2], rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on,
                chan_notes, false, lock_res_db,
            );
            let bass_db = eval_db_page(
                &spec.pages[3], rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on,
                chan_notes, false, 0.0,
            );
            let g = tan_pi_fc(fc / sr);
            let k = (2.0 / db_to_linear(res_db.clamp(-6.0, 24.0))).clamp(0.12, 2.0);
            let (lp, _, hp, _) = rt.svf[0].step_tpt(x, g, k);
            hp + lp * db_to_linear(bass_db)
        }
        _ => x,
    }
}

#[allow(clippy::too_many_arguments)]
fn step_2slot_block(
    func: DspFunc,
    first_page: usize,
    svf_idx: usize,
    spec: &K2000Layer,
    rt: &mut LayerRuntime,
    global: &K2000GlobalState,
    ctl: K2000Controllers,
    bus_word: Option<u8>,
    globals_on: bool,
    chan_notes: u8,
    in_u: f32,
    in_l: f32,
    key_from_c4: f32,
    pb_rate: f32,
    sr: f32,
    lock_warp: f32,
    lock_cut_cents: f32,
    lock_res_db: f32,
) -> f32 {
    let p_a = &spec.pages[first_page];
    let p_b = &spec.pages[first_page + 1];
    let x = in_u * spec.pad_gain(first_page - 1);
    match func {
        DspFunc::None => x,
        DspFunc::TwoPoleLowpass => {
            let fc = eval_freq_hz(
                p_a, rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on, chan_notes,
                lock_cut_cents,
            );
            let res_db = eval_db_page(
                p_b, rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on, chan_notes,
                false, lock_res_db,
            );
            let g = tan_pi_fc(fc / sr);
            let k = (2.0 / db_to_linear(res_db.clamp(-6.0, 28.0))).clamp(0.08, 2.0);
            rt.svf[svf_idx].step_tpt(x, g, k).0
        }
        DspFunc::BandpassFilt => {
            let fc = eval_freq_hz(
                p_a, rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on, chan_notes,
                lock_cut_cents,
            );
            let wid = (eval_milli_page(
                p_b, rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on, chan_notes, 0.0,
            ) * 10.0)
                .clamp(0.1, 4.0);
            let g = tan_pi_fc(fc / sr);
            rt.svf[svf_idx].step_tpt(x, g, wid.clamp(0.15, 2.2)).1
        }
        DspFunc::NotchFilter => {
            let fc = eval_freq_hz(
                p_a, rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on, chan_notes,
                lock_cut_cents,
            );
            let wid = (eval_milli_page(
                p_b, rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on, chan_notes, 0.0,
            ) * 10.0)
                .clamp(0.1, 4.0);
            let g = tan_pi_fc(fc / sr);
            rt.svf[svf_idx].step_tpt(x, g, wid.clamp(0.15, 2.2)).3
        }
        DspFunc::TwoPoleAllpass => {
            let fc = eval_freq_hz(
                p_a, rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on, chan_notes,
                lock_cut_cents,
            );
            let wid = (eval_milli_page(
                p_b, rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on, chan_notes, 0.0,
            ) * 10.0)
                .clamp(0.05, 4.0);
            let g = tan_pi_fc(fc / sr);
            let k = wid.clamp(0.12, 2.0);
            let (lp, bp, hp, _) = rt.svf[svf_idx].step_tpt(x, g, k);
            lp + hp - k * bp
        }
        DspFunc::ParaBass => {
            let fc = eval_freq_hz(
                p_a, rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on, chan_notes, 0.0,
            );
            let boost_db = eval_db_page(
                p_b, rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on, chan_notes,
                false, 0.0,
            );
            let g = tan_pi_fc(fc / sr);
            let (lp, _, hp, _) = rt.svf[svf_idx].step_tpt(x, g, 1.414);
            hp + lp * db_to_linear(boost_db)
        }
        DspFunc::ParaTreble => {
            let fc = eval_freq_hz(
                p_a, rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on, chan_notes, 0.0,
            );
            let boost_db = eval_db_page(
                p_b, rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on, chan_notes,
                false, 0.0,
            );
            let g = tan_pi_fc(fc / sr);
            let (lp, _, hp, _) = rt.svf[svf_idx].step_tpt(x, g, 1.414);
            lp + hp * db_to_linear(boost_db)
        }
        DspFunc::ParaMid => {
            let fc = eval_freq_hz(
                p_a, rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on, chan_notes, 0.0,
            );
            let boost_db = eval_db_page(
                p_b, rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on, chan_notes,
                false, 0.0,
            );
            let g = tan_pi_fc(fc / sr);
            let (_, bp, _, _) = rt.svf[svf_idx].step_tpt(x, g, 1.0);
            x + bp * (db_to_linear(boost_db) - 1.0)
        }
        DspFunc::TwoParamShaper => {
            let evn = eval_milli_page(
                p_a, rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on, chan_notes,
                lock_warp,
            );
            let odd = eval_milli_page(
                p_b, rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on, chan_notes, 0.0,
            );
            let even_term = cos_turns(x * 2.0 * abs_f32(evn).clamp(0.02, 4.0)) - 1.0;
            let odd_term = kurzweil_shaper(x, abs_f32(odd).clamp(0.05, 4.0));
            wrap_bipolar(0.45 * even_term * evn.clamp(-2.0, 2.0) + odd_term)
        }
        DspFunc::ShapeModOsc | DspFunc::PlusShapeModOsc | DspFunc::MulShapeModOsc => {
            let osc_hz = eval_freq_hz(
                p_a, rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on, chan_notes, 0.0,
            );
            let amt = eval_milli_page(
                p_b, rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on, chan_notes,
                250.0 + lock_warp,
            )
            .clamp(0.05, 2.5);
            rt.osc_phase[1] = wrap_unit(rt.osc_phase[1] + osc_hz / sr);
            let osc = sin_turns(rt.osc_phase[1]);
            let combined = match func {
                DspFunc::PlusShapeModOsc => wrap_bipolar((x + in_l) + 0.5 * osc * (x + in_l)),
                DspFunc::MulShapeModOsc => wrap_bipolar(2.5 * x * in_l + 0.5 * osc),
                _ => wrap_bipolar(x + 0.5 * osc * (1.0 + 2.0 * x)),
            };
            kurzweil_shaper(combined, amt)
        }
        DspFunc::AmpModOsc => {
            let osc_hz = eval_freq_hz(
                p_a, rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on, chan_notes, 0.0,
            );
            let drv_db = eval_db_page(
                p_b, rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on, chan_notes,
                false, 0.0,
            );
            rt.osc_phase[1] = wrap_unit(rt.osc_phase[1] + osc_hz / sr);
            let osc = sin_turns(rt.osc_phase[1]);
            x + x * osc * db_to_linear(drv_db)
        }
        _ => x,
    }
}

#[allow(clippy::too_many_arguments)]
fn step_1slot_block(
    func: DspFunc,
    slot_idx: usize,
    spec: &K2000Layer,
    rt: &mut LayerRuntime,
    global: &K2000GlobalState,
    ctl: K2000Controllers,
    bus_word: Option<u8>,
    globals_on: bool,
    chan_notes: u8,
    input: f32,
    key_from_c4: f32,
    pb_rate: f32,
    amp_env: f32,
    sr: f32,
    lock_warp: f32,
    lock_cut_cents: f32,
) -> f32 {
    let page = &spec.pages[slot_idx + 1];
    let x = input * spec.pad_gain(slot_idx);
    match func {
        DspFunc::None => x,
        DspFunc::Lopass => {
            let fc = eval_freq_hz(
                page, rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on, chan_notes,
                lock_cut_cents,
            );
            let g = (TAU * fc / sr).clamp(0.0005, 0.98);
            let alpha = g / (1.0 + g);
            let y = rt.one_pole[slot_idx] + alpha * (x - rt.one_pole[slot_idx]);
            rt.one_pole[slot_idx] = flush_denormal(y);
            y
        }
        DspFunc::Hipass => {
            let fc = eval_freq_hz(
                page, rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on, chan_notes,
                lock_cut_cents,
            );
            let g = (TAU * fc / sr).clamp(0.0005, 0.98);
            let alpha = g / (1.0 + g);
            let lp = rt.one_pole[slot_idx] + alpha * (x - rt.one_pole[slot_idx]);
            rt.one_pole[slot_idx] = flush_denormal(lp);
            x - lp
        }
        DspFunc::Alpass => {
            let fc = eval_freq_hz(
                page, rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on, chan_notes,
                lock_cut_cents,
            );
            let t = tan_pi_fc(fc / sr);
            let a = (t - 1.0) / (t + 1.0);
            let y = a * x + rt.one_pole[slot_idx];
            rt.one_pole[slot_idx] = flush_denormal(x - a * y);
            y
        }
        DspFunc::LpClip => {
            // K2000 LPCLIP: multiply by four, clip, then lowpass.
            let clipped = (4.0*x).clamp(-1.0,1.0);
            let fc = eval_freq_hz(
                page, rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on, chan_notes,
                lock_cut_cents,
            );
            let g = (TAU * fc / sr).clamp(0.0005, 0.98);
            let alpha = g / (1.0 + g);
            let y = rt.one_pole[slot_idx] + alpha * (clipped - rt.one_pole[slot_idx]);
            rt.one_pole[slot_idx] = flush_denormal(y);
            y
        }
        DspFunc::Lp2Res | DspFunc::Lopas2 | DspFunc::Hipas2 | DspFunc::Band2 | DspFunc::Notch2
        | DspFunc::LpGate => {
            let env_cents = if func == DspFunc::LpGate {
                (amp_env - 1.0) * 6000.0
            } else {
                0.0
            };
            let fc = eval_freq_hz(
                page,
                rt,
                global,
                ctl,
                bus_word,
                key_from_c4,
                pb_rate,
                globals_on,
                chan_notes,
                lock_cut_cents + env_cents,
            );
            let g = tan_pi_fc(fc / sr);
            let k = match func {
                DspFunc::Lp2Res => 0.50,
                DspFunc::Band2 | DspFunc::Notch2 => 1.15,
                _ => 1.35,
            };
            let svf_slot = slot_idx;
            let (lp, bp, hp, notch) = rt.svf[svf_slot].step_tpt(x, g, k);
            match func {
                DspFunc::Hipas2 => hp,
                DspFunc::Band2 => bp,
                DspFunc::Notch2 => notch,
                _ => lp,
            }
        }
        DspFunc::Shaper => {
            let amt = eval_milli_page(
                page, rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on, chan_notes,
                lock_warp,
            );
            kurzweil_shaper(x, amt.max(0.05))
        }
        DspFunc::Shape2 => {
            let amt = eval_milli_page(
                page, rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on, chan_notes,
                lock_warp,
            )
            .max(0.05);
            let s1 = kurzweil_shaper(x, amt);
            kurzweil_shaper(s1, amt * 0.65)
        }
        DspFunc::Dist => {
            let drv_db = eval_db_page(
                page, rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on, chan_notes,
                false, lock_warp * 0.25,
            );
            fast_tanh_local(x * db_to_linear(drv_db + 6.0))
        }
        DspFunc::Wrap => {
            let gain_db = eval_db_page(
                page, rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on, chan_notes,
                false, lock_warp * 0.2,
            );
            let scaled = x * db_to_linear(gain_db) * 30.0 * 0.1;
            wrap_bipolar(scaled)
        }
        DspFunc::Pwm => {
            let pct = eval_milli_page(
                page, rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on, chan_notes, 0.0,
            )
            .clamp(0.0, 1.0);
            let dc_offset = 1.0 - 2.0 * pct;
            (x + dc_offset).clamp(-1.5, 1.5)
        }
        DspFunc::Gain => {
            let db = eval_db_page(
                page, rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on, chan_notes,
                false, 0.0,
            );
            (x * db_to_linear(db)).clamp(-2.0, 2.0)
        }
        DspFunc::Sine | DspFunc::Saw | DspFunc::Square | DspFunc::LfSin | DspFunc::LfSaw
        | DspFunc::LfSqr | DspFunc::SinePlus | DspFunc::SawPlus | DspFunc::SwShp
        | DspFunc::SwDst => {
            let is_lf = matches!(func, DspFunc::LfSin | DspFunc::LfSaw | DspFunc::LfSqr);
            let osc_hz = if is_lf {
                (page.coarse.max(1) as f32 * 0.1).clamp(0.1, 400.0)
            } else {
                eval_freq_hz(
                    page, rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on, chan_notes,
                    0.0,
                )
            };
            let dt = (osc_hz / sr).clamp(0.0, 0.48);
            rt.osc_phase[slot_idx] = wrap_unit(rt.osc_phase[slot_idx] + dt);
            let ph = rt.osc_phase[slot_idx];
            match func {
                DspFunc::Sine | DspFunc::LfSin => sin_turns(ph),
                DspFunc::Saw | DspFunc::LfSaw => bandlimited_saw(ph, dt),
                DspFunc::Square | DspFunc::LfSqr => bandlimited_square(ph, dt, 0.5),
                DspFunc::SinePlus => 0.5 * x + 0.5 * sin_turns(ph),
                DspFunc::SawPlus => 0.5 * x + 0.5 * bandlimited_saw(ph, dt),
                DspFunc::SwShp => {
                    let clipped = (x * 1.6).clamp(-1.0, 1.0);
                    let wrapped = wrap_bipolar(clipped + bandlimited_saw(ph, dt));
                    kurzweil_shaper(wrapped, 0.25)
                }
                DspFunc::SwDst => {
                    let wrapped=wrap_bipolar(x+bandlimited_saw(ph,dt));
                    wrapped*wrapped-0.375
                },
                _ => x,
            }
        }
        DspFunc::NoisePlus => 0.5 * x + 0.5 * next_rng(&mut rt.rng),
        _ => x,
    }
}

#[allow(clippy::too_many_arguments)]
fn step_mixer_f2(
    func: DspFunc,
    spec: &K2000Layer,
    rt: &LayerRuntime,
    global: &K2000GlobalState,
    ctl: K2000Controllers,
    bus_word: Option<u8>,
    globals_on: bool,
    chan_notes: u8,
    upper: f32,
    lower: f32,
    key_from_c4: f32,
    pb_rate: f32,
) -> (f32, f32) {
    let page = &spec.pages[2];
    let l_padded = lower * spec.pad_gain(1);
    match func {
        DspFunc::PlusGain => {
            let g = db_to_linear(eval_db_page(
                page, rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on, chan_notes,
                false, 0.0,
            ));
            let s = (0.5 * (upper + l_padded) * g * 2.0).clamp(-1.5, 1.5);
            (s, l_padded)
        }
        DspFunc::MulGain => {
            let g = db_to_linear(eval_db_page(
                page, rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on, chan_notes,
                false, 0.0,
            ));
            let s = (upper * l_padded * g).clamp(-1.5, 1.5);
            (s, l_padded)
        }
        DspFunc::XFade => {
            let pos = eval_milli_page(
                page, rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on, chan_notes, 0.0,
            )
            .clamp(-1.0, 1.0);
            let u_w = 0.5 * (1.0 + pos);
            let l_w = 0.5 * (1.0 - pos);
            let s = u_w * upper + l_w * l_padded;
            (s, l_padded)
        }
        DspFunc::AmpMod => {
            let g = db_to_linear(eval_db_page(
                page, rt, global, ctl, bus_word, key_from_c4, pb_rate, globals_on, chan_notes,
                false, 0.0,
            ));
            let prod = (upper * l_padded * g).clamp(-1.5, 1.5);
            (prod, upper - prod * 0.5)
        }
        _ => (upper, l_padded),
    }
}

#[allow(clippy::too_many_arguments)]
fn step_final_f4_mono(
    func: DspFunc,
    spec: &K2000Layer,
    rt: &LayerRuntime,
    global: &K2000GlobalState,
    ctl: K2000Controllers,
    bus_word: Option<u8>,
    globals_on: bool,
    chan_notes: u8,
    upper: f32,
    lower: f32,
    key_from_c4: f32,
    pb_rate: f32,
    amp_env: f32,
) -> f32 {
    let f4_db = eval_db_page(
        &spec.pages[4],
        rt,
        global,
        ctl,
        bus_word,
        key_from_c4,
        pb_rate,
        globals_on,
        chan_notes,
        true,
        0.0,
    );
    let gain = db_to_linear(f4_db) * amp_env;
    final_mixer(func,upper,lower,spec.pad_gain(3))*gain
}

// Mixer pad applies to the lower input. Ordinary AMP pads its single input.
fn final_mixer(func:DspFunc,upper:f32,lower:f32,pad:f32)->f32 {
    let lower=lower*pad;
    match func {
        DspFunc::PlusAmp=>upper+lower,
        DspFunc::MulAmp=>upper*lower,
        DspFunc::ShaperAmp=>kurzweil_shaper(upper+lower,0.25),
        DspFunc::Amp=>upper*pad,
        _=>0.0,
    }
}

#[allow(clippy::too_many_arguments)]
fn step_final_split_f3_f4(
    spec: &K2000Layer,
    rt: &LayerRuntime,
    global: &K2000GlobalState,
    ctl: K2000Controllers,
    bus_word: Option<u8>,
    globals_on: bool,
    chan_notes: u8,
    upper: f32,
    lower: f32,
    key_from_c4: f32,
    pb_rate: f32,
    amp_env: f32,
) -> (f32, f32) {
    if spec.blocks[2] == DspFunc::AmpUAmpL {
        let l_db = eval_db_page(
            &spec.pages[3],
            rt,
            global,
            ctl,
            bus_word,
            key_from_c4,
            pb_rate,
            globals_on,
            chan_notes,
            true,
            0.0,
        );
        let u_db = eval_db_page(
            &spec.pages[4],
            rt,
            global,
            ctl,
            bus_word,
            key_from_c4,
            pb_rate,
            globals_on,
            chan_notes,
            true,
            0.0,
        );
        let u_out = upper * db_to_linear(u_db) * spec.pad_gain(3) * amp_env;
        let l_out = lower * db_to_linear(l_db) * spec.pad_gain(2) * amp_env;
        (u_out, l_out)
    } else {
        let pos = eval_milli_page(
            &spec.pages[3],
            rt,
            global,
            ctl,
            bus_word,
            key_from_c4,
            pb_rate,
            globals_on,
            chan_notes,
            0.0,
        )
        .clamp(-1.0, 1.0);
        let f4_db = eval_db_page(
            &spec.pages[4],
            rt,
            global,
            ctl,
            bus_word,
            key_from_c4,
            pb_rate,
            globals_on,
            chan_notes,
            true,
            0.0,
        );
        // BAL AMP has its pad on F3, not on the F4 amplitude page.
        let master = db_to_linear(f4_db) * amp_env;
        let u_bal = (1.0 + pos).clamp(0.0, 1.0);
        let l_bal = (1.0 - pos).clamp(0.0, 1.0);
        (upper * u_bal * master, lower * spec.pad_gain(2) * l_bal * master)
    }
}

#[allow(clippy::too_many_arguments)]
fn step_panner_f3_f4(
    spec: &K2000Layer,
    rt: &LayerRuntime,
    global: &K2000GlobalState,
    ctl: K2000Controllers,
    bus_word: Option<u8>,
    globals_on: bool,
    chan_notes: u8,
    signal: f32,
    key_from_c4: f32,
    pb_rate: f32,
    amp_env: f32,
) -> (f32, f32) {
    let pos = eval_milli_page(
        &spec.pages[3],
        rt,
        global,
        ctl,
        bus_word,
        key_from_c4,
        pb_rate,
        globals_on,
        chan_notes,
        0.0,
    )
    .clamp(-1.0, 1.0);
    let f4_db = eval_db_page(
        &spec.pages[4],
        rt,
        global,
        ctl,
        bus_word,
        key_from_c4,
        pb_rate,
        globals_on,
        chan_notes,
        true,
        0.0,
    );
    let gain = db_to_linear(f4_db) * spec.pad_gain(2) * spec.pad_gain(3) * amp_env;
    let [l_w, u_w] = constant_power_pan(pos);
    (signal * gain * u_w, signal * gain * l_w)
}

#[allow(clippy::too_many_arguments)]
fn step_hard_sync_pair(
    spec: &K2000Layer,
    rt: &mut LayerRuntime,
    global: &K2000GlobalState,
    ctl: K2000Controllers,
    bus_word: Option<u8>,
    globals_on: bool,
    chan_notes: u8,
    key_from_c4: f32,
    pb_rate: f32,
    sr: f32,
) -> (f32, f32) {
    let m_hz = eval_freq_hz(
        &spec.pages[1],
        rt,
        global,
        ctl,
        bus_word,
        key_from_c4,
        pb_rate,
        globals_on,
        chan_notes,
        0.0,
    );
    let s_hz = eval_freq_hz(
        &spec.pages[2],
        rt,
        global,
        ctl,
        bus_word,
        key_from_c4,
        pb_rate,
        globals_on,
        chan_notes,
        0.0,
    );
    let dt_m = (m_hz / sr).clamp(0.000_05, 0.48);
    let dt_s = (s_hz / sr).clamp(0.000_05, 0.48);

    let next_m = rt.osc_phase[0] + dt_m;
    let wrapped = next_m >= 1.0;
    rt.osc_phase[0] = wrap_unit(next_m);

    if wrapped {
        let overshoot = (next_m - 1.0) / dt_m;
        rt.osc_phase[1] = wrap_unit(overshoot * dt_s);
    } else {
        rt.osc_phase[1] = wrap_unit(rt.osc_phase[1] + dt_s);
    }

    let master_saw = 0.55 * bandlimited_saw(rt.osc_phase[0], dt_m);
    let slave_saw = 0.55 * bandlimited_saw(rt.osc_phase[1], dt_s);
    (slave_saw, master_saw)
}

#[allow(clippy::too_many_arguments)]
fn step_vast_algorithm(
    spec: &K2000Layer,
    rt: &mut LayerRuntime,
    global: &K2000GlobalState,
    ctl: K2000Controllers,
    bus_word: Option<u8>,
    globals_on: bool,
    chan_notes: u8,
    src: f32,
    key_from_c4: f32,
    pb_rate: f32,
    amp_env: f32,
    sr: f32,
    lock_warp: f32,
    lock_cut_cents: f32,
    lock_res_db: f32,
) -> (f32, f32, bool) {
    let alg=spec.algorithm;
    let b=spec.blocks;
    if layout::validate(alg,b).is_err(){return (0.0,0.0,false);}

    match alg {
        1 => {
            let y = step_3slot_block(
                b[0], spec, rt, global, ctl, bus_word, globals_on, chan_notes, src, key_from_c4,
                pb_rate, sr, lock_cut_cents, lock_res_db,
            );
            let out = step_final_f4_mono(
                b[3], spec, rt, global, ctl, bus_word, globals_on, chan_notes, y, 0.0,
                key_from_c4, pb_rate, amp_env,
            );
            (out, out, false)
        }
        2 => {
            let y = step_2slot_block(
                b[0], 1, 0, spec, rt, global, ctl, bus_word, globals_on, chan_notes, src, src,
                key_from_c4, pb_rate, sr, lock_warp, lock_cut_cents, lock_res_db,
            );
            let (u, l) = step_panner_f3_f4(
                spec, rt, global, ctl, bus_word, globals_on, chan_notes, y, key_from_c4, pb_rate,
                amp_env,
            );
            (u, l, true)
        }
        3 => {
            let u = step_2slot_block(
                b[0], 1, 0, spec, rt, global, ctl, bus_word, globals_on, chan_notes, src, src,
                key_from_c4, pb_rate, sr, lock_warp, lock_cut_cents, lock_res_db,
            );
            let (uo, lo) = step_final_split_f3_f4(
                spec, rt, global, ctl, bus_word, globals_on, chan_notes, u, src, key_from_c4,
                pb_rate, amp_env,
            );
            (uo, lo, true)
        }
        4 | 5 => {
            let y12 = step_2slot_block(
                b[0], 1, 0, spec, rt, global, ctl, bus_word, globals_on, chan_notes, src, src,
                key_from_c4, pb_rate, sr, lock_warp, lock_cut_cents, lock_res_db,
            );
            let y3 = step_1slot_block(
                b[2], 2, spec, rt, global, ctl, bus_word, globals_on, chan_notes, y12, key_from_c4,
                pb_rate, amp_env, sr, lock_warp, lock_cut_cents,
            );
            let out = step_final_f4_mono(
                b[3], spec, rt, global, ctl, bus_word, globals_on, chan_notes, y3, 0.0,
                key_from_c4, pb_rate, amp_env,
            );
            (out, out, false)
        }
        6 => {
            let y12 = step_2slot_block(
                b[0], 1, 0, spec, rt, global, ctl, bus_word, globals_on, chan_notes, src, src,
                key_from_c4, pb_rate, sr, lock_warp, lock_cut_cents, lock_res_db,
            );
            let u = step_1slot_block(
                b[2], 2, spec, rt, global, ctl, bus_word, globals_on, chan_notes, y12, key_from_c4,
                pb_rate, amp_env, sr, lock_warp, lock_cut_cents,
            );
            let out = step_final_f4_mono(
                b[3], spec, rt, global, ctl, bus_word, globals_on, chan_notes, u, src, key_from_c4,
                pb_rate, amp_env,
            );
            (out, out, false)
        }
        7 => {
            let u = step_2slot_block(
                b[0], 1, 0, spec, rt, global, ctl, bus_word, globals_on, chan_notes, src, src,
                key_from_c4, pb_rate, sr, lock_warp, lock_cut_cents, lock_res_db,
            );
            let l = step_1slot_block(
                b[2], 2, spec, rt, global, ctl, bus_word, globals_on, chan_notes, src, key_from_c4,
                pb_rate, amp_env, sr, lock_warp, lock_cut_cents,
            );
            let out = step_final_f4_mono(
                b[3], spec, rt, global, ctl, bus_word, globals_on, chan_notes, u, l, key_from_c4,
                pb_rate, amp_env,
            );
            (out, out, false)
        }
        8 | 9 => {
            let y1 = step_1slot_block(
                b[0], 0, spec, rt, global, ctl, bus_word, globals_on, chan_notes, src, key_from_c4,
                pb_rate, amp_env, sr, lock_warp, lock_cut_cents,
            );
            let y2 = step_1slot_block(
                b[1], 1, spec, rt, global, ctl, bus_word, globals_on, chan_notes, y1, key_from_c4,
                pb_rate, amp_env, sr, lock_warp, lock_cut_cents,
            );
            let y3 = step_1slot_block(
                b[2], 2, spec, rt, global, ctl, bus_word, globals_on, chan_notes, y2, key_from_c4,
                pb_rate, amp_env, sr, lock_warp, lock_cut_cents,
            );
            let out = step_final_f4_mono(
                b[3], spec, rt, global, ctl, bus_word, globals_on, chan_notes, y3, 0.0,
                key_from_c4, pb_rate, amp_env,
            );
            (out, out, false)
        }
        10 => {
            let y1 = step_1slot_block(
                b[0], 0, spec, rt, global, ctl, bus_word, globals_on, chan_notes, src, key_from_c4,
                pb_rate, amp_env, sr, lock_warp, lock_cut_cents,
            );
            let l = step_1slot_block(
                b[1], 1, spec, rt, global, ctl, bus_word, globals_on, chan_notes, src, key_from_c4,
                pb_rate, amp_env, sr, lock_warp, lock_cut_cents,
            );
            let u = step_1slot_block(
                b[2], 2, spec, rt, global, ctl, bus_word, globals_on, chan_notes, y1, key_from_c4,
                pb_rate, amp_env, sr, lock_warp, lock_cut_cents,
            );
            let out = step_final_f4_mono(
                b[3], spec, rt, global, ctl, bus_word, globals_on, chan_notes, u, l, key_from_c4,
                pb_rate, amp_env,
            );
            (out, out, false)
        }
        11 => {
            let y1 = step_1slot_block(
                b[0], 0, spec, rt, global, ctl, bus_word, globals_on, chan_notes, src, key_from_c4,
                pb_rate, amp_env, sr, lock_warp, lock_cut_cents,
            );
            let l = step_1slot_block(
                b[1], 1, spec, rt, global, ctl, bus_word, globals_on, chan_notes, y1, key_from_c4,
                pb_rate, amp_env, sr, lock_warp, lock_cut_cents,
            );
            let u = step_1slot_block(
                b[2], 2, spec, rt, global, ctl, bus_word, globals_on, chan_notes, y1, key_from_c4,
                pb_rate, amp_env, sr, lock_warp, lock_cut_cents,
            );
            let out = step_final_f4_mono(
                b[3], spec, rt, global, ctl, bus_word, globals_on, chan_notes, u, l, key_from_c4,
                pb_rate, amp_env,
            );
            (out, out, false)
        }
        12 => {
            let y1 = step_1slot_block(
                b[0], 0, spec, rt, global, ctl, bus_word, globals_on, chan_notes, src, key_from_c4,
                pb_rate, amp_env, sr, lock_warp, lock_cut_cents,
            );
            let y2 = step_1slot_block(
                b[1], 1, spec, rt, global, ctl, bus_word, globals_on, chan_notes, y1, key_from_c4,
                pb_rate, amp_env, sr, lock_warp, lock_cut_cents,
            );
            let u = step_1slot_block(
                b[2], 2, spec, rt, global, ctl, bus_word, globals_on, chan_notes, y2, key_from_c4,
                pb_rate, amp_env, sr, lock_warp, lock_cut_cents,
            );
            let out = step_final_f4_mono(
                b[3], spec, rt, global, ctl, bus_word, globals_on, chan_notes, u, y1, key_from_c4,
                pb_rate, amp_env,
            );
            (out, out, false)
        }
        13 => {
            let y1 = step_1slot_block(
                b[0], 0, spec, rt, global, ctl, bus_word, globals_on, chan_notes, src, key_from_c4,
                pb_rate, amp_env, sr, lock_warp, lock_cut_cents,
            );
            let y2 = step_1slot_block(
                b[1], 1, spec, rt, global, ctl, bus_word, globals_on, chan_notes, y1, key_from_c4,
                pb_rate, amp_env, sr, lock_warp, lock_cut_cents,
            );
            let (u, l) = step_panner_f3_f4(
                spec, rt, global, ctl, bus_word, globals_on, chan_notes, y2, key_from_c4, pb_rate,
                amp_env,
            );
            (u, l, true)
        }
        14 => {
            let u = step_1slot_block(
                b[0], 0, spec, rt, global, ctl, bus_word, globals_on, chan_notes, src, key_from_c4,
                pb_rate, amp_env, sr, lock_warp, lock_cut_cents,
            );
            let l = step_1slot_block(
                b[1], 1, spec, rt, global, ctl, bus_word, globals_on, chan_notes, src, key_from_c4,
                pb_rate, amp_env, sr, lock_warp, lock_cut_cents,
            );
            let (uo, lo) = step_final_split_f3_f4(
                spec, rt, global, ctl, bus_word, globals_on, chan_notes, u, l, key_from_c4,
                pb_rate, amp_env,
            );
            (uo, lo, true)
        }
        15 => {
            let y1 = step_1slot_block(
                b[0], 0, spec, rt, global, ctl, bus_word, globals_on, chan_notes, src, key_from_c4,
                pb_rate, amp_env, sr, lock_warp, lock_cut_cents,
            );
            let u = step_1slot_block(
                b[1], 1, spec, rt, global, ctl, bus_word, globals_on, chan_notes, y1, key_from_c4,
                pb_rate, amp_env, sr, lock_warp, lock_cut_cents,
            );
            let (uo, lo) = step_final_split_f3_f4(
                spec, rt, global, ctl, bus_word, globals_on, chan_notes, u, y1, key_from_c4,
                pb_rate, amp_env,
            );
            (uo, lo, true)
        }
        16 | 17 | 19 => {
            let y1 = step_1slot_block(
                b[0], 0, spec, rt, global, ctl, bus_word, globals_on, chan_notes, src, key_from_c4,
                pb_rate, amp_env, sr, lock_warp, lock_cut_cents,
            );
            let y23 = step_2slot_block(
                b[1], 2, 1, spec, rt, global, ctl, bus_word, globals_on, chan_notes, y1, y1,
                key_from_c4, pb_rate, sr, lock_warp, lock_cut_cents, lock_res_db,
            );
            let out = step_final_f4_mono(
                b[3], spec, rt, global, ctl, bus_word, globals_on, chan_notes, y23, 0.0,
                key_from_c4, pb_rate, amp_env,
            );
            (out, out, false)
        }
        18 => {
            let u = step_1slot_block(
                b[0], 0, spec, rt, global, ctl, bus_word, globals_on, chan_notes, src, key_from_c4,
                pb_rate, amp_env, sr, lock_warp, lock_cut_cents,
            );
            let y23 = step_2slot_block(
                b[1], 2, 1, spec, rt, global, ctl, bus_word, globals_on, chan_notes, u, src,
                key_from_c4, pb_rate, sr, lock_warp, lock_cut_cents, lock_res_db,
            );
            let out = step_final_f4_mono(
                b[3], spec, rt, global, ctl, bus_word, globals_on, chan_notes, y23, 0.0,
                key_from_c4, pb_rate, amp_env,
            );
            (out, out, false)
        }
        20 | 21 => {
            let u = step_1slot_block(
                b[0], 0, spec, rt, global, ctl, bus_word, globals_on, chan_notes, src, key_from_c4,
                pb_rate, amp_env, sr, lock_warp, lock_cut_cents,
            );
            let (m, _) = step_mixer_f2(
                b[1], spec, rt, global, ctl, bus_word, globals_on, chan_notes, u, src, key_from_c4,
                pb_rate,
            );
            let y3 = step_1slot_block(
                b[2], 2, spec, rt, global, ctl, bus_word, globals_on, chan_notes, m, key_from_c4,
                pb_rate, amp_env, sr, lock_warp, lock_cut_cents,
            );
            let out = step_final_f4_mono(
                b[3], spec, rt, global, ctl, bus_word, globals_on, chan_notes, y3, 0.0,
                key_from_c4, pb_rate, amp_env,
            );
            (out, out, false)
        }
        22 => {
            let u = step_1slot_block(
                b[0], 0, spec, rt, global, ctl, bus_word, globals_on, chan_notes, src, key_from_c4,
                pb_rate, amp_env, sr, lock_warp, lock_cut_cents,
            );
            let (m, _) = step_mixer_f2(
                b[1], spec, rt, global, ctl, bus_word, globals_on, chan_notes, u, src, key_from_c4,
                pb_rate,
            );
            let l2 = step_1slot_block(
                b[2], 2, spec, rt, global, ctl, bus_word, globals_on, chan_notes, m, key_from_c4,
                pb_rate, amp_env, sr, lock_warp, lock_cut_cents,
            );
            let out = step_final_f4_mono(
                b[3], spec, rt, global, ctl, bus_word, globals_on, chan_notes, m, l2, key_from_c4,
                pb_rate, amp_env,
            );
            (out, out, false)
        }
        23 => {
            let u = step_1slot_block(
                b[0], 0, spec, rt, global, ctl, bus_word, globals_on, chan_notes, src, key_from_c4,
                pb_rate, amp_env, sr, lock_warp, lock_cut_cents,
            );
            let (m, _) = step_mixer_f2(
                b[1], spec, rt, global, ctl, bus_word, globals_on, chan_notes, u, src, key_from_c4,
                pb_rate,
            );
            let u2 = step_1slot_block(
                b[2], 2, spec, rt, global, ctl, bus_word, globals_on, chan_notes, m, key_from_c4,
                pb_rate, amp_env, sr, lock_warp, lock_cut_cents,
            );
            let out = step_final_f4_mono(
                b[3], spec, rt, global, ctl, bus_word, globals_on, chan_notes, u2, m, key_from_c4,
                pb_rate, amp_env,
            );
            (out, out, false)
        }
        24 => {
            let u = step_1slot_block(
                b[0], 0, spec, rt, global, ctl, bus_word, globals_on, chan_notes, src, key_from_c4,
                pb_rate, amp_env, sr, lock_warp, lock_cut_cents,
            );
            let (m, _) = step_mixer_f2(
                b[1], spec, rt, global, ctl, bus_word, globals_on, chan_notes, u, src, key_from_c4,
                pb_rate,
            );
            let (uo, lo) = step_panner_f3_f4(
                spec, rt, global, ctl, bus_word, globals_on, chan_notes, m, key_from_c4, pb_rate,
                amp_env,
            );
            (uo, lo, true)
        }
        25 => {
            let u = step_1slot_block(
                b[0], 0, spec, rt, global, ctl, bus_word, globals_on, chan_notes, src, key_from_c4,
                pb_rate, amp_env, sr, lock_warp, lock_cut_cents,
            );
            let (u2, l2) = step_mixer_f2(
                b[1], spec, rt, global, ctl, bus_word, globals_on, chan_notes, u, src, key_from_c4,
                pb_rate,
            );
            let (uo, lo) = step_final_split_f3_f4(
                spec, rt, global, ctl, bus_word, globals_on, chan_notes, u2, l2, key_from_c4,
                pb_rate, amp_env,
            );
            (uo, lo, true)
        }
        26 => {
            let (slave, _master) = step_hard_sync_pair(
                spec, rt, global, ctl, bus_word, globals_on, chan_notes, key_from_c4, pb_rate, sr,
            );
            let (uo, lo) = step_panner_f3_f4(
                spec, rt, global, ctl, bus_word, globals_on, chan_notes, slave, key_from_c4,
                pb_rate, amp_env,
            );
            (uo, lo, true)
        }
        27 | 28 => {
            let (slave, _master) = step_hard_sync_pair(
                spec, rt, global, ctl, bus_word, globals_on, chan_notes, key_from_c4, pb_rate, sr,
            );
            let y3 = step_1slot_block(
                b[2], 2, spec, rt, global, ctl, bus_word, globals_on, chan_notes, slave,
                key_from_c4, pb_rate, amp_env, sr, lock_warp, lock_cut_cents,
            );
            let out = step_final_f4_mono(
                b[3], spec, rt, global, ctl, bus_word, globals_on, chan_notes, y3, 0.0,
                key_from_c4, pb_rate, amp_env,
            );
            (out, out, false)
        }
        29 => {
            let (slave, master) = step_hard_sync_pair(
                spec, rt, global, ctl, bus_word, globals_on, chan_notes, key_from_c4, pb_rate, sr,
            );
            let l = step_1slot_block(
                b[2], 2, spec, rt, global, ctl, bus_word, globals_on, chan_notes, master,
                key_from_c4, pb_rate, amp_env, sr, lock_warp, lock_cut_cents,
            );
            let out = step_final_f4_mono(
                b[3], spec, rt, global, ctl, bus_word, globals_on, chan_notes, slave, l,
                key_from_c4, pb_rate, amp_env,
            );
            (out, out, false)
        }
        30 => {
            let (slave, master) = step_hard_sync_pair(
                spec, rt, global, ctl, bus_word, globals_on, chan_notes, key_from_c4, pb_rate, sr,
            );
            let u = step_1slot_block(
                b[2], 2, spec, rt, global, ctl, bus_word, globals_on, chan_notes, slave,
                key_from_c4, pb_rate, amp_env, sr, lock_warp, lock_cut_cents,
            );
            let out = step_final_f4_mono(
                b[3], spec, rt, global, ctl, bus_word, globals_on, chan_notes, u, master,
                key_from_c4, pb_rate, amp_env,
            );
            (out, out, false)
        }
        _ => {
            let (slave, master) = step_hard_sync_pair(
                spec, rt, global, ctl, bus_word, globals_on, chan_notes, key_from_c4, pb_rate, sr,
            );
            let (uo, lo) = step_final_split_f3_f4(
                spec, rt, global, ctl, bus_word, globals_on, chan_notes, slave, master,
                key_from_c4, pb_rate, amp_env,
            );
            (uo, lo, true)
        }
    }
}

// ============================================================================
// Standalone 24-Voice Polyphonic K2000 Workstation Engine (Keyboard Parity)
// ============================================================================

#[derive(Clone, Debug)]
pub struct K2000Workstation<const VOICES: usize = K2000_KEYBOARD_VOICES> {
    voices: [K2000Voice; VOICES],
    voice_notes: [u8; VOICES],
    voice_gates: [bool; VOICES],
    voice_age: [u64; VOICES],
    voice_programs: [K2000Program; VOICES],
    tick: u64,
    pub program: K2000Program,
    pub controllers: K2000Controllers,
    pub sample_rate: f32,
}

impl<const VOICES: usize> K2000Workstation<VOICES> {
    pub fn new(sample_rate: f32, preset: K2000Preset) -> Self {
        Self {
            voices: core::array::from_fn(|_| K2000Voice::new()),
            voice_notes: [0; VOICES],
            voice_gates: [false; VOICES],
            voice_age: [0; VOICES],
            voice_programs: [preset.build(); VOICES],
            tick: 0,
            program: preset.build(),
            controllers: K2000Controllers::default(),
            sample_rate: sample_rate.max(8_000.0),
        }
    }

    pub fn active_voice_count(&self) -> usize {
        self.voices.iter().filter(|v| v.is_active()).count()
    }

    pub fn panic(&mut self) {
        for i in 0..VOICES {
            self.voices[i].reset();
            self.voice_gates[i] = false;
        }
    }

    pub fn set_sustain(&mut self, down: bool) {
        if down {
            self.controllers.pedals |= K2000Controllers::PEDAL_SUSTAIN;
        } else {
            self.controllers.pedals &= !K2000Controllers::PEDAL_SUSTAIN;
        }
    }

    pub fn set_sostenuto(&mut self, down: bool) {
        if down {
            self.controllers.pedals |= K2000Controllers::PEDAL_SOSTENUTO;
        } else {
            self.controllers.pedals &= !K2000Controllers::PEDAL_SOSTENUTO;
        }
    }

    pub fn set_freeze(&mut self, down: bool) {
        if down {
            self.controllers.pedals |= K2000Controllers::PEDAL_FREEZE;
        } else {
            self.controllers.pedals &= !K2000Controllers::PEDAL_FREEZE;
        }
    }

    /// A 32-zone drum map feeding a three-layer voice. Report overlapping
    /// zones exceeding capacity instead of silently dropping matching layers.
    pub fn drum_note_on(&mut self, drum: &K2000DrumProgram, midi_note: u8, velocity: u8) -> bool {
        if velocity==0 {self.note_off(midi_note,64);return true;}
        let Some(program)=drum.try_select_for_note(midi_note,velocity) else{return false;};
        self.note_on_program(program,midi_note,velocity)
    }

    pub fn note_on(&mut self, midi_note: u8, velocity: u8) {
        if velocity==0 {self.note_off(midi_note,64);return;}
        self.note_on_program(self.program,midi_note,velocity);
    }

    fn note_on_program(&mut self,program:K2000Program,midi_note:u8,velocity:u8)->bool {
        if VOICES == 0 || midi_note>127 || velocity>127 || !program.is_valid() {return false;}
        self.tick = self.tick.wrapping_add(1);
        let mono = program.common.flags & ProgramCommon::FLAG_MONOPHONIC != 0;
        let slot = if mono {
            0
        } else if let Some(same) = (0..VOICES)
            .find(|&i| self.voices[i].is_active() && self.voice_notes[i] == midi_note)
        {
            same
        } else if let Some(free) = (0..VOICES).find(|&i| !self.voices[i].is_active()) {
            free
        } else {
            let mut victim = 0usize;
            let mut lowest_prio = f32::INFINITY;
            for i in 0..VOICES {
                let prio = self.voices[i].steal_priority(self.controllers);
                if prio < lowest_prio
                    || (abs_f32(prio - lowest_prio) < 0.01
                        && self.voice_age[i] < self.voice_age[victim])
                {
                    lowest_prio = prio;
                    victim = i;
                }
            }
            victim
        };

        let active_cnt = (self.active_voice_count() + 1).min(255) as u8;
        for v in &mut self.voices {
            v.active_channel_notes = active_cnt;
        }
        if self.voice_programs[slot]!=program || (self.voices[slot].is_active() && !mono && self.voice_notes[slot]!=midi_note) {
            self.voices[slot].reset();
        }
        self.voice_programs[slot]=program;
        self.voice_notes[slot] = midi_note;
        self.voice_gates[slot] = true;
        self.voice_age[slot] = self.tick;
        self.voices[slot].note_on(
            &self.voice_programs[slot],
            midi_note,
            velocity,
            self.sample_rate,
            self.controllers,
        );
        true
    }

    pub fn note_off(&mut self, midi_note: u8, release_velocity: u8) {
        for i in 0..VOICES {
            if self.voice_gates[i] && self.voice_notes[i] == midi_note {
                self.voice_gates[i] = false;
                self.voices[i].note_off(
                    &self.voice_programs[i],
                    release_velocity,
                    self.sample_rate,
                    self.controllers,
                );
            }
        }
    }

    pub fn render_frame(
        &mut self,
        bus_word: Option<u8>,
        sample_bank: Option<&SampleBank>,
        extended_memory: Option<&dyn ExtendedMemory>,
    ) -> [f32; 2] {
        let mut l = 0.0_f32;
        let mut r = 0.0_f32;
        let active_count=self.active_voice_count().min(255) as u8;
        for i in 0..VOICES {
            self.voices[i].active_channel_notes=active_count;
            if !self.voices[i].is_active() {
                continue;
            }
            let [vl, vr] = self.voices[i].step_stereo(
                &self.voice_programs[i],
                self.sample_rate,
                self.voice_gates[i],
                self.controllers,
                bus_word,
                sample_bank,
                extended_memory,
                K2000AudioInput::InternalKeymap,
                None,
            );
            l += vl;
            r += vr;
        }
        [if l.is_finite(){l}else{0.0},if r.is_finite(){r}else{0.0}]
    }
}

/// 32-Layer Drum-Channel Program (`kurzweil.com/k2000/`: up to 32 independent V.A.S.T. layers).
#[derive(Clone, Debug)]
pub struct K2000DrumProgram {
    pub layers: [K2000Layer; DRUM_PROGRAM_LAYERS],
    pub common: ProgramCommon,
}

impl Default for K2000DrumProgram {
    fn default() -> Self {
        Self {
            layers: [K2000Layer::unpopulated(); DRUM_PROGRAM_LAYERS],
            common: ProgramCommon::default(),
        }
    }
}

impl K2000DrumProgram {
    /// Compatibility selector for nonoverlapping zone maps. Prefer the checked
    /// form when accepting user-authored maps.
    pub fn select_for_note(&self,midi_note:u8,velocity:u8)->K2000Program {
        self.try_select_for_note(midi_note,velocity).unwrap_or(K2000Program{layers:[K2000Layer::unpopulated();PROGRAM_LAYERS],common:self.common})
    }
    pub fn try_select_for_note(&self, midi_note: u8, velocity: u8) -> Option<K2000Program> {
        let mut chosen = [K2000Layer::unpopulated(); PROGRAM_LAYERS];
        let mut out_idx = 0usize;
        for layer in &self.layers {
            if !layer.zone.is_populated() {
                continue;
            }
            if midi_note >= layer.zone.lo_key
                && midi_note <= layer.zone.hi_key
                && velocity >= layer.zone.lo_vel
                && velocity <= layer.zone.hi_vel
            {
                if out_idx==PROGRAM_LAYERS{return None;}
                chosen[out_idx] = *layer;
                out_idx += 1;
                if layer.zone.flags & LayerZone::FLAG_OPAQUE != 0 {
                    break;
                }
            }
        }
        Some(K2000Program {
            layers: chosen,
            common: self.common,
        })
    }

    /// Clean-room 32-layer Kurzweil Drum-Channel V.A.S.T. kit spanning MIDI notes 36..=67.
    pub fn studio_kit_32() -> Self {
        let mut kit = Self::default();
        for idx in 0..DRUM_PROGRAM_LAYERS {
            let note = (36 + idx) as u8;
            let mut l = K2000Layer::default_program_199();
            l.zone = LayerZone {
                lo_key: note,
                hi_key: note,
                flags: LayerZone::FLAG_ACTIVE
                    | LayerZone::FLAG_OPAQUE
                    | LayerZone::FLAG_HOLD_THROUGH_ATTACK,
                ..LayerZone::enabled_full_range()
            };
            match idx % 6 {
                0 => {
                    // Punchy V.A.S.T. kick: Sine + Steep Resonant Bass + Impact transient
                    l.keymap.keymap1 = KeymapId::SineWave;
                    l.keymap.xpose_st = -24;
                    l.algorithm = 1;
                    l.blocks = [DspFunc::SteepResonantBass, DspFunc::None, DspFunc::None, DspFunc::Amp];
                    l.envs[0].times = [0, 0, 0, 88, 65, 0, 0];
                    l.envs[0].levels = [100, 100, 100, 0, 0, 0, 0];
                    l.envs[1] = Envelope7 { times: [0, 38, 0, 40, 30, 0, 0], levels: [100, 0, 0, 0, 0, 0, 0], cfg: 0 };
                    l.env_ctl.impact_half_db = 16;
                    l.pages[0].src1 = ControlSource::Env2;
                    l.pages[0].src1_depth = 2400;
                    l.pages[1].coarse = -1800;
                    l.pages[1].src1 = ControlSource::Env2;
                    l.pages[1].src1_depth = 3000;
                    l.pages[2].coarse = 110;
                    l.pages[4].coarse = 35;
                }
                1 => {
                    // Crisp snare: Noise+ & Bandpass + Impact
                    l.keymap.keymap1 = KeymapId::WhiteNoise;
                    l.algorithm = 5;
                    l.blocks = [DspFunc::BandpassFilt, DspFunc::None, DspFunc::None, DspFunc::Amp];
                    l.envs[0].times = [0, 0, 0, 96, 72, 0, 0];
                    l.envs[0].levels = [100, 100, 100, 0, 0, 0, 0];
                    l.env_ctl.impact_half_db = 14;
                    l.pages[1].coarse = 1600;
                    l.pages[2].coarse = 75;
                    l.pages[4].coarse = 30;
                    l.output.upper_pan = -10;
                }
                2 | 3 => {
                    // Closed / Open metallic hats: ShapeModOsc + 4-pole Highpass w/Sep
                    l.keymap.keymap1 = KeymapId::CrystalBell;
                    l.keymap.xpose_st = 18;
                    l.algorithm = 1;
                    l.blocks = [DspFunc::FourPoleHighpassSep, DspFunc::None, DspFunc::None, DspFunc::Amp];
                    let dec = if idx % 6 == 2 { 56 } else { 118 };
                    l.envs[0].times = [0, 0, 0, dec, 52, 0, 0];
                    l.envs[0].levels = [100, 100, 100, 0, 0, 0, 0];
                    l.pages[1].coarse = 3600;
                    l.pages[2].coarse = 90;
                    l.pages[3].coarse = 700;
                    l.pages[4].coarse = 18;
                    l.output.upper_pan = if idx % 6 == 2 { 28 } else { -28 };
                }
                4 => {
                    // Resonant electronic tom
                    l.keymap.keymap1 = KeymapId::TriangleWave;
                    l.keymap.xpose_st = -12 + (idx as i8 % 7);
                    l.algorithm = 2;
                    l.blocks = [DspFunc::TwoPoleLowpass, DspFunc::None, DspFunc::Panner, DspFunc::Amp];
                    l.envs[0].times = [0, 0, 0, 105, 78, 0, 0];
                    l.envs[0].levels = [100, 100, 100, 0, 0, 0, 0];
                    l.envs[1] = Envelope7 { times: [0, 48, 0, 50, 40, 0, 0], levels: [100, 0, 0, 0, 0, 0, 0], cfg: 0 };
                    l.pages[0].src1 = ControlSource::Env2;
                    l.pages[0].src1_depth = 1400;
                    l.pages[1].coarse = 600;
                    l.pages[2].coarse = 115;
                    l.pages[3].coarse = (idx as i16 % 5 - 2) * 200;
                    l.pages[4].coarse = 24;
                    l.output.upper_pan = -40;
                    l.output.lower_pan = 40;
                }
                _ => {
                    // Shimmer cymbal / FM bell accent
                    l.keymap.keymap1 = KeymapId::OtisTranswaveBright;
                    l.keymap.xpose_st = 12;
                    l.algorithm = 17;
                    l.blocks = [DspFunc::Hipass, DspFunc::ShapeModOsc, DspFunc::None, DspFunc::Amp];
                    l.envs[0].times = [1, 0, 0, 138, 112, 0, 0];
                    l.envs[0].levels = [100, 100, 100, 0, 0, 0, 0];
                    l.pages[1].coarse = 2800;
                    l.pages[2].coarse = 950;
                    l.pages[4].coarse = 16;
                    l.output.upper_pan = 36;
                }
            }
            kit.layers[idx] = l;
        }
        kit
    }
}

// ============================================================================
// Comprehensive Unit & Mathematical DSP Verification Suite
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn final_mixer_uses_lower_wire_pad_and_documented_product(){
        assert_eq!(final_mixer(DspFunc::PlusAmp,0.5,0.25,0.5),0.625);
        assert_eq!(final_mixer(DspFunc::MulAmp,0.5,0.25,0.5),0.0625);
        assert_eq!(final_mixer(DspFunc::Amp,0.5,0.25,0.5),0.25);
        assert_eq!(final_mixer(DspFunc::ShaperAmp,0.5,0.25,0.5),kurzweil_shaper(0.625,0.25));
    }
    #[test]
    fn fixed_output_ignores_midi_pan_even_with_panner_block(){
        let mut p=K2000Preset::BiDirAllpassPad.build();
        p.layers[0].output.pan_mode_pair=PanMode::Fixed as u8;
        let ctl=K2000Controllers::default();
        let mut a=K2000Voice::new();let mut b=K2000Voice::new();
        a.note_on(&p,60,100,48000.0,ctl);b.note_on(&p,60,100,48000.0,ctl);
        let shifted=K2000Controllers{pan_cc10:0,..ctl};
        for _ in 0..512{
            assert_eq!(a.step_stereo(&p,48000.0,true,ctl,None,None,None,K2000AudioInput::InternalKeymap,None),
                b.step_stereo(&p,48000.0,true,shifted,None,None,None,K2000AudioInput::InternalKeymap,None));
        }
    }
    #[test]
    fn asr_zero_times_are_immediate_and_normal_hold_repeat_differ(){
        let mut spec=AsrSpec{trig_ctl:ControlSource::On,mode:AsrMode::Hold,delay:0,attack:0,release:0};
        let mut a=AsrState::default();
        assert_eq!(a.step(spec,true,0.001),1.0);
        assert_eq!(a.step(spec,true,0.001),1.0);
        assert_eq!(a.step(spec,false,0.001),0.0);
        spec.mode=AsrMode::Normal;
        a.reset();
        assert_eq!(a.step(spec,true,0.001),1.0);
        assert_eq!(a.step(spec,true,0.001),0.0);
        assert_eq!(a.step(spec,true,0.001),0.0);
        spec.mode=AsrMode::Repeat;
        a.reset();
        assert_eq!(a.step(spec,true,0.001),1.0);
        assert_eq!(a.step(spec,true,0.001),0.0);
        assert_eq!(a.step(spec,true,0.001),1.0);
    }
    #[test]
    fn equal_power_pan_has_unity_endpoints_and_constant_energy() {
        assert_eq!(constant_power_pan(-1.0),[1.0,0.0]);
        assert_eq!(constant_power_pan(1.0),[0.0,1.0]);
        for i in 0..=200 {
            let [l,r]=constant_power_pan(i as f32*0.01-1.0);
            assert!((l*l+r*r-1.0).abs()<2e-6);
        }
        assert!((wrap_unit(1024.25)-0.25).abs()<1e-6);
        assert!((wrap_unit(-1024.25)-0.75).abs()<1e-6);
    }

    #[test]
    fn program_changes_and_drum_zones_do_not_revoice_existing_notes() {
        let mut a=K2000Workstation::<4>::new(48000.0,K2000Preset::GrandAndStrings);
        let mut b=a.clone();
        a.note_on(60,110);b.note_on(60,110);
        a.program=K2000Preset::HardSyncStereoLead.build();
        for _ in 0..128 { assert_eq!(a.render_frame(None,None,None),b.render_frame(None,None,None)); }
        a.note_off(60,64);b.note_off(60,64);
        for _ in 0..128 { assert_eq!(a.render_frame(None,None,None),b.render_frame(None,None,None)); }
        let mut drum=K2000DrumProgram::default();
        for layer in &mut drum.layers[..4] {*layer=K2000Layer::default();}
        assert!(drum.try_select_for_note(60,100).is_none());
        assert!(!a.drum_note_on(&drum,60,100));
        assert_eq!(a.program,K2000Preset::HardSyncStereoLead.build());
    }

    #[test]
    fn pcm_regions_end_or_loop_in_the_declared_direction(){
        let pcm=[8192,16384,24576];
        for (mode,expected) in [(PlaybackMode::Normal,[0.25,0.5,0.75,0.0]),(PlaybackMode::Reverse,[0.75,0.5,0.25,0.0])] {
            let mut rt=LayerRuntime::default();
            assert_eq!(core::array::from_fn::<_,4,_>(|_|read_pcm_region(&mut rt,&pcm,1.0,mode,false)),expected);
        }
        let mut rt=LayerRuntime::default();
        assert_eq!(core::array::from_fn::<_,6,_>(|_|read_pcm_region(&mut rt,&pcm,1.0,PlaybackMode::BiDirectional,true)),[0.25,0.5,0.75,0.5,0.25,0.5]);
        let mut rt=LayerRuntime::default();
        assert_eq!(core::array::from_fn::<_,4,_>(|_|read_pcm_region(&mut rt,&pcm,1.0,PlaybackMode::Normal,true)),[0.25,0.5,0.75,0.25]);
    }

    #[test]
    fn unsupported_reverse_trigger_cannot_play_a_stale_note() {
        let mut p=K2000Program::default();
        p.layers[0].zone.flags|=LayerZone::FLAG_TRIG_REV;
        assert!(!p.is_valid());
        let mut v=K2000Voice::new();
        v.note_on(&p,60,100,48000.0,K2000Controllers::default());
        v.note_off(&p,64,48000.0,K2000Controllers::default());
        assert!(!v.is_active());
    }

    #[test]
    fn standalone_state_budgets() {
        assert!(core::mem::size_of::<K2000Layer>() <= 176);
        assert!(core::mem::size_of::<K2000Program>() <= 544);
        assert!(core::mem::size_of::<K2000Voice>() <= 896);
    }

    #[test]
    fn all_31_numbered_algorithm_defaults_render_finite_audio_and_expected_split_flags() {
        let expected_splits = [2u8, 3, 13, 14, 15, 24, 25, 26, 31];
        for alg in 1u8..=31 {
            assert_eq!(
                algorithm_is_split_output(alg),
                expected_splits.contains(&alg),
                "alg {alg} split flag mismatch"
            );
            assert_eq!(algorithm_is_hard_sync(alg), (26..=31).contains(&alg));

            let mut params = [0.0, 0.55, 0.22, 0.65, 0.42, 0.62, 0.45, 0.50];
            params[0] = (alg as f32 - 0.5) / 31.0;
            let prog = K2000Program::from_vast_macros(&params);
            assert_eq!(prog.layers[0].algorithm, alg);

            let mut voice = K2000Voice::new();
            let ctl = K2000Controllers {
                mod_wheel: 84,
                ..K2000Controllers::default()
            };
            voice.note_on(&prog, 60, 110, 48_000.0, ctl);

            let mut energy = 0.0_f32;
            let mut stereo_diff = 0.0_f32;
            for i in 0..2048 {
                let gate = i < 1600;
                let [l, r] = voice.step_stereo(
                    &prog,
                    48_000.0,
                    gate,
                    ctl,
                    Some((i & 0xff) as u8),
                    None,
                    None,
                    K2000AudioInput::InternalKeymap,
                    None,
                );
                assert!(l.is_finite() && r.is_finite(), "alg {alg} frame {i}");
                // Native linear sums may exceed nominal full scale; no hidden limiter.
                assert!(l.abs()<1000.0 && r.abs()<1000.0);
                energy += l * l + r * r;
                stereo_diff += abs_f32(l - r);
            }
            assert!(energy > 0.05, "alg {alg} silent: energy={energy}");
            if algorithm_is_split_output(alg) {
                assert!(
                    stereo_diff > 0.01,
                    "split alg {alg} produced identical L/R: diff={stereo_diff}"
                );
            }
        }
    }

    #[test]
    fn all_55_fun_equations_are_bounded_and_sequential_order_propagates_immediately() {
        let mut prog = K2000Preset::ChaoticFunMatrix.build();
        prog.layers[0].funs = [
            FunSpec {
                input_a: ControlSource::On,
                input_b: ControlSource::ConstNeg25,
                equation: FunEquation::Add,
            },
            FunSpec {
                input_a: ControlSource::Fun1,
                input_b: ControlSource::ConstPos50,
                equation: FunEquation::Mul,
            },
            FunSpec {
                input_a: ControlSource::Fun2,
                input_b: ControlSource::ConstPos25,
                equation: FunEquation::DiodeSub,
            },
            FunSpec {
                input_a: ControlSource::Fun3,
                input_b: ControlSource::ConstPos50,
                equation: FunEquation::Warp8,
            },
        ];
        let mut voice = K2000Voice::new();
        voice.note_on(&prog, 60, 100, 48_000.0, K2000Controllers::default());
        let _ = voice.step_stereo(
            &prog,
            48_000.0,
            true,
            K2000Controllers::default(),
            None,
            None,
            None,
            K2000AudioInput::InternalKeymap,
            None,
        );
        let outs = voice.layers[0].funs.output;
        assert!(abs_f32(outs[0] - 0.75) < 1e-5, "FUN1={}", outs[0]);
        assert!(abs_f32(outs[1] - 0.375) < 1e-5, "FUN2={}", outs[1]);
        assert!(abs_f32(outs[2] - 0.125) < 1e-5, "FUN3={}", outs[2]);
        assert!(abs_f32(outs[3] - 0.50) < 1e-5, "FUN4={}", outs[3]);

        let mut bank = FunBankState::default();
        bank.reset();
        for eq_idx in 0..FunEquation::COUNT {
            let eq = FunEquation::from_index(eq_idx);
            for step in -8..=8 {
                let a = step as f32 * 0.125;
                let b = (8 - step) as f32 * 0.11;
                let y = bank.evaluate_one(0, eq, a, b, false, 0.02);
                assert!(y.is_finite() && (-1.0..=1.0).contains(&y), "{eq:?}: {y}");
            }
        }

        let y_hi = bank.evaluate_one(0, FunEquation::Exp10, 1.0, 1.0, false, 0.02);
        let y_mid = bank.evaluate_one(0, FunEquation::Exp10, 1.0, 0.0, false, 0.02);
        let y_lo = bank.evaluate_one(0, FunEquation::Exp10, 1.0, -1.0, false, 0.02);
        assert!(abs_f32(y_hi - 1.0) < 1e-3);
        assert!(abs_f32(y_mid - 0.01) < 1e-4);
        assert!(abs_f32(y_lo - 0.0001) < 2e-5);
    }

    #[test]
    fn seven_stage_bipolar_envelopes_loop_forward_and_bidirectional_and_freeze() {
        let env_spec = Envelope7 {
            times: [
                encode_env_time_ms(10),
                encode_env_time_ms(10),
                encode_env_time_ms(10),
                encode_env_time_ms(20),
                encode_env_time_ms(15),
                0,
                0,
            ],
            levels: [100, -80, 90, 20, 0, 0, 0],
            cfg: 0,
        }
        .with_loop(EnvLoopMode::BiDir1, 2);

        let mut st = Env7State::default();
        st.trigger(env_spec, false);
        let dt = 1.0 / 1000.0;
        let mut saw_neg = false;
        let mut saw_second_peak = false;
        for step in 0..150 {
            let v = st.step(env_spec, dt, 1.0, 1.0, 1.0, true, false, false, false);
            if v < -0.5 {
                saw_neg = true;
            }
            if step > 45 && v > 0.7 {
                saw_second_peak = true;
            }
        }
        assert!(saw_neg, "bipolar ENV2 never reached negative segment");
        assert!(saw_second_peak, "looped ENV2 did not repeat");

        let frozen_val = st.level;
        for _ in 0..50 {
            let v = st.step(env_spec, dt, 1.0, 1.0, 1.0, true, true, false, false);
            assert_eq!(v, frozen_val);
        }

        for _ in 0..60 {
            st.step(env_spec, dt, 1.0, 1.0, 1.0, false, false, false, false);
        }
        assert!(st.is_finished());
    }

    #[test]
    fn all_16_authored_presets_and_24_note_slots_render_finite_audio() {
        for preset in K2000Preset::ALL {
            let mut ws = K2000Workstation::<24>::new(48_000.0, preset);
            ws.controllers.mod_wheel = 72;
            ws.note_on(48, 108);
            ws.note_on(60, 100);
            ws.note_on(67, 112);
            assert_eq!(ws.active_voice_count(), 3);

            let mut energy = 0.0_f32;
            for i in 0..1024 {
                if i == 700 {
                    ws.note_off(60, 64);
                }
                let [l, r] = ws.render_frame(Some(140), None, None);
                assert!(l.is_finite() && r.is_finite(), "{preset:?} frame {i}");
                energy += l * l + r * r;
            }
            if preset != K2000Preset::LiveModeProcessor {
                assert!(energy > 0.02, "{preset:?} too quiet: {energy}");
            }
        }
    }

    #[test]
    fn live_mode_processor_filters_and_excites_external_audio() {
        let prog = K2000Preset::LiveModeProcessor.build();
        let mut voice = K2000Voice::new();
        let mut energy = 0.0_f32;
        for i in 0..512 {
            let s = sin_turns(i as f32 * (220.0 / 48_000.0));
            let [l, r] = voice.step_stereo(
                &prog,
                48_000.0,
                false,
                K2000Controllers {
                    mod_wheel: 90,
                    ..K2000Controllers::default()
                },
                None,
                None,
                None,
                K2000AudioInput::Through([s, -s]),
                None,
            );
            assert!(l.is_finite() && r.is_finite());
            energy += l * l + r * r;
        }
        assert!(energy > 0.05);
    }


    #[test]
    fn drum_program_32_layers_voice_stealer_pedals_lfos_and_intonation_work() {
        let drum = K2000DrumProgram::studio_kit_32();
        let mut drum_energy = 0.0_f32;
        for &note in &[36_u8, 37, 38, 39, 40, 41, 48, 60] {
            let prog = drum.select_for_note(note, 112);
            assert!(prog.layers[0].zone.is_populated());
            let mut v = K2000Voice::new();
            v.note_on(&prog, note, 112, 48_000.0, K2000Controllers::default());
            for i in 0..256 {
                let [l, r] = v.step_stereo(
                    &prog,
                    48_000.0,
                    i < 128,
                    K2000Controllers::default(),
                    Some(96),
                    None,
                    None,
                    K2000AudioInput::InternalKeymap,
                    None,
                );
                assert!(l.is_finite() && r.is_finite());
                drum_energy += l * l + r * r;
            }
        }
        assert!(drum_energy > 0.05, "32-layer drum program energy={drum_energy}");

        // Exercise 24-voice polyphony saturation + Sostenuto/Sustain + Voice Stealer priority
        let mut poly = K2000Workstation::<24>::new(48_000.0, K2000Preset::GrandAndStrings);
        poly.note_on(36, 115);
        poly.set_sostenuto(true);
        let _ = poly.render_frame(None, None, None); // latch sostenuto on active note 36
        poly.note_off(36, 64);
        for n in 50..73 {
            poly.note_on(n, 92);
        }
        assert_eq!(poly.active_voice_count(), 24);
        for n in 68..73 {
            poly.note_off(n, 64);
        }
        for _ in 0..256 {
            let _ = poly.render_frame(None, None, None);
        }
        poly.note_on(84, 120);
        assert_eq!(poly.active_voice_count(), 24);
        // Low sostenuto-latched note 36 has higher hardware priority than released upper tails
        assert!(poly.voice_notes.contains(&36), "Voice Stealer dropped sostenuto bass note 36!");
        poly.set_sostenuto(false);
        poly.set_sustain(false);

        // Verify all 26 LfoShape variants and all 6 Intonation tables
        let all_shapes = [
            LfoShape::None, LfoShape::Sine, LfoShape::PosSine, LfoShape::Square, LfoShape::PosSquare,
            LfoShape::Triangle, LfoShape::PosTriangle, LfoShape::RiseSaw, LfoShape::PosRiseSaw,
            LfoShape::FallSaw, LfoShape::PosFallSaw, LfoShape::Step3, LfoShape::PosStep3,
            LfoShape::Step4, LfoShape::PosStep4,
            LfoShape::Step5, LfoShape::PosStep5, LfoShape::Step6, LfoShape::PosStep6,
            LfoShape::Step7, LfoShape::PosStep7, LfoShape::Step8, LfoShape::PosStep8,
            LfoShape::Step10, LfoShape::PosStep10, LfoShape::Step12, LfoShape::PosStep12,
        ];
        for shape in all_shapes {
            let mut lfo = LfoState::default();
            let spec = LfoSpec {
                min_rate: encode_lfo_rate_hz(4.0),
                max_rate: encode_lfo_rate_hz(4.0),
                rate_ctl: ControlSource::Off,
                shape,
                phase: 0,
            };
            lfo.reset(spec);
            for _ in 0..32 {
                let (v, ph) = lfo.step(spec, 0.0, 1.0 / 200.0);
                assert!(v.is_finite() && (-1.0..=1.0).contains(&v), "{shape:?}: {v}");
                assert!(ph.is_finite() && (-1.0..=1.0).contains(&ph));
            }
        }
        for table in 0..6_u8 {
            for note in 0..128_u8 {
                let c = intonation_offset_cents(table, 60, note);
                assert!(c.is_finite() && (-100.0..=100.0).contains(&c));
            }
        }
    }

    #[test]
    fn wrap_bipolar_wraps_into_range_and_handles_non_finite() {
        assert_eq!(wrap_bipolar(f32::NAN), 0.0);
        assert_eq!(wrap_bipolar(f32::INFINITY), 0.0);
        assert_eq!(wrap_bipolar(f32::NEG_INFINITY), 0.0);
        for i in 0..=200 {
            let x = i as f32 * 0.05 - 5.0;
            let y = wrap_bipolar(x);
            assert!(y.is_finite() && (-1.0..=1.0).contains(&y), "x={x} y={y}");
        }
        assert!((wrap_bipolar(0.5) - 0.5).abs() < 1e-6);
        assert!((wrap_bipolar(1.0) - (-1.0)).abs() < 1e-6);
    }

    #[test]
    fn exp2_fast_matches_reference_and_clamps_extremes() {
        assert_eq!(exp2_fast(f32::NAN), 1.0);
        assert_eq!(exp2_fast(f32::INFINITY), 1.0);
        assert_eq!(exp2_fast(f32::NEG_INFINITY), 1.0);
        for i in -32..=32 {
            let x = i as f32 * 0.5;
            let ref_val = 2.0_f32.powf(x);
            assert!((exp2_fast(x) - ref_val).abs() < 2.0e-2 * ref_val.max(1.0), "x={x}");
        }
        assert!(exp2_fast(100.0).is_finite() && exp2_fast(100.0) > 0.0);
        assert!(exp2_fast(-100.0).is_finite() && exp2_fast(-100.0) > 0.0);
    }

    #[test]
    fn cents_and_midi_hz_are_consistent_and_finite() {
        assert!((cents_to_ratio(0.0) - 1.0).abs() < 1e-6);
        assert!((cents_to_ratio(1200.0) - 2.0).abs() < 2e-2);
        assert!((midi_key_to_hz(0.0) - 261.625_58).abs() < 1.0);
        assert!(midi_key_to_hz(f32::NAN).is_finite());
        assert!(midi_key_to_hz(1000.0).is_finite());
        assert!(midi_key_to_hz(-1000.0).is_finite());
    }

    #[test]
    fn db_to_linear_zero_below_floor_and_unity_at_zero() {
        assert_eq!(db_to_linear(-200.0), 0.0);
        assert_eq!(db_to_linear(-96.0), 0.0);
        assert!((db_to_linear(0.0) - 1.0).abs() < 2e-2);
        assert!(db_to_linear(6.0) > 1.0);
        assert!(db_to_linear(48.0).is_finite() && db_to_linear(48.0) > 0.0);
        let nan = db_to_linear(f32::NAN);
        assert!(nan.is_finite() || nan == 0.0);
    }

    #[test]
    fn env_time_encode_decode_roundtrip_and_endpoints() {
        assert_eq!(decode_env_time_seconds(0), 0.0);
        assert!((decode_env_time_seconds(1) - 0.001).abs() < 1e-9);
        for code in 0..=255_u8 {
            let t = decode_env_time_seconds(code);
            assert!(t.is_finite() && t >= 0.0 && t <= 60.0 + 1e-3, "code={code} t={t}");
        }
        assert_eq!(encode_env_time_ms(0), 0);
        assert_eq!(encode_env_time_ms(1), 1);
        assert_eq!(encode_env_time_ms(20), 20);
        let code = encode_env_time_ms(1000);
        assert!(decode_env_time_seconds(code) > 0.0);
        let c = encode_env_time_ms(60_000);
        let t = decode_env_time_seconds(c);
        assert!(t.is_finite() && t > 0.0);
        let mut prev = 0.0_f32;
        for code in 0..=255_u8 {
            let t = decode_env_time_seconds(code);
            assert!(t >= prev - 1e-6, "code={code}");
            prev = t;
        }
    }

    #[test]
    fn lfo_rate_encode_decode_range() {
        assert_eq!(encode_lfo_rate_hz(0.0), 0);
        assert_eq!(encode_lfo_rate_hz(f32::NAN), 0);
        assert_eq!(encode_lfo_rate_hz(f32::NEG_INFINITY), 0);
        for code in 0..=255_u8 {
            let hz = decode_lfo_rate_hz(code);
            assert!(hz.is_finite() && hz >= 0.0 && hz <= 25.0 + 1e-3, "code={code} hz={hz}");
        }
        let c = encode_lfo_rate_hz(1.0);
        let hz = decode_lfo_rate_hz(c);
        assert!((hz - 1.0).abs() < 0.5, "hz={hz}");
    }

    #[test]
    fn algorithm_category_helpers_are_bounded() {
        for alg in 1..=31_u8 {
            assert_eq!(algorithm_is_hard_sync(alg), alg >= 26 && alg <= 31);
        }
        assert!(algorithm_is_split_output(2));
        assert!(!algorithm_is_split_output(1));
        assert!(!algorithm_is_split_output(32));
    }

    #[test]
    fn program_default_is_constructible() {
        let p = K2000Program::default();
        let _ = p.is_valid();
    }
}
