#![cfg_attr(not(any(feature = "std", test)), no_std)]

#[macro_use]
mod init;
mod bbus;
pub mod aggregate;
pub mod cartridge;
pub mod waveset;
pub mod audio_analysis;
pub mod eq;
pub mod loop_buffer;
pub mod luma_keyer;
pub mod spectral_canvas;
mod bender;
mod byte_route;
mod captured;
mod cz;
pub mod dac;
pub mod upd933;
pub mod cz_env;
pub mod cz5000;
pub mod cz_lane;
pub mod mn3209_chorus;
#[cfg(test)]
mod cz_integration_tests;
pub mod es5505;
pub mod fm;
pub mod ym2151;
pub mod ym2414;
pub mod lane_knobs;
pub mod genesis_dac;
pub mod genesis_board;
pub mod crt_speaker;
pub mod genesis_profile;
pub mod opn2_source;
mod genesis_filter;
mod jungle_common;
pub mod jungle_stretch;
pub mod jungle_converter;
pub mod jungle_filter;
pub mod jungle_splice;
pub mod splice_insert;
pub mod jungle_sampler;
pub mod esp;
pub mod echo;
pub mod drive;
pub mod dynamics;
pub mod lane_dynamics;
pub mod buses;
pub mod rhythmic_gain;
pub mod resonators;
pub mod convolution;
mod fs77;
pub mod lane_fx;
mod master;
mod otis;
pub mod otis_kit;
mod oversample;
mod otis_twin;
mod analog_drum;
mod digital_wave;
pub mod esq1;
pub mod ion;
pub mod ion_lane;
mod gendyn;
mod prism;
pub mod ion_patch;
mod droid;
mod droid_coupled;
pub mod droid_graph;
pub mod droid_imprint;
mod droid_math;
pub mod droid_memory;
pub mod droid_memory_bank;
mod droid_spectrum;
mod fm_perc;
mod ensemble;
mod bass;
mod sid;
mod perc;
pub mod bessel_membrane;
pub mod fof;
pub mod scanned;
pub mod fpga;
pub mod muse;
pub mod beater_impulse;
pub mod dual_av_osc;
pub mod murzin_ans;
pub mod aquifer_swarm;
pub mod coda_vowel;
pub mod disorder_resonator;
pub mod control;
pub mod optical_reader;
mod polyphase;
mod pvx;
pub mod rework;
pub mod sampler;
pub mod spec;
pub mod macro_units;
mod vast;
mod vast_k26;
pub mod seance;
pub mod bytebus_lab;
pub mod shield;
pub mod sigil;
pub mod watchtower;
pub mod dream;
pub mod helix;
pub mod kinetic;
pub mod oracle;
pub mod patch_delay;
pub mod parametron;
pub mod patchbay;
pub mod k2000;
pub mod k2600_kb3;
mod voice;
mod west;

use core::f32::consts::{FRAC_1_PI, FRAC_1_SQRT_2, FRAC_2_PI, PI, TAU};
use fm::FourOpFmVoice;
use leviathan_core::rack_routing::{LaneInput, RackRouting};
use leviathan_core::{CvFrame, SoundLock, NUM_LANES};
use leviathan_core::morph_compiled::MorphInput;
#[cfg(test)]
use leviathan_core::morph::MorphBank;
use master::{MasterBus, MAX_SEND};
use sampler::{SampleBank, VarClockSamplerVoice};
mod sweep;
pub use sweep::LaneSweep;

pub use bbus::{ByteBusReceiver, ByteBusSource};
pub use audio_analysis::{AudioAnalysis, AudioAnalyzer};
pub use loop_buffer::{pickup_loop_capacity, LoopBuffer, PICKUP_MAX_SECONDS};
pub use luma_keyer::{LumaKeyer, LumaProbe, WedgeComparator};
pub use spectral_canvas::{
    canvas_mag_full, from_canvas_scale, to_canvas_scale, PaintMode, SpectralCanvas,
    SpectralCanvasHost, SpectralCanvasImage,
};
pub use bender::{BenderParams, SpoonBenderBus, BENDER_MAX_SHIFT_HZ};
pub use lane_fx::{InsertKind, LaneInsert};
pub use captured::{CaptureSample, CaptureSamples, CaptureTap, ClipLanesFrame};
pub use master::{DelayMode, MasterPeaks, StereoDelay};
pub use otis::transwave_frame;
pub use otis_twin::TwinLoopMode;
pub use spec::{
    default_lane_patches, machine_spec, LanePatch, MachineSpec, ParamSpec, DEFAULT_LANE_MACHINES,
    DEFAULT_LANE_PATCHES, MACHINE_SPECS,
};

pub const MACHINE_COUNT: usize = 38;
pub const ALL_LANES_AUDIBLE: u8 = leviathan_core::LANE_MASK;
const NOTE_RELEASE_SECONDS: f32 = 0.004;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LaneChannel {
    pub level: f32,
    pub pan: f32,
    pub delay_send: f32,
    pub fx_send: f32,
}

impl LaneChannel {
    const fn dry(level: f32, pan: f32) -> Self {
        Self {
            level,
            pan,
            delay_send: 0.0,
            fx_send: 0.0,
        }
    }

    pub fn is_valid(self) -> bool {
        // Range checks also reject NaN and infinities.
        (0.0..=1.25).contains(&self.level)
            && (-1.0..=1.0).contains(&self.pan)
            && (0.0..=1.0).contains(&self.delay_send)
            && (0.0..=1.0).contains(&self.fx_send)
    }

    pub fn with_lock(self, lock: leviathan_core::MixerLock) -> Self {
        Self {
            level: self.level,
            pan: lock.pan.unwrap_or(self.pan).clamp(-1.0, 1.0),
            delay_send: lock.delay_send.unwrap_or(self.delay_send).clamp(0.0, 1.0),
            fx_send: lock.fx_send.unwrap_or(self.fx_send).clamp(0.0, 1.0),
        }
    }

    fn slew(&mut self, target: Self, coefficient: f32) {
        self.level = slew(self.level, target.level, coefficient);
        self.pan = slew(self.pan, target.pan, coefficient);
        self.delay_send = slew(self.delay_send, target.delay_send, coefficient);
        self.fx_send = slew(self.fx_send, target.fx_send, coefficient);
    }
}

// The RMS of the six starter lanes' previous gains preserves their mean
// stereo power under constant-power panning.
pub const DEFAULT_LANE_CHANNELS: [LaneChannel; NUM_LANES] = [LaneChannel::dry(0.7642, 0.0); NUM_LANES];

#[inline]
fn stereo_pan(pan: f32) -> [f32; 2] {
    // Rotate the unit vector at center using the tangent half-angle formula.
    // Factoring the numerators gives exact zeros at the hard-pan endpoints.
    const TAN_PI_8_SQUARED: f32 = 0.171_572_88;
    let scale = FRAC_1_SQRT_2 / (1.0 + TAN_PI_8_SQUARED * pan * pan);
    let offset = TAN_PI_8_SQUARED * pan;
    [
        (1.0 - pan) * (1.0 + offset) * scale,
        (1.0 + pan) * (1.0 - offset) * scale,
    ]
}

#[inline]
fn slew(value: f32, target: f32, coefficient: f32) -> f32 {
    let difference = target - value;
    if difference.abs() < 1e-5 {
        target
    } else {
        value + coefficient * difference
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MachineKind {
    KickDrum = 0,
    FourOpFm = 1,
    SubBass = 2,
    NoiseWash = 3,
    VarSampler = 4,
    AcidLead = 5,
    ChordStab = 6,
    CzPhaseDist = 7,
    PolivoksSub = 8,
    VastFunSynth = 9,
    ElectroPerc = 10,
    WestCoastLpg = 11,
    OtisTranswave = 12,
    ByteBusR2r = 13,
    OtisTwin = 14,
    Fs77FormantFm = 15,
    VastTriple = 16,
    OtisKit = 17,
    AnalogDrum = 18,
    DigitalWave = 19,
    FmPercussion = 20,
    Ensemble = 21,
    Bass = 22,
    Sid = 23,
    DroidFoldedPhase = 24,
    DroidFm = 25,
    DroidInharmonic = 26,
    DroidPhaseFeedback = 27,
    DroidResonator = 28,
    DroidCoupledPhase = 29,
    DroidNeural = 30,
    DroidRecurrent = 31,
    DroidGranular = 32,
    DroidImprint = 33,
    Esq1Hybrid = 34,
    Ion = 35,
    Gendyn = 36,
    PrismHarp = 37,
}

impl MachineKind {
    pub const fn from_lane_and_lock(lane: usize, lock: &SoundLock) -> Self {
        let id = if lock.machine >= 0 {
            lock.machine as usize
        } else {
            lane
        };
        Self::from_id(id)
    }

    pub const fn short_name(self) -> &'static str {
        self.spec().badge
    }
    pub const ALL: [Self; MACHINE_COUNT] = [
        Self::KickDrum,
        Self::FourOpFm,
        Self::SubBass,
        Self::NoiseWash,
        Self::VarSampler,
        Self::AcidLead,
        Self::ChordStab,
        Self::CzPhaseDist,
        Self::PolivoksSub,
        Self::VastFunSynth,
        Self::ElectroPerc,
        Self::WestCoastLpg,
        Self::OtisTranswave,
        Self::ByteBusR2r,
        Self::OtisTwin,
        Self::Fs77FormantFm,
        Self::VastTriple,
        Self::OtisKit,
        Self::AnalogDrum,
        Self::DigitalWave,
        Self::FmPercussion,
        Self::Ensemble,
        Self::Bass,
        Self::Sid,
        Self::DroidFoldedPhase,
        Self::DroidFm,
        Self::DroidInharmonic,
        Self::DroidPhaseFeedback,
        Self::DroidResonator,
        Self::DroidCoupledPhase,
        Self::DroidNeural,
        Self::DroidRecurrent,
        Self::DroidGranular,
        Self::DroidImprint,
        Self::Esq1Hybrid,
        Self::Ion,
        Self::Gendyn,
        Self::PrismHarp,
    ];

    pub const fn from_id(id: usize) -> Self {
        MACHINE_SPECS[id % MACHINE_COUNT].kind
    }

    pub const fn from_patch_and_lock(patch: &LanePatch, lock: &SoundLock) -> Self {
        if lock.machine >= 0 && (lock.machine as usize) < MACHINE_COUNT {
            MACHINE_SPECS[lock.machine as usize].kind
        } else {
            patch.machine
        }
    }

    const fn is_expansion(self) -> bool {
        matches!(
            self,
            Self::CzPhaseDist
                | Self::PolivoksSub
                | Self::VastFunSynth
                | Self::ElectroPerc
                | Self::WestCoastLpg
                | Self::OtisTranswave
                | Self::ByteBusR2r
                | Self::OtisTwin
                | Self::Fs77FormantFm
                | Self::VastTriple
                | Self::OtisKit
                | Self::AnalogDrum
                | Self::DigitalWave
                | Self::FmPercussion
                | Self::Ensemble
                | Self::Bass
                | Self::Sid
                | Self::DroidFoldedPhase
                | Self::DroidFm
                | Self::DroidInharmonic
                | Self::DroidPhaseFeedback
                | Self::DroidResonator
                | Self::DroidCoupledPhase
                | Self::DroidNeural
                | Self::DroidRecurrent
                | Self::DroidGranular
                | Self::DroidImprint
                | Self::Esq1Hybrid
                | Self::Ion
                | Self::Gendyn
                | Self::PrismHarp
        )
    }

    const fn droid_source(self) -> Option<droid_graph::Source> {
        match self {
            Self::DroidResonator => Some(droid_graph::Source::Resonator),
            Self::DroidCoupledPhase => Some(droid_graph::Source::CoupledPhase),
            Self::DroidNeural => Some(droid_graph::Source::Neural),
            Self::DroidRecurrent => Some(droid_graph::Source::Recurrent),
            Self::DroidGranular => Some(droid_graph::Source::Granular),
            Self::DroidImprint => Some(droid_graph::Source::Imprint),
            _ => None,
        }
    }

    pub const fn is_step_lock_valid(id: i16) -> bool {
        id == -1 || (id >= 0 && (id as usize) < MACHINE_COUNT)
    }

    pub const fn spec(self) -> &'static MachineSpec {
        spec::machine_spec(self)
    }

    pub const fn slug(self) -> &'static str {
        self.spec().slug
    }

    pub const fn display_name(self) -> &'static str {
        self.spec().name
    }

    pub fn from_slug(slug: &str) -> Option<Self> {
        MACHINE_SPECS
            .iter()
            .find(|s| s.slug == slug)
            .map(|s| s.kind)
    }
}

#[inline]
pub fn lock_param(lock: &SoundLock, slot: usize, default: f32) -> f32 {
    if slot < 8 && ((lock.mask >> slot) & 1) != 0 {
        lock.values[slot]
    } else {
        default
    }
}

#[inline]
pub fn wrap_turns(turns: f32) -> f32 {
    let clamped = turns.clamp(-64.0, 64.0);
    let i = clamped as i32;
    let mut frac = clamped - (i as f32);
    if frac < 0.0 {
        frac += 1.0;
    }
    frac
}

#[inline]
pub fn fast_sin_turns(turns: f32) -> f32 {
    let x = wrap_turns(turns) * TAU - PI;
    let y = x * FRAC_2_PI * (1.0 - x.abs() * FRAC_1_PI);
    -(0.225 * (y * y.abs() - y) + y)
}

/// Polynomial band-limited step residual for a rising-phase saw that drops by
/// 2 at the wrap; subtract from the naive saw.
#[inline]
fn poly_blep(phase: f32, dt: f32) -> f32 {
    if dt <= 0.0 {
        0.0
    } else if phase < dt {
        let x = phase / dt;
        x + x - x * x - 1.0
    } else if phase > 1.0 - dt {
        let x = (phase - 1.0) / dt;
        x * x + x + x + 1.0
    } else {
        0.0
    }
}

#[inline]
fn fast_tanh(x: f32) -> f32 {
    let x = x.clamp(-3.0, 3.0);
    let x2 = x * x;
    x * (27.0 + x2) / (27.0 + 9.0 * x2)
}

#[inline]
pub fn v_oct_to_hz(v_oct: f32) -> f32 {
    let clamped = v_oct.clamp(-5.0, 5.0);
    let whole = if clamped >= 0.0 {
        clamped as i32
    } else {
        (clamped - 0.999_999) as i32
    };
    let frac = clamped - whole as f32;
    // Sixth-order series for 2^frac: within 0.02 cents over the octave. The
    // old cubic reached only 1.989 at the top, seven cents flat at the seventh.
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
    261.625_58 * scale * poly
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CounterMode {
    Loop,
    OneShot,
    Pendulum,
}

#[derive(Clone, Debug)]
pub struct ByteBusCounter {
    pub mode: CounterMode,
    pub modulus: u8,
    pub value: u8,
    ascending: bool,
    prev_clock: bool,
}

impl Default for ByteBusCounter {
    fn default() -> Self {
        Self {
            mode: CounterMode::Loop,
            modulus: 16,
            value: 0,
            ascending: true,
            prev_clock: false,
        }
    }
}

impl ByteBusCounter {
    pub fn step(&mut self, clock_high: bool, reset_high: bool) -> u8 {
        let m = self.modulus.max(2);
        if reset_high {
            self.value = 0;
            self.ascending = true;
        } else if clock_high && !self.prev_clock {
            match self.mode {
                CounterMode::Loop => {
                    self.value = (self.value + 1) % m;
                }
                CounterMode::OneShot => {
                    if self.value + 1 < m {
                        self.value += 1;
                    }
                }
                CounterMode::Pendulum => {
                    if self.ascending {
                        if self.value + 1 < m {
                            self.value += 1;
                        } else {
                            self.ascending = false;
                            self.value = self.value.saturating_sub(1);
                        }
                    } else if self.value > 0 {
                        self.value -= 1;
                    } else {
                        self.ascending = true;
                        self.value = 1;
                    }
                }
            }
        }
        self.prev_clock = clock_high;
        self.value
    }
}

// A lane renders only one chip at a time. Keep the inactive instrument's
// patch, not its running oscillator state. ReleaseTails clones the active
// variant into its separately preallocated storage.
#[derive(Clone, Debug)]
enum ChipBackend {
    Macro(upd933::CzChipVoice, ym2151::OpmChannelPatch),
    Tone(cz_env::CzChipVoice, ym2151::OpmChannelPatch),
    Opm(ym2151::FmChipVoice, Option<cz_env::CzTonePatch>, ym2151::OpmChannelPatch),
    Jungle(jungle_sampler::JungleVoice, Option<cz_env::CzTonePatch>, ym2151::OpmChannelPatch),
    Prism(prism::Voice, Option<cz_env::CzTonePatch>, ym2151::OpmChannelPatch),
    Gendyn(gendyn::Voice, Option<cz_env::CzTonePatch>, ym2151::OpmChannelPatch),
    Opz(ym2414::Tx81zVoice, Option<cz_env::CzTonePatch>, ym2151::OpmChannelPatch),
}
impl ChipBackend {
    fn new() -> Self { Self::Macro(upd933::CzChipVoice::new(), ym2151::OpmChannelPatch::default()) }
    fn tone(&self) -> Option<cz_env::CzTonePatch> {
        match self { Self::Tone(v, _) => v.custom_tone(), Self::Macro(..) => None, Self::Opm(_, tone, _) | Self::Jungle(_, tone, _) | Self::Gendyn(_, tone, _) | Self::Prism(_, tone, _) | Self::Opz(_, tone, _) => *tone }
    }
    fn opm_patch(&self) -> ym2151::OpmChannelPatch {
        match self { Self::Macro(_, p) | Self::Tone(_, p) | Self::Jungle(_, _, p) | Self::Gendyn(_, _, p) | Self::Prism(_, _, p) | Self::Opz(_, _, p) => *p, Self::Opm(_, _, p) => *p }
    }
    fn set_tone(&mut self, tone: Option<cz_env::CzTonePatch>) {
        if self.tone() == tone { return; }
        if let Self::Opm(_, saved, _) | Self::Jungle(_, saved, _) | Self::Gendyn(_, saved, _) | Self::Prism(_, saved, _) | Self::Opz(_, saved, _) = self { *saved = tone; return; }
        let patch = self.opm_patch();
        *self = match tone {
            Some(t) => { let mut v = cz_env::CzChipVoice::new(); v.set_custom_tone(Some(t)); Self::Tone(v, patch) }
            None => Self::Macro(upd933::CzChipVoice::new(), patch),
        };
    }
    fn set_opm_patch(&mut self, patch: ym2151::OpmChannelPatch) {
        if self.opm_patch() == patch { return; }
        match self {
            Self::Macro(_, p) | Self::Tone(_, p) | Self::Jungle(_, _, p) | Self::Gendyn(_, _, p) | Self::Prism(_, _, p) | Self::Opz(_, _, p) => *p = patch,
            Self::Opm(v, _, base) => { *base = patch; v.set_patch(Some(patch)); v.reset(); }
        }
    }
    fn reset(&mut self) {
        match self { Self::Tone(v, _) => v.reset(), Self::Macro(v, _) => v.reset(), Self::Opm(v, ..) => v.reset(), Self::Jungle(v, ..) => v.reset(), Self::Prism(v, ..) => *v = Default::default(), Self::Gendyn(v, ..) => *v = Default::default(), Self::Opz(v, ..) => v.reset() }
    }
    fn reset_cz(&mut self) {
        match self { Self::Tone(v, _) => v.reset(), Self::Macro(v, _) => v.reset(), Self::Opm(..) | Self::Jungle(..) | Self::Gendyn(..) | Self::Prism(..) | Self::Opz(..) => {} }
    }
    fn step_cz(&mut self, hz:f32, rate:f32, gate:bool, trigger:Option<f32>, params:&[f32;8], rng:&mut u32, calibrated:bool, tone_override:Option<(cz_env::CzTonePatch,bool)>) -> f32 {
        if matches!(self, Self::Opm(..) | Self::Jungle(..) | Self::Gendyn(..) | Self::Prism(..) | Self::Opz(..)) {
            let tone = self.tone();
            let patch = self.opm_patch();
            *self = Self::Macro(upd933::CzChipVoice::new(), patch);
            self.set_tone(tone);
        }
        match self {
            Self::Tone(v, _) => match tone_override {
                Some((tone, refresh)) => v.step_with_tone_override(hz,rate,gate,trigger,params,rng,calibrated,tone,refresh),
                None => v.step(hz,rate,gate,trigger,params,rng,calibrated),
            },
            Self::Macro(v, _) => v.step(hz,rate,gate,trigger,params,rng,calibrated),
            Self::Opm(..) | Self::Jungle(..) | Self::Gendyn(..) | Self::Prism(..) | Self::Opz(..) => unreachable!(),
        }
    }
    fn prism(&mut self) -> &mut prism::Voice {
        if !matches!(self, Self::Prism(..)) {
            *self = Self::Prism(Default::default(), self.tone(), self.opm_patch());
        }
        match self { Self::Prism(v, ..) => v, _ => unreachable!() }
    }
    fn gendyn(&mut self) -> &mut gendyn::Voice {
        if !matches!(self, Self::Gendyn(..)) {
            *self = Self::Gendyn(Default::default(), self.tone(), self.opm_patch());
        }
        match self { Self::Gendyn(v, ..) => v, _ => unreachable!() }
    }
    fn jungle(&mut self) -> &mut jungle_sampler::JungleVoice {
        if !matches!(self, Self::Jungle(..)) {
            let tone = self.tone();
            let patch = self.opm_patch();
            *self = Self::Jungle(jungle_sampler::JungleVoice::default(), tone, patch);
        }
        match self { Self::Jungle(v, ..) => v, _ => unreachable!() }
    }
    fn step_opz(&mut self, hz:f32, rate:f32, gate:bool, trigger:Option<f32>, patch:ym2414::OpzChannelPatch) -> f32 {
        if !matches!(self,Self::Opz(..)) {
            let tone=self.tone();
            let opm=self.opm_patch();
            let mut voice=ym2414::Tx81zVoice::new();
            voice.set_patch(Some(patch));
            *self=Self::Opz(voice,tone,opm);
        }
        match self {
            Self::Opz(v,..)=>{
                v.set_patch(Some(patch));
                let empty=SoundLock::default();
                v.step(hz,rate,gate,trigger,&empty,&empty,false)
            }
            _=>unreachable!(),
        }
    }
    fn step_opm(&mut self, hz:f32, rate:f32, gate:bool, trigger:Option<f32>, effective:ym2151::OpmChannelPatch) -> f32 {
        if !matches!(self, Self::Opm(..)) {
            let tone = self.tone();
            let base = self.opm_patch();
            let mut voice = ym2151::FmChipVoice::new();
            voice.set_patch(Some(base));
            *self = Self::Opm(voice, tone, base);
        }
        match self {
            // Runtime overlays only dirty chip registers; authored base and all
            // oscillator/envelope state remain separate from those registers.
            Self::Opm(v, ..) => {
                v.set_patch(Some(effective));
                v.step(hz,rate,gate,trigger,&SoundLock::default(),false,true)
            }
            _ => unreachable!(),
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum PercLaneMode {
    #[default]
    Classic,
    Fpga { patch: fpga::Patch, macro_depth: f32 },
    Scanned { patch: scanned::Patch, macro_depth: f32 },
    Fof { params: fof::Params, macro_depth: f32 },
    BesselMembrane {
        params: bessel_membrane::MembraneParams,
        macro_depth: f32,
    },
    BeaterImpulse {
        params: beater_impulse::BeaterParams,
        macro_depth: f32,
    },
}

impl PercLaneMode {
    pub fn sanitized(self) -> Self {
        let clean_depth = |d: f32| if d.is_finite() { d.clamp(0.0, 1.0) } else { 0.75 };
        match self {
            Self::Classic => Self::Classic,
            Self::Fpga { patch, macro_depth } => Self::Fpga {patch: patch.sanitized(), macro_depth: clean_depth(macro_depth)},
            Self::Scanned { patch, macro_depth } => Self::Scanned {patch: patch.sanitized(), macro_depth: clean_depth(macro_depth)},
            Self::Fof { params, macro_depth } => Self::Fof {
                params: params.sanitized(),
                macro_depth: clean_depth(macro_depth),
            },
            Self::BesselMembrane { params, macro_depth } => Self::BesselMembrane {
                params: params.sanitized(),
                macro_depth: clean_depth(macro_depth),
            },
            Self::BeaterImpulse { params, macro_depth } => Self::BeaterImpulse {
                params: params.sanitized(),
                macro_depth: clean_depth(macro_depth),
            },
        }
    }

    pub fn is_valid(&self) -> bool {
        *self == self.sanitized()
    }
}

#[derive(Clone, Debug)]
enum PercBackend {
    Classic(perc::Voice),
    Fpga(fpga::Voice),
    Scanned(scanned::ScannedVoice),
    Fof(fof::Voice),
    Bessel(bessel_membrane::CompactMembraneVoice),
    Beater(beater_impulse::BeaterVoice),
}

impl Default for PercBackend {
    fn default() -> Self {
        Self::Classic(perc::Voice::default())
    }
}

impl PercBackend {
    fn reset_for_mode(&mut self, mode: PercLaneMode) {
        *self = match mode {
            PercLaneMode::Fpga { .. } => Self::Fpga(fpga::Voice::default()),
            PercLaneMode::Scanned { .. } => Self::Scanned(scanned::ScannedVoice::zeroed()),
            PercLaneMode::Fof { .. } => Self::Fof(fof::Voice::default()),
            PercLaneMode::Classic => Self::Classic(perc::Voice::default()),
            PercLaneMode::BesselMembrane { .. } => {
                Self::Bessel(bessel_membrane::CompactMembraneVoice::default())
            }
            PercLaneMode::BeaterImpulse { .. } => {
                Self::Beater(beater_impulse::BeaterVoice::default())
            }
        };
    }

    #[inline]
    fn step(
        &mut self,
        mode: PercLaneMode,
        gate: bool,
        hz: f32,
        sample_rate: f32,
        trigger: Option<f32>,
        bus_word: Option<u8>,
        params: &[f32; leviathan_core::SOUND_PARAMS],
        rng: &mut u32,
        lane: usize,
        controls: &leviathan_core::control::ControlFrame,
        morph: MorphInput<'_>,
    ) -> f32 {
        let defaults = MachineKind::ElectroPerc.spec().default_params();
        match mode {
            PercLaneMode::Fpga { patch, macro_depth } => {
                if !matches!(self, Self::Fpga(_)) { self.reset_for_mode(mode); }
                let Self::Fpga(v) = self else { unreachable!() };
                v.play(hz, sample_rate, gate, trigger, patch, params, &defaults, macro_depth)
            }
            PercLaneMode::Scanned { patch, macro_depth } => {
                if !matches!(self, Self::Scanned(_)) { self.reset_for_mode(mode); }
                let Self::Scanned(v) = self else { unreachable!() };
                v.play(hz, sample_rate, gate, trigger, patch, params, &defaults, macro_depth)
            }
            PercLaneMode::Fof { params: base, macro_depth } => {
                if !matches!(self, Self::Fof(_)) {
                    *self = Self::Fof(fof::Voice::default());
                }
                let Self::Fof(v) = self else { unreachable!() };
                v.step(hz, sample_rate, trigger, base, params, &defaults, macro_depth)
            }
            PercLaneMode::Classic => {
                if !matches!(self, Self::Classic(_)) {
                    *self = Self::Classic(perc::Voice::default());
                }
                let Self::Classic(v) = self else { unreachable!() };
                v.step(hz, sample_rate, trigger, params, rng)
            }
            PercLaneMode::BesselMembrane { params: base, macro_depth } => {
                if !matches!(self, Self::Bessel(_)) {
                    *self = Self::Bessel(bessel_membrane::CompactMembraneVoice::default());
                }
                let Self::Bessel(v) = self else { unreachable!() };
                let d = macro_depth.clamp(0.0, 1.0);
                let mut p = base;
                p.decay = (p.decay + (params[0] - defaults[0]) * d).clamp(0.0, 1.0);
                p.strike_radius = (p.strike_radius + (params[1] - defaults[1]) * d * 0.92).clamp(0.0, 0.95);
                p.air_cavity = (p.air_cavity + (params[2] - defaults[2]) * d).clamp(0.0, 1.0);
                p.snare_wire = (p.snare_wire + (params[3] - defaults[3]) * d).clamp(0.0, 1.0);
                p.rim_asymmetry = (p.rim_asymmetry + (params[4] - defaults[4]) * d).clamp(0.0, 1.0);
                p.beater_hardness = (p.beater_hardness + (params[5] - defaults[5]) * d).clamp(0.0, 1.0);
                p.shell_mix = (p.shell_mix + (params[6] - defaults[6]) * d).clamp(0.0, 1.0);
                p.tension_glide = (p.tension_glide + (params[7] - defaults[7]) * d).clamp(0.0, 1.0);
                if !controls.is_empty() || morph.is_some() {
                    control::membrane_overlay_with_morph(&mut p, &base, lane, controls, morph);
                }
                let sample = v.step(hz, sample_rate, trigger, &p, rng);
                if controls.is_empty() && morph.is_none() { sample } else { sample * control::voice_gain(lane, 0x500, controls, morph) }
            }
            PercLaneMode::BeaterImpulse { params: base, macro_depth } => {
                if !matches!(self, Self::Beater(_)) {
                    *self = Self::Beater(beater_impulse::BeaterVoice::default());
                }
                let Self::Beater(v) = self else { unreachable!() };
                let d = macro_depth.clamp(0.0, 1.0);
                let mut p = base;
                p.body_decay = (p.body_decay + (params[0] - defaults[0]) * d).clamp(0.0, 1.0);
                if d > 0.05 && (params[1] - defaults[1]).abs() > 0.08 {
                    let slot = ((params[1].clamp(0.0, 0.999) * 6.0) as usize).min(5);
                    p.algebra = beater_impulse::BeaterAlgebra::ALL[slot];
                }
                p.mod_ratio = (p.mod_ratio + (params[2] - defaults[2]) * d).clamp(0.0, 1.0);
                p.click_mix = (p.click_mix + (params[3] - defaults[3]) * d).clamp(0.0, 1.0);
                p.body_character = (p.body_character + (params[4] - defaults[4]) * d).clamp(0.0, 1.0);
                p.alg_index = (p.alg_index + (params[5] - defaults[5]) * d).clamp(0.0, 1.0);
                p.feedback = (p.feedback + (params[6] - defaults[6]) * d).clamp(0.0, 1.0);
                p.pitch_sweep = (p.pitch_sweep + (params[7] - defaults[7]) * d).clamp(0.0, 1.0);
                if !controls.is_empty() || morph.is_some() {
                    control::beater_overlay_with_morph(&mut p, &base, lane, controls, morph);
                }
                let sample = v.step(hz, sample_rate, trigger, bus_word, &p);
                if controls.is_empty() && morph.is_none() { sample } else { sample * control::voice_gain(lane, 0x600, controls, morph) }
            }
        }
    }
}

#[derive(Clone, Debug)]
struct VoiceState {
    phase: f32,
    env: f32,
    pitch_env: f32,
    prev_gate: bool,
    output_gain: f32,
    channel: LaneChannel,
    mixer_lock: leviathan_core::MixerLock,
    ic1eq: f32,
    ic2eq: f32,
    rng: u32,
    fm: FourOpFmVoice,
    sampler: VarClockSamplerVoice,
    extended_sampler: sampler::ExtendedVoice,
    capture: captured::Playback,
    capture_gain: f32,
    cz: cz::Voice,
    cz_chip_voice: ChipBackend,
    legacy_fm: bool,
    opz_fm: bool,
    opz_patch: ym2414::OpzChannelPatch,
    jungle: jungle_sampler::JungleLane,
    cz_chip_dac_stage: dac::DacStage,
    cz_chip_dac: dac::ConverterProfile,
    cz_chip: bool,
    pvx: pvx::Voice,
    vast: vast::Voice,
    vast_k26: vast_k26::Voice,
    lamp_mod: [f32;8],
    perc: PercBackend,
    perc_mode: PercLaneMode,
    west: west::Voice,
    otis: otis::Voice,
    otis_twin: otis_twin::TwinVoice,
    bbus: bbus::Voice,
    /// BBUS free-runs its register across note cycles (the original sound).
    bbus_grit: bool,
    /// OTIS TableSel spans the bright tables and their warm twins.
    otis_warm_tables: bool,
    /// FS77 and the 4-Op FM core run at 4x and Acid's saw is band-limited.
    /// Off (grit) is the original single-rate rendering.
    oversample: bool,
    decimator: oversample::Decimator4,
    fs77: fs77::Voice,
    analog_drum: analog_drum::Voice,
    digital_wave: digital_wave::Voice,
    fm_perc: fm_perc::Voice,
    ensemble: ensemble::Voice,
    bass: bass::Voice,
    sid: sid::Voice,
    droid: droid::Voice,
    droid_graph: droid_graph::Voice,
    esq1: esq1::Esq1LaneVoice,
    esq1_patch: esq1::Esq1Patch,
    esq1_macro_depth: f32,
    esq1_performance: [f32; 3],
    active_machine: Option<MachineKind>,
    note_pitch: f32,
    note_lock: SoundLock,
}

impl Default for VoiceState {
    fn default() -> Self {
        Self {
            phase: 0.0,
            env: 0.0,
            pitch_env: 0.0,
            prev_gate: false,
            output_gain: 1.0,
            channel: LaneChannel::dry(1.0, 0.0),
            mixer_lock: leviathan_core::MixerLock::default(),
            ic1eq: 0.0,
            ic2eq: 0.0,
            rng: 0x9e37_79b9,
            fm: FourOpFmVoice::default(),
            sampler: VarClockSamplerVoice::default(),
            extended_sampler: sampler::ExtendedVoice::default(),
            capture: captured::Playback::default(),
            capture_gain: 0.0,
            cz: cz::Voice::default(),
            cz_chip_voice: ChipBackend::new(),
            legacy_fm: false,
            opz_fm: false,
            opz_patch: ym2414::OpzChannelPatch::default(),
            jungle: jungle_sampler::JungleLane::default(),
            cz_chip_dac_stage: dac::DacStage::default(),
            cz_chip_dac: dac::ConverterProfile::Bypass,
            cz_chip: false,
            pvx: pvx::Voice::default(),
            vast: vast::Voice::default(),
            vast_k26: vast_k26::Voice::default(),
            lamp_mod: [0.;8],
            perc: PercBackend::default(),
            perc_mode: PercLaneMode::Classic,
            west: west::Voice::default(),
            otis: otis::Voice::default(),
            otis_twin: otis_twin::TwinVoice::default(),
            bbus: bbus::Voice::default(),
            bbus_grit: false,
            otis_warm_tables: true,
            oversample: true,
            decimator: oversample::Decimator4::default(),
            fs77: fs77::Voice::default(),
            analog_drum: analog_drum::Voice::default(),
            digital_wave: digital_wave::Voice::default(),
            fm_perc: fm_perc::Voice::default(),
            ensemble: ensemble::Voice::default(),
            bass: bass::Voice::default(),
            sid: sid::Voice::default(),
            droid: droid::Voice::default(),
            droid_graph: droid_graph::Voice::default(),
            esq1: esq1::Esq1LaneVoice::default(),
            esq1_patch: esq1::Esq1Patch::default(),
            esq1_macro_depth: 1.0,
            esq1_performance: [0.0; 3],
            active_machine: None,
            note_pitch: 0.0,
            note_lock: SoundLock::default(),
        }
    }
}
impl VoiceState {
    fn reset_synthesis(&mut self) {
        self.phase = 0.0;
        self.env = 0.0;
        self.pitch_env = 0.0;
        self.prev_gate = false;
        self.ic1eq = 0.0;
        self.ic2eq = 0.0;
        self.fm = FourOpFmVoice::default();
        self.sampler = VarClockSamplerVoice::default();
        self.extended_sampler = sampler::ExtendedVoice::default();
        self.capture = captured::Playback::default();
        self.capture_gain = 0.0;
        self.cz = cz::Voice::default();
        self.cz_chip_voice.reset();
        self.cz_chip_dac_stage = dac::DacStage::default();
        self.pvx = pvx::Voice::default();
        self.vast.reset();
        self.vast_k26.reset();
        // A note or machine change must not drop a bus write from this frame.
        let held = match &self.perc {
            PercBackend::Fpga(v) => Some((v.lut_high, v.lut_word)),
            _ => None,
        };
        self.perc.reset_for_mode(self.perc_mode);
        if let (Some((clock, word)), PercBackend::Fpga(v)) = (held, &mut self.perc) {
            v.lut_high = clock;
            v.lut_word = word;
        }
        self.west = west::Voice::default();
        self.otis = otis::Voice::default();
        self.otis_twin = otis_twin::TwinVoice::default();
        self.bbus = bbus::Voice::default();
        self.decimator = oversample::Decimator4::default();
        self.fs77 = fs77::Voice::default();
        self.analog_drum = analog_drum::Voice::default();
        self.digital_wave = digital_wave::Voice::default();
        self.fm_perc = fm_perc::Voice::default();
        self.ensemble = ensemble::Voice::default();
        self.bass = bass::Voice::default();
        self.sid = sid::Voice::default();
        self.droid = droid::Voice::default();
        self.droid_graph = droid_graph::Voice::default();
        self.esq1.reset();
        self.active_machine = None;
    }

    fn render_ion(
        &mut self,
        cv: &CvFrame,
        lane: usize,
        patch: &LanePatch,
        sample_rate: f32,
        host: Option<&dyn ion_lane::Host>,
    ) -> [f32; 2] {
        let (trigger, reset) = control::voice_actions(lane, &cv.controls);
        if reset { self.reset_synthesis(); }
        let gate = cv.gate_v[lane] > 2.5 || trigger;
        let switching = self.active_machine != Some(MachineKind::Ion);
        if gate && switching { self.reset_synthesis(); }
        let attack = gate && (switching || !self.prev_gate || cv.retrigger_mask & (1 << lane) != 0 || trigger);
        self.prev_gate = gate;
        if gate {
            self.active_machine = Some(MachineKind::Ion);
            self.note_pitch = if cv.pitch_v[lane].is_finite() { cv.pitch_v[lane] } else { 0.0 };
            self.note_lock = cv.locks[lane];
        }
        let Some(host) = host else { return [0.0; 2] };
        let params = voice::controls(patch.resolve_lock(&self.note_lock).values, &MachineKind::Ion.spec().params);
        let velocity = attack.then(|| if trigger && cv.velocity_v[lane] <= 0.0 { 1.0 } else { (cv.velocity_v[lane] / 10.0).clamp(0.0, 1.0) });
        let note = ((60.0 + 12.0 * self.note_pitch).clamp(0.0, 127.0) + 0.5) as u8;
        let mut lanes = host.lanes();
        if gate && switching { lanes.reset_lane(lane); }
        lanes.lane(lane).step(note, sample_rate, gate, velocity, &params)
    }

    fn render_esq1(
        &mut self,
        cv: &CvFrame,
        lane: usize,
        patch: &LanePatch,
        sample_rate: f32,
        bus_word: Option<u8>,
        morph: MorphInput<'_>,
    ) -> [f32; 2] {
        let (trigger, reset) = control::voice_actions(lane, &cv.controls);
        if reset { self.reset_synthesis(); }
        let gate = cv.gate_v[lane] > 2.5 || trigger;
        let switching = self.active_machine != Some(MachineKind::Esq1Hybrid);
        if gate && switching { self.reset_synthesis(); }
        let attack = gate && (switching || !self.prev_gate || cv.retrigger_mask & (1 << lane) != 0 || trigger);
        self.prev_gate = gate;
        if gate {
            self.active_machine = Some(MachineKind::Esq1Hybrid);
            self.note_pitch = if cv.pitch_v[lane].is_finite() { cv.pitch_v[lane] } else { 0.0 };
            self.note_lock = cv.locks[lane];
        }
        let params = voice::controls(patch.resolve_lock(&self.note_lock).values, &MachineKind::Esq1Hybrid.spec().params);
        let velocity = if trigger && cv.velocity_v[lane] <= 0.0 { 1.0 } else { cv.velocity_v[lane] / 10.0 };
        let (registers, performance) = control::esq1_overlay_with_morph(
            self.esq1_patch, self.esq1_performance, lane, &cv.controls, morph,
        );
        let output = self.esq1.step_lane_triggered_with_performance(
            &registers, self.esq1_macro_depth, 60.0 + 12.0 * self.note_pitch,
            gate, attack, velocity, bus_word, &params, sample_rate, performance,
        );
        let gain = control::voice_gain(lane, 0xB00, &cv.controls, morph);
        output.map(|sample| sample * gain)
    }

    #[inline]
    fn render(
        &mut self,
        cv: &CvFrame,
        lane: usize,
        patch: &LanePatch,
        sample_rate: f32,
        sample_bank: &SampleBank,
        extended_sampler: Option<&dyn sampler::ExtendedMemory>,
        sampler_window: sampler::SamplerWindow,
        bus_word: Option<u8>,
        calibrated: bool,
        release_on_gate_off: bool,
        ot2_frame: Option<u8>,
        morph: MorphInput<'_>,
        droid_part: Option<(&droid_graph::Part, Option<&dyn droid_memory_bank::Host>)>,
        cz_tone_override: Option<(cz_env::CzTonePatch, bool)>,
    ) -> f32 {
        let (control_trigger, control_reset) = if cv.controls.is_empty() {
            (false, false)
        } else { control::voice_actions(lane, &cv.controls) };
        if control_reset { self.reset_synthesis(); }
        let gate = cv.gate_v[lane] > 2.5 || control_trigger;
        let selected = if gate { MachineKind::from_patch_and_lock(patch, &cv.locks[lane]) }
            else { self.active_machine.unwrap_or(patch.machine) };
        if selected == MachineKind::Esq1Hybrid {
            let stereo = self.render_esq1(cv, lane, patch, sample_rate, bus_word, morph);
            return 0.5 * (stereo[0] + stereo[1]);
        }
        let velocity = if control_trigger && cv.velocity_v[lane] <= 0.0 { 10.0 } else { cv.velocity_v[lane] };
        let mut pitch = cv.pitch_v[lane];
        let mut raw_lock = &cv.locks[lane];
        let machine = MachineKind::from_patch_and_lock(patch, raw_lock);
        let mut attack = gate && (!self.prev_gate || cv.retrigger_mask & (1 << lane) != 0 || control_trigger);
        // CV holds the last lock during rests. A new machine takes over on
        // a gate, allowing an expansion voice's own release to complete.
        let previous = self.active_machine;
        if gate
            && previous != Some(machine)
            && (machine.is_expansion() || previous.is_some_and(MachineKind::is_expansion)
                || (!self.legacy_fm && (machine == MachineKind::FourOpFm || previous == Some(MachineKind::FourOpFm)))
                || (self.jungle.active() && (machine == MachineKind::VarSampler || previous == Some(MachineKind::VarSampler))))
        {
            self.reset_synthesis();
            attack = true;
        } else if gate && machine == MachineKind::FourOpFm && previous != Some(machine) {
            // A legacy machine lock can enter FM without resetting the voice.
            self.decimator = oversample::Decimator4::default();
        }
        self.prev_gate = gate;
        if gate {
            self.active_machine = Some(machine);
            self.note_pitch = pitch;
            self.note_lock = *raw_lock;
        }
        if self.jungle.grain.is_some() && self.active_machine == Some(MachineKind::VarSampler) {
            let settings = control::jungle_overlay_with_morph(self.jungle, lane, &cv.controls, morph);
            let lock = patch.resolve_lock(&self.note_lock);
            let trigger = attack.then(|| if velocity.is_finite() { (velocity / 10.0).clamp(0.0,1.0) } else { 0.0 });
            let pitch_ratio = jungle_sampler::pitch_ratio(v_oct_to_hz(self.note_pitch));
            let memory = extended_sampler.unwrap_or(sample_bank);
            let raw = self.note_lock;
            let sample = self.cz_chip_voice.jungle().step(memory,sample_rate,pitch_ratio,&raw,&lock,sampler_window,gate,trigger,settings);
            return if cv.controls.is_empty() && morph.is_none() { sample } else { sample * control::voice_gain(lane, 0x400, &cv.controls, morph) };
        }
        if !self.legacy_fm && self.active_machine == Some(MachineKind::FourOpFm) {
            // Native OPM owns its amplitude envelope, DAC and reconstruction.
            // Preserve the last note through release; no legacy SVF, gain trim
            // or fourfold oversampling. The rack mixer still owns stereo pan.
            let trigger = attack.then(|| if velocity.is_finite() { (velocity / 10.0).clamp(0.0,1.0) } else { 0.0 });
            let hz=v_oct_to_hz(self.note_pitch);
            // The lane knobs bend the chip patch; each is neutral at its default.
            let lock = lane_knobs::own_knobs(patch, &self.note_lock, MachineKind::FourOpFm);
            let sample = if self.opz_fm {
                let chip = control::opz_overlay_with_morph(self.opz_patch, lane, &cv.controls, morph);
                self.cz_chip_voice.step_opz(hz,sample_rate,gate,trigger,lane_knobs::opz_fm4_knobs(chip, &lock))
            } else {
                let chip = control::opm_overlay_with_morph(self.cz_chip_voice.opm_patch(), lane, &cv.controls, morph);
                self.cz_chip_voice.step_opm(hz,sample_rate,gate,trigger,lane_knobs::opm_fm4_knobs(chip, &lock))
            };
            let sample = match lane_knobs::native_fm_cutoff(lock_param(&lock, 2, 0.5), sample_rate) {
                None => sample,
                Some((g, high)) => {
                    let k = core::f32::consts::SQRT_2;
                    let a1 = 1.0 / (1.0 + g * (g + k));
                    let (a2, v3) = (g * a1, sample - self.ic2eq);
                    let v1 = a1 * self.ic1eq + a2 * v3;
                    let v2 = self.ic2eq + a2 * self.ic1eq + g * a2 * v3;
                    self.ic1eq = 2.0 * v1 - self.ic1eq;
                    self.ic2eq = 2.0 * v2 - self.ic2eq;
                    if high { sample - k * v1 - v2 } else { v2 }
                }
            };
            return if cv.controls.is_empty() && morph.is_none() { sample } else { sample * control::voice_gain(lane, 0x700, &cv.controls, morph) };
        }
        if let Some(active) = self.active_machine.filter(|machine| machine.is_expansion()) {
            let hz = voice::pitch_hz(self.note_pitch);
            let params = voice::controls(
                patch.resolve_lock(&self.note_lock).values,
                &active.spec().params,
            );
            let trigger = attack.then(|| {
                if velocity.is_finite() {
                    (velocity / 10.0).clamp(0.0, 1.0)
                } else {
                    0.0
                }
            });
            return match active {
                MachineKind::CzPhaseDist => {
                    if self.cz_chip {
                        let raw = self.cz_chip_voice.step_cz(hz, sample_rate, gate, trigger, &params, &mut self.rng, calibrated, cz_tone_override);
                        if self.cz_chip_dac == dac::ConverterProfile::Bypass {
                            raw
                        } else {
                            self.cz_chip_dac_stage.step(raw, sample_rate, self.cz_chip_dac, 0.0)
                        }
                    } else {
                        self.cz.step(hz, sample_rate, gate, trigger, &params, &mut self.rng, calibrated)
                    }
                }
                MachineKind::PolivoksSub => {
                    self.pvx
                        .step(hz, sample_rate, trigger, &params, &mut self.rng)
                }
                MachineKind::VastFunSynth => self.vast.step(hz, sample_rate, trigger, &params),
                MachineKind::VastTriple => self.vast_k26.step(hz, sample_rate, gate, trigger, &params),
                MachineKind::ElectroPerc => {
                    let mut params=params;
                    for (k,m) in params.iter_mut().zip(self.lamp_mod){
                        if m!=0. { *k=(*k+m).clamp(0.,1.); }
                    }
                    self.perc.step(self.perc_mode, gate, hz, sample_rate, trigger, bus_word, &params, &mut self.rng, lane, &cv.controls, morph)
                }
                MachineKind::WestCoastLpg => self.west.step(hz, sample_rate, gate, trigger, &params),
                MachineKind::OtisTranswave => {
                    let warm = self.otis_warm_tables;
                    self.otis
                        .step(hz, sample_rate, trigger, &params, calibrated, None, warm)
                }
                MachineKind::OtisTwin => {
                    let mut params = params;
                    if let Some(word) = ot2_frame {
                        params[2] = f32::from(word) / 255.0;
                    }
                    self.otis_twin
                        .step(hz, sample_rate, gate, trigger, &params, calibrated, None)
                }
                MachineKind::ByteBusR2r => {
                    self.bbus.step(hz, sample_rate, gate, trigger, bus_word, &params, !self.bbus_grit)
                }
                MachineKind::Fs77FormantFm if self.oversample => {
                    let rate = sample_rate * oversample::FACTOR as f32;
                    let block = core::array::from_fn(|i| {
                        let trigger = if i == 0 { trigger } else { None };
                        self.fs77.step(hz, rate, gate, trigger, &params, &mut self.rng)
                    });
                    self.decimator.process(block)
                }
                MachineKind::Fs77FormantFm => {
                    self.fs77.step(hz, sample_rate, gate, trigger, &params, &mut self.rng)
                }
                MachineKind::AnalogDrum => {
                    self.analog_drum.step(hz, sample_rate, trigger, &params, &mut self.rng)
                }
                MachineKind::DigitalWave => {
                    self.digital_wave.step(hz, sample_rate, gate, trigger, &params, &mut self.rng)
                }
                MachineKind::FmPercussion => {
                    self.fm_perc.step(hz, sample_rate, trigger, &params, &mut self.rng)
                }
                MachineKind::Ensemble => {
                    self.ensemble.step(hz, sample_rate, gate, trigger, &params, &mut self.rng)
                }
                MachineKind::Bass => {
                    self.bass.step(hz, sample_rate, gate, trigger, &params, &mut self.rng)
                }
                MachineKind::Sid => {
                    self.sid.step(hz, sample_rate, gate, trigger, &params, &mut self.rng)
                }
                // Ion lanes render through the host's storage in render_capture.
                MachineKind::Ion => 0.0,
                MachineKind::PrismHarp => self.cz_chip_voice.prism().step(
                    self.note_pitch, sample_rate, gate, trigger, &params,
                ),
                MachineKind::Gendyn => self.cz_chip_voice.gendyn().step(
                    hz, sample_rate, gate, trigger, &params, bus_word, false,
                ).0,
                MachineKind::DroidFoldedPhase => {
                    self.droid.step(droid::Mode::FoldedPhase, hz, sample_rate, gate, trigger, &params)
                }
                MachineKind::DroidFm => {
                    self.droid.step(droid::Mode::Fm, hz, sample_rate, gate, trigger, &params)
                }
                MachineKind::DroidInharmonic => {
                    self.droid.step(droid::Mode::Inharmonic, hz, sample_rate, gate, trigger, &params)
                }
                MachineKind::DroidPhaseFeedback => {
                    self.droid.step(droid::Mode::PhaseFeedback, hz, sample_rate, gate, trigger, &params)
                }
                MachineKind::DroidResonator | MachineKind::DroidCoupledPhase
                | MachineKind::DroidNeural | MachineKind::DroidRecurrent
                | MachineKind::DroidGranular | MachineKind::DroidImprint => {
                    let Some((part, memory)) = droid_part else { return 0.0; };
                    let params = droid_graph::Params::from_macros(active.droid_source().unwrap(), &params);
                    self.droid_graph.step_host(part, hz, sample_rate, gate, trigger, params, 0.0, 0.0, memory)
                }
                _ => 0.0,
            };
        }

        // An expansion lock can arrive before the gate. Keep the previous
        // legacy note's pitch and locks until the new machine is triggered.
        let machine = if machine.is_expansion() || (!gate && self.jungle.active() && previous == Some(MachineKind::VarSampler)) {
            let Some(previous) = previous else {
                return 0.0;
            };
            pitch = self.note_pitch;
            raw_lock = &self.note_lock;
            previous
        } else {
            machine
        };
        let lock = patch.resolve_lock(raw_lock);
        if attack {
            self.env = (velocity / 10.0).clamp(0.1, 1.0);
            self.pitch_env = 1.0;
            if calibrated && machine == MachineKind::KickDrum {
                // Calibrated voicing restarts the oscillator so every hit has
                // the same attack and polarity, as a triggered drum circuit
                // does. Legacy voicing keeps the free-running phase.
                self.phase = 0.0;
            }
            self.fm.trigger();
            self.sampler.trigger(sample_bank, &lock);
        }
        let dt = 1.0 / sample_rate;
        // The sampler owns its loop/release policy. The original synths
        // keep their timbral decay during the note and fade after gate-off.
        let releasing = release_on_gate_off && !gate && machine != MachineKind::VarSampler;
        let decay_seconds = if releasing {
            NOTE_RELEASE_SECONDS
        } else {
            macro_units::legacy_decay(lock_param(&lock, 0, 0.35))
        };
        let decay_rate = 1.0 - (dt / decay_seconds);
        self.env *= decay_rate;
        if releasing && self.env < 1e-7 {
            self.env = 0.0;
        }
        self.pitch_env *= 1.0 - (dt / 0.022);
        // Held notes keep decaying; flush before the denormal range, where
        // every multiply becomes many times slower.
        if self.env < 1e-20 {
            self.env = 0.0;
        }
        if self.pitch_env < 1e-20 {
            self.pitch_env = 0.0;
        }

        let base_hz = v_oct_to_hz(pitch);
        let freq = match machine {
            MachineKind::KickDrum => {
                48.0 + macro_units::kick_sweep_hz(lock.values[4]) * self.pitch_env
            }
            MachineKind::SubBass => base_hz * 0.5,
            _ => base_hz,
        };
        self.phase = wrap_turns(self.phase + freq * dt);
        let noise = voice::noise(&mut self.rng);

        let raw = match machine {
            MachineKind::KickDrum => {
                let drive = 1.8 + 2.2 * lock_param(&lock, 1, 0.35).clamp(0.0, 1.0);
                fast_tanh(drive * fast_sin_turns(self.phase) * self.env)
            }
            MachineKind::FourOpFm if self.oversample => {
                let rate = sample_rate * oversample::FACTOR as f32;
                let env = self.env;
                let block = core::array::from_fn(|_| {
                    if calibrated {
                        self.fm.step_calibrated(base_hz, rate, env, &lock)
                    } else {
                        self.fm.step_sample(base_hz, rate, env, &lock)
                    }
                });
                self.decimator.process(block)
            }
            MachineKind::FourOpFm => {
                if calibrated {
                    self.fm.step_calibrated(base_hz, sample_rate, self.env, &lock)
                } else {
                    self.fm.step_sample(base_hz, sample_rate, self.env, &lock)
                }
            }
            MachineKind::SubBass => {
                let saw = 2.0 * self.phase - 1.0;
                let drive = 1.6 + (lock.values[1] - 0.5) * 2.0;
                fast_tanh(drive * (0.65 * fast_sin_turns(self.phase) + 0.35 * saw)) * self.env
            }
            MachineKind::NoiseWash => {
                noise * voice::rate_noise(sample_rate) * self.env * (0.55 + (lock.values[1] - 0.5) * 0.70)
            }
            MachineKind::VarSampler => {
                if extended_sampler.is_some() || sampler_window != sampler::SamplerWindow::Off {
                    let memory = extended_sampler.unwrap_or(sample_bank);
                    let gain = attack.then(|| (velocity / 10.0).clamp(0.1, 1.0));
                    let own = lane_knobs::own_knobs(patch, raw_lock, MachineKind::VarSampler);
                    self.extended_sampler.step(memory, base_hz, sample_rate, &lock, &own, gain, gate, sampler_window)
                } else {
                    self.sampler.step_sample_gated(sample_bank, base_hz, sample_rate, &lock, gate) * self.env
                }
            }
            MachineKind::AcidLead => {
                let saw = if self.oversample {
                    2.0 * self.phase - 1.0 - poly_blep(self.phase, (freq * dt).min(0.5))
                } else {
                    2.0 * self.phase - 1.0
                };
                let shaped = if (lock.values[1] - 0.5).abs() < 1e-6 {
                    saw
                } else {
                    fast_tanh((1.0 + lock.values[1] * 2.4) * saw)
                };
                shaped * self.env
            }
            MachineKind::ChordStab => {
                let fifth =
                    fast_sin_turns(self.phase * (1.498_307 + (lock.values[1] - 0.5) * 0.04));
                0.5 * (fast_sin_turns(self.phase) + fifth) * self.env
            }
            _ => 0.0,
        };

        let cutoff = legacy_cutoff_g(machine, lock.values[2], raw_lock.has_param(2), self.env);
        let g = voice::rate_g(cutoff, sample_rate);
        let base_k = if matches!(machine, MachineKind::AcidLead) {
            0.55_f32
        } else {
            0.85_f32
        };
        let k = if matches!(machine, MachineKind::FourOpFm | MachineKind::VarSampler) {
            base_k
        } else {
            (base_k - (lock.values[3] - 0.5) * 0.70).clamp(0.12, 1.40)
        };
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        let a3 = g * a2;
        let v3 = raw - self.ic2eq;
        let v1 = a1 * self.ic1eq + a2 * v3;
        let v2 = self.ic2eq + a2 * self.ic1eq + a3 * v3;
        self.ic1eq = 2.0 * v1 - self.ic1eq;
        self.ic2eq = 2.0 * v2 - self.ic2eq;
        let output = if calibrated {
            v2 * match machine {
                MachineKind::FourOpFm => 1.58,
                MachineKind::SubBass => 1.26,
                MachineKind::NoiseWash => 1.42,
                MachineKind::VarSampler => 0.85,
                MachineKind::AcidLead => 0.56,
                MachineKind::ChordStab => 1.68,
                _ => 1.0,
            }
        } else {
            v2
        };
        if machine == MachineKind::VarSampler && self.jungle.active() && self.active_machine == Some(MachineKind::VarSampler) {
            let settings = control::jungle_overlay_with_morph(self.jungle, lane, &cv.controls, morph);
            let sample = self.cz_chip_voice.jungle().effects(output,sample_rate,jungle_sampler::pitch_ratio(base_hz),settings);
            return if cv.controls.is_empty() && morph.is_none() { sample } else { sample * control::voice_gain(lane, 0x400, &cv.controls, morph) };
        }
        output
    }

    #[inline]
    fn render_capture(
        &mut self,
        cv: &CvFrame,
        lane: usize,
        patch: &LanePatch,
        rate: f32,
        sample_bank: &SampleBank,
        bus_word: Option<u8>,
        calibrated: bool,
        release_on_gate_off: bool,
        samples: &CaptureSamples<'_>,
        routing: &RackRouting,
        routed: &[[f32; 2]; NUM_LANES],
        frame_byte: Option<u8>,
        kit_voice: &mut otis_kit::Voice,
        kit_slots: &[otis_kit::Slot; otis_kit::SLOTS],
        kit_lane: otis_kit::Lane,
        morph: MorphInput<'_>,
        droid_part: Option<&droid_graph::Part>,
        cz_tone_override: Option<(cz_env::CzTonePatch, bool)>,
    ) -> [f32; 2] {
        let input = routing.inputs[lane];
        let gate = cv.gate_v[lane] > 2.5;
        let requested = MachineKind::from_patch_and_lock(patch, &cv.locks[lane]);
        let machine = if gate {
            requested
        } else {
            self.active_machine.unwrap_or(patch.machine)
        };
        if machine == MachineKind::Ion {
            return self.render_ion(cv, lane, patch, rate, samples.ion);
        }
        if machine == MachineKind::Esq1Hybrid {
            return self.render_esq1(cv, lane, patch, rate, bus_word, morph);
        }
        let ot2_frame = samples
            .ot2_frame
            .filter(|&(target, _)| target == lane)
            .map(|(_, word)| word);
        if machine == MachineKind::OtisKit {
            let switching = self.active_machine != Some(machine);
            if switching {
                self.reset_synthesis();
                *kit_voice = otis_kit::Voice::default();
            }
            let attack = gate && (switching || !self.prev_gate || cv.retrigger_mask & (1 << lane) != 0);
            self.prev_gate = gate;
            self.active_machine = Some(machine);
            let Some(memory) = samples.kit else { return [0.0; 2] };
            let params = if attack {
                voice::controls(patch.resolve_lock(&cv.locks[lane]).values, &machine.spec().params)
            } else {
                [0.5; 8]
            };
            let velocity = attack.then(|| (cv.velocity_v[lane] / 10.0).clamp(0.0, 1.0));
            let value = kit_voice.step_stereo(lane, rate, memory, kit_slots, kit_lane, cv.pitch_v[lane], velocity, &params, frame_byte);
            return value.map(|sample| sample * if calibrated { 0.8 } else { 1.0 });
        }
        if self.active_machine == Some(MachineKind::OtisKit) {
            *kit_voice = otis_kit::Voice::default();
        }
        if input == LaneInput::Instrument {
            return [self.render(
                cv,
                lane,
                patch,
                rate,
                sample_bank,
                samples.extended_sampler,
                samples.sampler_window,
                bus_word,
                calibrated,
                release_on_gate_off,
                ot2_frame,
                morph,
                droid_part.map(|part| (part, samples.droid_memory)),
                cz_tone_override,
            ); 2];
        }
        let sampled = matches!(
            machine,
            MachineKind::VarSampler
                | MachineKind::OtisTranswave
                | MachineKind::OtisTwin
                | MachineKind::VastFunSynth
        );
        let through = match input {
            LaneInput::Lane(source) if machine == MachineKind::VastFunSynth => {
                Some(usize::from(source))
            }
            _ => None,
        };
        let captured = input == LaneInput::Capture && sampled;
        if !captured && through.is_none() {
            self.capture.finish();
            return [self.render(
                cv,
                lane,
                patch,
                rate,
                sample_bank,
                samples.extended_sampler,
                samples.sampler_window,
                bus_word,
                calibrated,
                release_on_gate_off,
                ot2_frame,
                morph,
                droid_part.map(|part| (part, samples.droid_memory)),
                cz_tone_override,
            ); 2];
        }

        let switching = self.active_machine != Some(machine);
        if switching {
            self.reset_synthesis();
        }
        let attack = gate && (!self.prev_gate || cv.retrigger_mask & (1 << lane) != 0);
        self.prev_gate = gate;
        self.active_machine = Some(machine);
        if gate {
            self.note_pitch = cv.pitch_v[lane];
            self.note_lock = cv.locks[lane];
        }
        let trigger = attack.then(|| {
            let velocity = cv.velocity_v[lane] / 10.0;
            if velocity.is_finite() {
                velocity.clamp(0.0, 1.0)
            } else {
                0.0
            }
        });
        let hz = voice::pitch_hz(self.note_pitch);
        if let Some(velocity) = trigger.filter(|_| captured) {
            self.capture.trigger(
                samples.current,
                routing.region,
                usize::from(routing.frame_size),
            );
            self.capture_gain = velocity;
        }
        let take = samples.get(self.capture.generation());
        if machine == MachineKind::VarSampler {
            return take.map_or([0.0; 2], |take| {
                let gain = self.capture_gain * if calibrated { 0.85 } else { 1.0 };
                self.capture
                    .step(take, hz / sampler::C4_HZ, rate, gate)
                    .map(|sample| sample * gain)
            });
        }
        let parameters = voice::controls(
            patch.resolve_lock(&self.note_lock).values,
            &machine.spec().params,
        );
        let mono = |pair: [f32; 2]| 0.5 * (pair[0] + pair[1]);
        match machine {
            MachineKind::VastFunSynth => {
                let input = if let Some(source) = through {
                    vast::Input::Through(mono(routed[source]))
                } else {
                    let pair = take.map_or([0.0; 2], |take| {
                        self.capture.step(take, hz / sampler::C4_HZ, rate, gate)
                    });
                    vast::Input::Gated(mono(pair))
                };
                [self.vast.step_input(hz, rate, trigger, &parameters, input); 2]
            }
            MachineKind::OtisTranswave | MachineKind::OtisTwin => {
                let source = take.map(|take| {
                    let bus = if routing.frame_bytebus {
                        frame_byte
                    } else {
                        None
                    };
                    let bus = if machine == MachineKind::OtisTwin {
                        ot2_frame.or(bus)
                    } else {
                        bus
                    };
                    self.capture.frames(take, bus)
                });
                if source.is_none() {
                    return [0.0; 2];
                }
                let signal = if machine == MachineKind::OtisTranswave {
                    let signal = self
                        .otis
                        .step(hz, rate, trigger, &parameters, calibrated, source, self.otis_warm_tables);
                    if self.otis.is_silent() {
                        self.capture.finish();
                    }
                    signal
                } else {
                    let signal = self.otis_twin.step(
                        hz,
                        rate,
                        gate,
                        trigger,
                        &parameters,
                        calibrated,
                        source,
                    );
                    if self.otis_twin.is_silent() {
                        self.capture.finish();
                    }
                    signal
                };
                [signal; 2]
            }
            _ => [0.0; 2],
        }
    }
}

/// Optional voice storage provided by the host before entering its audio callback.
#[derive(Default)]
pub struct ReleaseTails {
    voices: [VoiceState; NUM_LANES],
    // Used only when a retired graph voice belongs to a different engine.
    // Tails of the current graph engine borrow the live lane part instead.
    droid_parts: [droid_graph::Part; NUM_LANES],
    cv: CvFrame,
    primary_cv: CvFrame,
    // One held control context per retired voice; keep this optional memory
    // in host-provided tail storage, outside SynthRack's fixed stack budget.
    controls: [leviathan_core::control::ControlFrame; NUM_LANES],
    primary_controls: [leviathan_core::control::ControlFrame; NUM_LANES],
    mask: u8,
    epoch: u64,
}

impl ReleaseTails {
    /// Initialize each retired voice directly in host-owned storage.
    pub fn init(slot: &mut core::mem::MaybeUninit<Self>) -> &mut Self {
        init_fields!(slot, Self {
            voices => |slot| init::array(slot, |_| VoiceState::default()),
            droid_parts => |slot| init::array(slot, |_| Default::default()),
            cv: CvFrame::default(),
            primary_cv: CvFrame::default(),
            controls => |slot| init::array(slot, |_| Default::default()),
            primary_controls => |slot| init::array(slot, |_| Default::default()),
            mask: 0,
            epoch: 0,
        })
    }
}

/// Borrow the tail pool regardless of whether the host stores it inline or boxed.
pub trait TailStorage {
    fn tails_mut(&self) -> core::cell::RefMut<'_, ReleaseTails>;
}

impl<T: core::borrow::BorrowMut<ReleaseTails>> TailStorage for core::cell::RefCell<T> {
    fn tails_mut(&self) -> core::cell::RefMut<'_, ReleaseTails> {
        core::cell::RefMut::map(self.borrow_mut(), |pool| pool.borrow_mut())
    }
}

/// Stereo signals from the most recent mixer pass.
#[derive(Clone, Copy, Default)]
pub struct MixTaps {
    pub lanes: [[f32; 2]; NUM_LANES],
    pub lane_gain_reduction_db: [f32; NUM_LANES],
    /// Linear peak of each compressor's stereo-linked detector on this frame.
    pub lane_compressor_input_peak: [f32; NUM_LANES],
    pub fx_return: [f32; 2],
    pub aux_return: [f32; 2],
    pub master: [f32; 2],
}

pub struct SynthRack {
    muse: muse::Rack,
    live: [[f32;2];NUM_LANES],
    live_mask: u8,
    replace_mask: u8,
    mixer_eq: eq::MixerEq,
    mixer_drive: drive::MixerDrive,
    lane_drive: [drive::Drive; NUM_LANES],
    lane_eq: [eq::EqProcessor; NUM_LANES],
    lane_dynamics: [lane_dynamics::LaneDynamicsProcessor; NUM_LANES],
    mix_taps: Option<MixTaps>,
    sample_rate: f32,
    voices: [VoiceState; NUM_LANES],
    droid_parts: [droid_graph::Part; NUM_LANES],
    audible_mask: u8,
    /// Lanes retriggered from outside the score, for the patch host.
    host_retriggers: u8,
    channels: [LaneChannel; NUM_LANES],
    lane_slew: f32,
    master: MasterBus,
    pub sample_bank: SampleBank,
    pub counter: ByteBusCounter,
    lane_patches: [LanePatch; NUM_LANES],
    voice_calibration: bool,
    note_release_lanes: u8,
    sweeps: [Option<LaneSweep>; NUM_LANES],
    sweep_state: [sweep::SweepState; NUM_LANES],
    spill_lanes: u8,
    spill_epoch: u64,
    splice_lanes: [splice_insert::LaneSplice; NUM_LANES],
    splice_epochs: [u64; NUM_LANES],
    splice_note_cvs: [Option<f32>; NUM_LANES],
    bbus_grit_lanes: u8,
    alias_grit_lanes: u8,
    cz_chip_lanes: u8,
    legacy_fm_lanes: u8,
    opz_fm_lanes: u8,
    cz_chip_dac: dac::ConverterProfile,
    otis_warm_tables: bool,
    routing: RackRouting,
    render_order: [usize; NUM_LANES],
    byte_register: byte_route::Register,
    routed_byte: Option<u8>,
    kit_slots: [otis_kit::Slot; otis_kit::SLOTS],
    kit_voices: [otis_kit::Voice; NUM_LANES],
    kit_lanes: [otis_kit::Lane; NUM_LANES],
    kit_bytebus: bool,
    lane_inserts: [LaneInsert; NUM_LANES],
    insert_fx: [lane_fx::InsertFx; NUM_LANES],
}

// Leave stack headroom for worker initialization and Windows test threads.
// Bound the eight voices and independent stereo insert histories to 360 KiB.
const _: () = assert!(core::mem::size_of::<SynthRack>() < 360 * 1024);

impl SynthRack {
    /// Shared authored ESQ-1 registers; edits preserve running voice histories.
    pub fn set_esq1(&mut self, patch: esq1::Esq1Patch, macro_depth: f32) -> bool {
        if !patch.is_valid() || !(0.0..=1.0).contains(&macro_depth) { return false; }
        for voice in &mut self.voices {
            voice.esq1_patch = patch;
            voice.esq1_macro_depth = macro_depth;
        }
        true
    }

    /// Wheel, pedal and pressure source levels; physical MIDI is not implied.
    pub fn set_esq1_performance(&mut self, values: [f32; 3]) -> bool {
        if !values.iter().all(|value| (0.0..=1.0).contains(value)) { return false; }
        for voice in &mut self.voices { voice.esq1_performance = values; }
        true
    }

    pub fn set_mixer_eq(&mut self, settings: eq::MixerEq) {
        self.mixer_eq = settings;
    }

    pub fn set_mixer_drive(&mut self, settings: drive::MixerDrive) {
        self.mixer_drive = settings;
    }

    pub fn set_lane_dynamics(&mut self, lane: usize, settings: lane_dynamics::LaneDynamics) {
        if let Some(processor) = self.lane_dynamics.get_mut(lane).filter(|_| settings.is_valid(lane)) {
            processor.configure(settings, self.sample_rate);
        }
    }

    pub fn set_all_lane_dynamics(&mut self, settings: [lane_dynamics::LaneDynamics; NUM_LANES]) {
        for (lane, settings) in settings.into_iter().enumerate() {
            self.set_lane_dynamics(lane, settings);
        }
    }

    pub fn enable_mix_taps(&mut self, enabled: bool) {
        if enabled != self.mix_taps.is_some() {
            self.mix_taps = enabled.then(MixTaps::default);
        }
    }

    pub fn mix_taps(&self) -> Option<MixTaps> {
        self.mix_taps
    }

    pub fn new(sample_rate: f32) -> Self {
        let mut rack = core::mem::MaybeUninit::uninit();
        Self::init(&mut rack, sample_rate);
        // SAFETY: init has initialized the entire rack.
        unsafe { rack.assume_init() }
    }

    /// Build the rack in caller-owned storage, which may be on the heap.
    pub fn init(slot: &mut core::mem::MaybeUninit<Self>, sample_rate: f32) -> &mut Self {
        let sample_rate = sample_rate.max(8_000.0);
        init_fields!(slot, Self {
            muse: Default::default(),
            sample_rate: sample_rate,
            voices => |slot| init::array(slot, |lane| {
                Self::fresh_voice(lane, ALL_LANES_AUDIBLE, DEFAULT_LANE_CHANNELS[lane])
            }),
            droid_parts: Default::default(),
            audible_mask: ALL_LANES_AUDIBLE,
            host_retriggers: 0,
            live: [[0.;2];NUM_LANES],
            live_mask: 0,
            replace_mask: 0,
            channels: DEFAULT_LANE_CHANNELS,
            lane_slew: 1.0 / (1.0 + sample_rate * 0.004),
            master => |slot| MasterBus::init(slot, sample_rate),
            sample_bank => SampleBank::init,
            counter: ByteBusCounter::default(),
            lane_patches: DEFAULT_LANE_PATCHES,
            voice_calibration: false,
            note_release_lanes: ALL_LANES_AUDIBLE,
            sweeps: [None; NUM_LANES],
            sweep_state: Default::default(),
            spill_lanes: 0,
            spill_epoch: 0,
            splice_lanes: [splice_insert::LaneSplice::default(); NUM_LANES],
            splice_epochs: [0; NUM_LANES],
            splice_note_cvs: [None; NUM_LANES],
            bbus_grit_lanes: 0,
            alias_grit_lanes: 0,
            cz_chip_lanes: 0,
            legacy_fm_lanes: 0,
            opz_fm_lanes: 0,
            cz_chip_dac: dac::ConverterProfile::Bypass,
            otis_warm_tables: true,
            routing: RackRouting::default(),
            render_order: core::array::from_fn(|lane| lane),
            byte_register: byte_route::Register::default(),
            routed_byte: None,
            kit_slots: [otis_kit::Slot::default(); otis_kit::SLOTS],
            kit_voices: Default::default(),
            kit_lanes: [otis_kit::Lane::default(); NUM_LANES],
            kit_bytebus: false,
            lane_inserts: [LaneInsert::default(); NUM_LANES],
            mixer_eq: Default::default(),
            lane_eq: Default::default(),
            lane_dynamics => |slot| init::array(slot, |_| Default::default()),
            mixer_drive: Default::default(),
            lane_drive: Default::default(),
            mix_taps: None,
            insert_fx: Default::default(),
        })
    }
    pub fn lane_patches(&self) -> &[LanePatch; NUM_LANES] {
        &self.lane_patches
    }

    pub fn lane_patch(&self, lane: usize) -> LanePatch {
        self.lane_patches[lane.min(NUM_LANES - 1)]
    }

    pub fn set_lane_patch(&mut self, lane: usize, patch: LanePatch) {
        if lane < NUM_LANES {
            let clean = patch.sanitized();
            if self.lane_patches[lane].machine != clean.machine {
                self.voices[lane].reset_synthesis();
                self.droid_parts[lane] = droid_graph::Part::default();
            }
            self.lane_patches[lane] = clean;
        }
    }

    pub fn set_lane_patches(&mut self, patches: [LanePatch; NUM_LANES]) {
        for (lane, patch) in patches.into_iter().enumerate() {
            self.set_lane_patch(lane, patch);
        }
    }

    pub fn set_lane_insert(&mut self, lane: usize, insert: LaneInsert) {
        if lane < NUM_LANES {
            self.lane_inserts[lane] = insert.sanitized();
        }
    }

    pub fn set_lane_inserts(&mut self, inserts: [LaneInsert; NUM_LANES]) {
        for (lane, insert) in inserts.into_iter().enumerate() {
            self.lane_inserts[lane] = insert.sanitized();
        }
    }

    pub fn lane_inserts(&self) -> &[LaneInsert; NUM_LANES] {
        &self.lane_inserts
    }

    fn fresh_voice(lane: usize, audible_mask: u8, channel: LaneChannel) -> VoiceState {
        let mut voice = VoiceState::default();
        voice.rng ^= (lane as u32 + 1).wrapping_mul(0x85eb_ca6b);
        voice.output_gain = lane_target(audible_mask, lane);
        voice.channel = channel;
        voice
    }

    pub fn set_muse(&mut self, config:muse::Config) {
        self.muse.apply(config,self.sample_rate);
    }
    pub fn muse_lights(&self)->u64 {self.muse.lights}
    pub fn reset_voices(&mut self) {
        self.muse.reset();
        self.lane_eq = Default::default();
        for processor in &mut self.lane_dynamics {
            processor.reset();
        }
        self.lane_drive = Default::default();
        self.droid_parts = Default::default();
        for (lane, voice) in self.voices.iter_mut().enumerate() {
            let tone = voice.cz_chip_voice.tone();
            let opm = voice.cz_chip_voice.opm_patch();
            let jungle = voice.jungle;
            let opz = voice.opz_patch;
            let perc_mode = voice.perc_mode;
            let esq1_patch = voice.esq1_patch;
            let esq1_macro_depth = voice.esq1_macro_depth;
            let esq1_performance = voice.esq1_performance;
            *voice = Self::fresh_voice(lane, self.audible_mask, self.channels[lane]);
            voice.cz_chip_voice.set_tone(tone);
            voice.cz_chip_voice.set_opm_patch(opm);
            voice.jungle = jungle;
            voice.opz_patch = opz;
            voice.perc_mode = perc_mode;
            voice.perc.reset_for_mode(perc_mode);
            voice.esq1_patch = esq1_patch;
            voice.esq1_macro_depth = esq1_macro_depth;
            voice.esq1_performance = esq1_performance;
        }
        self.apply_lane_flags();
        self.counter = ByteBusCounter::default();
        self.sweep_state = Default::default();
        self.spill_epoch = self.spill_epoch.wrapping_add(1);
        for epoch in &mut self.splice_epochs { *epoch = epoch.wrapping_add(1); }
        self.splice_note_cvs = [None; NUM_LANES];
        self.kit_voices = Default::default();
        self.insert_fx = Default::default();
    }

    /// Opt-in bank-sampler processing; default is exactly the classic path.
    /// Restart a held sampler note on a configuration change. Other voices
    /// and their chip patches are not reset.
    pub fn set_jungle_lane(&mut self, lane:usize, settings:jungle_sampler::JungleLane) -> bool {
        if lane>=NUM_LANES || !settings.is_valid(){return false;}
        let v=&mut self.voices[lane];
        if v.jungle!=settings{
            v.jungle=settings;
            if v.active_machine==Some(MachineKind::VarSampler){v.reset_synthesis();}
        }
        true
    }
    pub fn jungle_lane(&self,lane:usize)->Option<jungle_sampler::JungleLane>{
        self.voices.get(lane).map(|v|v.jungle)
    }
    /// Explicit insert: applies after voice and release-tail sum and before
    /// lane pan, sends, capture taps and downstream routing.
    pub fn set_lane_splice(&mut self,lane:usize,settings:splice_insert::LaneSplice)->bool{
        if lane>=NUM_LANES||!settings.is_valid(){return false;}
        let old=self.splice_lanes[lane];
        if old.enabled!=settings.enabled||old.cycle_ms!=settings.cycle_ms{
            self.splice_epochs[lane]=self.splice_epochs[lane].wrapping_add(1);
        }
        self.splice_lanes[lane]=settings;
        true
    }
    pub fn lane_splice(&self,lane:usize)->Option<splice_insert::LaneSplice>{
        self.splice_lanes.get(lane).copied()
    }
    pub fn set_release_spillover(&mut self, lanes: u8) {
        if self.spill_lanes != lanes {
            self.spill_lanes = lanes;
            self.spill_epoch = self.spill_epoch.wrapping_add(1);
        }
    }

    pub fn set_lane_sweeps(&mut self, sweeps: [Option<LaneSweep>; NUM_LANES]) {
        for (lane, sweep) in sweeps.into_iter().enumerate() {
            let sweep = sweep.filter(|sweep| sweep.is_valid());
            if sweep != self.sweeps[lane] {
                self.sweeps[lane] = sweep;
                self.sweep_state[lane] = sweep::SweepState::default();
            }
        }
    }

    pub fn set_routing(&mut self, routing: RackRouting) -> bool {
        let Some(order) = routing.render_order() else {
            return false;
        };
        for (lane, voice) in self.voices.iter_mut().enumerate() {
            if self.routing.inputs[lane] != routing.inputs[lane] {
                voice.reset_synthesis();
                self.droid_parts[lane] = droid_graph::Part::default();
                self.kit_voices[lane] = otis_kit::Voice::default();
                self.spill_epoch = self.spill_epoch.wrapping_add(1);
                self.splice_epochs[lane] = self.splice_epochs[lane].wrapping_add(1);
                self.splice_note_cvs[lane] = None;
            }
        }
        let was_clocked = self.routing.bytebus.enabled || self.routing.frame_bytebus || self.kit_bytebus;
        let clocked = routing.bytebus.enabled || routing.frame_bytebus || self.kit_bytebus;
        self.routing = routing;
        self.render_order = order;
        if was_clocked != clocked {
            self.reset_byte_route();
        }
        true
    }

    pub fn reset_byte_route(&mut self) {
        self.byte_register = byte_route::Register::default();
        self.byte_register.reset(self.routing.bytebus.reset_word);
        self.routed_byte = None;
    }

    pub fn reset_transport_clocks(&mut self) {
        self.reset_byte_route();
        self.master.reset_echo_clock();
    }

    pub fn routed_byte(&self) -> Option<u8> {
        self.routed_byte
    }

    pub fn set_kit_controls(
        &mut self,
        slots: [otis_kit::Slot; otis_kit::SLOTS],
        lanes: [otis_kit::Lane; NUM_LANES],
    ) {
        if slots.iter().all(|slot| slot.is_valid()) && lanes.iter().all(|lane| lane.clock < 3) {
            self.kit_slots = slots;
            self.kit_lanes = lanes;
            let bytebus = lanes.iter().any(|lane| lane.bytebus);
            if self.kit_bytebus != bytebus && !self.routing.bytebus.enabled && !self.routing.frame_bytebus {
                self.reset_byte_route();
            }
            self.kit_bytebus = bytebus;
        }
    }

    pub fn kit_sounding(&self) -> [u16; NUM_LANES] {
        self.kit_voices.each_ref().map(otis_kit::Voice::sounding)
    }

    pub fn kit_generations(&self) -> [[[Option<u64>; 2]; otis_kit::SLOTS]; NUM_LANES] {
        self.kit_voices.each_ref().map(otis_kit::Voice::generations)
    }

    pub fn capture_generations(&self) -> [Option<u64>; NUM_LANES] {
        self.voices
            .each_ref()
            .map(|voice| voice.capture.generation())
    }

    pub fn set_voice_calibration(&mut self, enabled: bool) {
        if self.voice_calibration != enabled {
            self.voice_calibration = enabled;
            self.reset_voices();
        }
    }

    /// Select the lanes where gate-off releases the original synth envelopes.
    /// Select the lanes where BBUS free-runs its register across note cycles
    /// (the original, grittier sound). Other lanes restart it every cycle.
    pub fn set_bbus_grit_lanes(&mut self, lanes: u8) {
        self.bbus_grit_lanes = lanes & ALL_LANES_AUDIBLE;
        self.apply_lane_flags();
    }

    pub fn bbus_grit_lanes(&self) -> u8 {
        self.bbus_grit_lanes
    }

    /// Let OTIS TableSel reach the warm twin tables. Off maps it over the four
    /// bright tables only, as in projects made before the warm tables.
    pub fn set_otis_warm_tables(&mut self, enabled: bool) {
        self.otis_warm_tables = enabled;
        self.apply_lane_flags();
    }

    /// Select the lanes that keep the original single-rate FS77 / 4-Op FM /
    /// Acid rendering (grit). Other lanes oversample.
    pub fn set_alias_grit_lanes(&mut self, lanes: u8) {
        self.alias_grit_lanes = lanes & ALL_LANES_AUDIBLE;
        self.apply_lane_flags();
    }

    pub fn alias_grit_lanes(&self) -> u8 {
        self.alias_grit_lanes
    }

    /// Opt in to native 40 kHz integer CZPD rendering on selected lanes.
    /// Changing modes resets the CZ voice and retriggers a held CZ note on
    /// the next render; it is not a seamless crossfade.
    pub fn set_cz_chip_lanes(&mut self, lanes: u8) {
        self.cz_chip_lanes = lanes & ALL_LANES_AUDIBLE;
        self.apply_lane_flags();
    }

    pub fn cz_chip_lanes(&self) -> u8 {
        self.cz_chip_lanes
    }

    /// Optional host-rate converter coloration for integer CZPD lanes.
    pub fn set_cz_chip_dac(&mut self, profile: dac::ConverterProfile) {
        self.cz_chip_dac = profile;
        self.apply_lane_flags();
    }

    pub fn cz_chip_dac(&self) -> dac::ConverterProfile {
        self.cz_chip_dac
    }

    /// Select an explicit eight-stage tone. None restores the reviewed macro chip voice.
    /// A tone is retained across voice resets, but is not serialized by the rack.
    /// Selecting a tone enables chip mode and retriggers an active held CZ note.
    pub fn set_cz_lane_tone(&mut self, lane: usize, tone: Option<cz_env::CzTonePatch>) {
        if lane >= NUM_LANES { return; }
        let enabled = tone.is_some() || self.cz_chip_lanes & (1 << lane) != 0;
        self.set_cz_lane_config(lane, enabled, tone);
    }

    /// Install the tone and chip flag together, without temporarily switching
    /// disabled lanes to chip mode during a project or editor update.
    pub fn set_cz_lane_config(&mut self, lane: usize, enabled: bool, tone: Option<cz_env::CzTonePatch>) {
        if lane >= NUM_LANES { return; }
        let voice = &mut self.voices[lane];
        if voice.cz_chip_voice.tone() != tone {
            voice.cz_chip_voice.set_tone(tone);
            voice.cz_chip_dac_stage = dac::DacStage::default();
            if voice.cz_chip && voice.active_machine == Some(MachineKind::CzPhaseDist) { voice.prev_gate = false; }
        }
        if enabled { self.cz_chip_lanes |= 1 << lane; } else { self.cz_chip_lanes &= !(1 << lane); }
        self.apply_lane_flags();
    }

    pub fn cz_lane_tone(&self, lane: usize) -> Option<cz_env::CzTonePatch> {
        self.voices.get(lane).and_then(|voice| voice.cz_chip_voice.tone())
    }

    pub fn load_cz_lane_sysex(&mut self, lane: usize, sysex: &[u8]) -> Result<(), cz_env::CzSysexError> {
        if lane >= NUM_LANES { return Err(cz_env::CzSysexError::InvalidLane); }
        let tone = cz_env::CzTonePatch::from_sysex(sysex)?;
        self.set_cz_lane_tone(lane, Some(tone));
        Ok(())
    }

    /// Compatibility API: explicitly selects legacy FM4 or OPM, retaining
    /// any saved OPZ tone for later use.
    pub fn set_fm_lane_config(&mut self,lane:usize,legacy:bool,patch:ym2151::OpmChannelPatch) {
        if let Some(opz)=self.opz_lane_patch(lane) {
            self.set_fm_backends(lane,legacy,false,patch,opz);
        }
    }

    /// Apply the backend and both independent register patches atomically.
    /// Dormant patch edits do not reset an unrelated playing instrument.
    pub fn set_fm_backends(&mut self,lane:usize,legacy:bool,opz:bool,
        opm_patch:ym2151::OpmChannelPatch,opz_patch:ym2414::OpzChannelPatch)->bool {
        if lane>=NUM_LANES || (legacy&&opz) || !opm_patch.is_valid() || !opz_patch.is_valid(){return false;}
        let voice=&mut self.voices[lane];
        let changed=voice.legacy_fm!=legacy || voice.opz_fm!=opz
            || (!legacy&&!opz&&voice.cz_chip_voice.opm_patch()!=opm_patch)
            || (opz&&voice.opz_patch!=opz_patch);
        voice.cz_chip_voice.set_opm_patch(opm_patch);
        voice.opz_patch=opz_patch;
        if legacy{self.legacy_fm_lanes|=1<<lane;}else{self.legacy_fm_lanes&=!(1<<lane);}
        if opz{self.opz_fm_lanes|=1<<lane;}else{self.opz_fm_lanes&=!(1<<lane);}
        voice.legacy_fm=legacy;
        voice.opz_fm=opz;
        if changed&&voice.active_machine==Some(MachineKind::FourOpFm){voice.reset_synthesis();}
        true
    }
    pub fn opz_lane_patch(&self,lane:usize)->Option<ym2414::OpzChannelPatch>{
        self.voices.get(lane).map(|v|v.opz_patch)
    }
    pub fn opz_fm_lanes(&self)->u8{self.opz_fm_lanes}

    pub fn fm_lane_patch(&self, lane:usize) -> Option<ym2151::OpmChannelPatch> {
        self.voices.get(lane).map(|v| v.cz_chip_voice.opm_patch())
    }

    pub fn set_perc_lane_mode(&mut self, lane: usize, mode: PercLaneMode) -> bool {
        if lane >= NUM_LANES || !mode.is_valid() {
            return false;
        }
        let clean = mode.sanitized();
        let voice = &mut self.voices[lane];
        if voice.perc_mode != clean {
            let mode_disc_changed = core::mem::discriminant(&voice.perc_mode) != core::mem::discriminant(&clean);
            voice.perc_mode = clean;
            if mode_disc_changed {
                voice.perc.reset_for_mode(clean);
                if voice.active_machine == Some(MachineKind::ElectroPerc) {
                    voice.prev_gate = false;
                }
            }
        }
        true
    }

    pub fn perc_lane_mode(&self, lane: usize) -> Option<PercLaneMode> {
        self.voices.get(lane).map(|v| v.perc_mode)
    }

    pub fn legacy_fm_lanes(&self) -> u8 { self.legacy_fm_lanes }

    fn apply_lane_flags(&mut self) {
        for (lane, voice) in self.voices.iter_mut().enumerate() {
            voice.legacy_fm = self.legacy_fm_lanes & (1 << lane) != 0;
            voice.opz_fm = self.opz_fm_lanes & (1 << lane) != 0;
            let oversample = self.alias_grit_lanes & (1 << lane) == 0;
            if voice.oversample != oversample {
                voice.decimator = oversample::Decimator4::default();
                voice.oversample = oversample;
            }
            let cz_chip = self.cz_chip_lanes & (1 << lane) != 0;
            if voice.cz_chip != cz_chip {
                voice.cz = cz::Voice::default();
                voice.cz_chip_voice.reset_cz();
                voice.cz_chip_dac_stage = dac::DacStage::default();
                voice.cz_chip = cz_chip;
                if voice.active_machine == Some(MachineKind::CzPhaseDist) {
                    // The destination voice has no velocity/envelope yet.
                    // Force a fresh trigger if the gate is still high.
                    voice.prev_gate = false;
                }
            }
            if voice.cz_chip_dac != self.cz_chip_dac {
                voice.cz_chip_dac_stage = dac::DacStage::default();
                voice.cz_chip_dac = self.cz_chip_dac;
            }
            voice.bbus_grit = self.bbus_grit_lanes & (1 << lane) != 0;
            voice.otis_warm_tables = self.otis_warm_tables;
        }
    }

    pub fn set_note_release_lanes(&mut self, lanes: u8) {
        self.note_release_lanes = lanes & ALL_LANES_AUDIBLE;
    }

    /// Stereo source injection before sweeps, splice, patchbay and lane inserts.
    pub fn set_live_returns(&mut self, frame:[[f32;2];NUM_LANES], mask:u8, replace:u8) {
        self.live=frame;
        self.live_mask=mask;
        self.replace_mask=replace & mask;
    }

    pub fn set_lane_audible_mask(&mut self, mask: u8) {
        self.audible_mask = mask & ALL_LANES_AUDIBLE;
    }

    pub fn set_lane_channels(&mut self, channels: [LaneChannel; NUM_LANES]) {
        if channels.iter().all(|channel| channel.is_valid()) {
            self.channels = channels;
        }
    }

    pub fn set_master_send(&mut self, send: f32) {
        self.master.set_send(send);
    }

    pub fn set_delay_mode(&mut self, mode: DelayMode) {
        self.master.set_delay_mode(mode);
    }

    pub fn set_bender_params(&mut self, params: BenderParams) {
        self.master.set_bender_params(params);
    }

    pub fn set_echo_params(&mut self, params: echo::Params) {
        self.master.set_echo_params(params);
    }

    pub fn set_tempo(&mut self, bpm: f64) {
        self.master.set_tempo(bpm);
    }

    pub fn echo_timing(&self) -> echo::Timing {
        self.master.echo_timing()
    }

    pub fn reset_master(&mut self, send: f32) {
        self.master.reset(send);
    }

    pub fn set_mix_buses(&mut self, settings: buses::Settings) {
        self.master.buses.set(settings, self.sample_rate);
    }

    /// Clear only the convolution return inserts when swapping the host kernel.
    pub fn clear_convolution_return(&mut self) { self.master.buses.clear_ir(); }

    pub fn bus_peaks(&self) -> buses::Levels { self.master.buses.peaks }

    pub fn bus_outputs(&self) -> (buses::Frame, buses::Levels) {
        (self.master.buses.direct, self.master.buses.outputs)
    }

    pub fn master_peaks(&self) -> MasterPeaks {
        self.master.peaks
    }

    pub fn clear_master_peaks(&mut self) {
        self.master.peaks = MasterPeaks::default();
        self.master.buses.peaks = Default::default();
    }

    pub fn retrigger_gates(&mut self) {
        self.retrigger_lanes(u8::MAX);
    }

    pub fn retrigger_lanes(&mut self, lanes: u8) {
        self.host_retriggers |= lanes;
        for (lane, voice) in self.voices.iter_mut().enumerate() {
            if lanes & (1 << lane) != 0 {
                voice.prev_gate = false;
            }
        }
    }

    #[inline]
    pub fn render_stereo(&mut self, cv: &CvFrame) -> (f32, f32) {
        self.render_mix(
            cv,
            None,
            None,
            bbus::tracker_word(cv),
            &CaptureSamples::default(),
            None,
            &mut [],
            None,
        )
        .0
    }

    /// Renders with an already decoded external ByteBus word. Use
    /// `ByteBusReceiver` for raw clocked voltages and `None` for standalone.
    pub fn render_stereo_with_bytebus(&mut self, cv: &CvFrame, word: Option<u8>) -> (f32, f32) {
        self.render_mix(cv, None, None, word, &CaptureSamples::default(), None, &mut [], None)
            .0
    }

    /// Renders the master and taps each lane after gain and pan, before the master bus.
    #[inline]
    pub fn render_stereo_with_stems(
        &mut self,
        cv: &CvFrame,
        stems: &mut [[f32; 2]; NUM_LANES],
    ) -> (f32, f32) {
        self.render_mix(
            cv,
            Some(stems),
            None,
            bbus::tracker_word(cv),
            &CaptureSamples::default(),
            None,
            &mut [],
            None,
        )
        .0
    }

    /// Includes each lane's own contribution to the delay in its stem.
    pub fn render_stereo_with_wet_stems(
        &mut self,
        cv: &CvFrame,
        stems: &mut [[f32; 2]; NUM_LANES],
        delays: &mut [StereoDelay; NUM_LANES],
    ) -> (f32, f32) {
        self.render_stereo_with_fx_stems(cv, stems, delays).0
    }

    /// Renders the master, each lane's own delay contribution, and the shared
    /// BEND return as a separate stereo stem tapped before the master limiter.
    pub fn render_stereo_with_fx_stems(
        &mut self,
        cv: &CvFrame,
        stems: &mut [[f32; 2]; NUM_LANES],
        delays: &mut [StereoDelay; NUM_LANES],
    ) -> ((f32, f32), [f32; 2]) {
        let (master, wet, _) = self.render_mix(
            cv,
            Some(stems),
            Some(delays),
            bbus::tracker_word(cv),
            &CaptureSamples::default(),
            None,
            &mut [],
            None,
        );
        (master, wet)
    }

    /// Render a live sample with an optional capture tap from the same mixer pass.
    pub fn render_session(
        &mut self,
        cv: &CvFrame,
        samples: &CaptureSamples<'_>,
        tap: Option<CaptureTap>,
    ) -> ((f32, f32), [f32; 2]) {
        self.render_session_with_echo(cv, samples, tap, &mut [])
    }

    pub fn render_session_with_echo(
        &mut self,
        cv: &CvFrame,
        samples: &CaptureSamples<'_>,
        tap: Option<CaptureTap>,
        echo_storage: &mut [[f32; 2]],
    ) -> ((f32, f32), [f32; 2]) {
        self.render_session_with_echo_and_morph(cv, samples, tap, echo_storage, None)
    }

    pub fn render_session_with_echo_and_morph(
        &mut self,
        cv: &CvFrame,
        samples: &CaptureSamples<'_>,
        tap: Option<CaptureTap>,
        echo_storage: &mut [[f32; 2]],
        morph: MorphInput<'_>,
    ) -> ((f32, f32), [f32; 2]) {
        let (master, _, sample) =
            self.render_mix(cv, None, None, bbus::tracker_word(cv), samples, tap, echo_storage, morph);
        (master, sample)
    }

    /// Render with a performance morph overlay. `morph = Some((&bank, m))`
    /// blends the active snapshot pair across lane macros, mixer channels and
    /// lane inserts before the voice renders.
    pub fn render_session_with_morph(
        &mut self,
        cv: &CvFrame,
        samples: &CaptureSamples<'_>,
        tap: Option<CaptureTap>,
        morph: MorphInput<'_>,
    ) -> ((f32, f32), [f32; 2]) {
        let (master, _, sample) =
            self.render_mix(cv, None, None, bbus::tracker_word(cv), samples, tap, &mut [], morph);
        (master, sample)
    }

    /// Live network input is a held byte; the local clock still controls registers.
    /// An expired/disconnected source falls back to the local tracker word.
    pub fn render_session_with_lan_word(
        &mut self, cv: &CvFrame, samples: &CaptureSamples<'_>, tap: Option<CaptureTap>,
        echo_storage: &mut [[f32; 2]], word: Option<u8>,
    ) -> ((f32, f32), [f32; 2]) {
        self.render_session_with_lan_word_and_morph(cv, samples, tap, echo_storage, word, None)
    }

    /// Live network input + performance morph overlay.
    pub fn render_session_with_lan_word_and_morph(
        &mut self,
        cv: &CvFrame,
        samples: &CaptureSamples<'_>,
        tap: Option<CaptureTap>,
        echo_storage: &mut [[f32; 2]],
        word: Option<u8>,
        morph: MorphInput<'_>,
    ) -> ((f32, f32), [f32; 2]) {
        let bus = if cv.run_v > 2.5 { word.or_else(|| bbus::tracker_word(cv)) } else { None };
        let (master, _, sample) =
            self.render_mix(cv, None, None, bus, samples, tap, echo_storage, morph);
        (master, sample)
    }

    pub fn render_session_with_stems(
        &mut self,
        cv: &CvFrame,
        samples: &CaptureSamples<'_>,
        stems: &mut [[f32; 2]; NUM_LANES],
        delays: &mut [StereoDelay; NUM_LANES],
    ) -> ((f32, f32), [f32; 2]) {
        self.render_session_with_echo_stems_and_morph(cv, samples, stems, delays, &mut [], None)
    }

    pub fn render_session_with_echo_stems(
        &mut self,
        cv: &CvFrame,
        samples: &CaptureSamples<'_>,
        stems: &mut [[f32; 2]; NUM_LANES],
        delays: &mut [StereoDelay; NUM_LANES],
        echo_storage: &mut [[f32; 2]],
    ) -> ((f32, f32), [f32; 2]) {
        self.render_session_with_echo_stems_and_morph(cv, samples, stems, delays, echo_storage, None)
    }

    /// Offline stem rendering with performance morph overlay (bit-identical to
    /// live playback for the same `MorphBank` and `m`).
    pub fn render_session_with_echo_stems_and_morph(
        &mut self,
        cv: &CvFrame,
        samples: &CaptureSamples<'_>,
        stems: &mut [[f32; 2]; NUM_LANES],
        delays: &mut [StereoDelay; NUM_LANES],
        echo_storage: &mut [[f32; 2]],
        morph: MorphInput<'_>,
    ) -> ((f32, f32), [f32; 2]) {
        let (master, wet, _) = self.render_mix(
            cv, Some(stems), Some(delays), bbus::tracker_word(cv), samples, None, echo_storage, morph,
        );
        (master, wet)
    }

    #[inline]
    fn render_mix(
        &mut self,
        cv: &CvFrame,
        mut stems: Option<&mut [[f32; 2]; NUM_LANES]>,
        mut stem_delays: Option<&mut [StereoDelay; NUM_LANES]>,
        bus_word: Option<u8>,
        samples: &CaptureSamples<'_>,
        tap: Option<CaptureTap>,
        echo_storage: &mut [[f32; 2]],
        morph: MorphInput<'_>,
    ) -> ((f32, f32), [f32; 2], [f32; 2]) {
        let mut lamp_mod=[[0.;8];8];
        let muse_audio=self.muse.frame(cv.beat,cv.run_v>2.5,self.sample_rate,&mut lamp_mod);
        let mut muse_cv;
        let (cv, bus_word) = if let Some((word, high)) = self.muse.bytebus() {
            muse_cv = *cv;
            muse_cv.bytebus_v = leviathan_core::encode_bytebus_frame(word, high);
            (&muse_cv, Some(word))
        } else { (cv, bus_word) };
        let mut patched_cv = *cv;
        let _bus_step = self.counter.step(cv.bytebus_v[8] > 5.0, cv.reset_v > 5.0);
        let byte_routing = self.routing.bytebus.enabled
            || self.routing.frame_bytebus
            || self.kit_bytebus;
        let held_byte =
            byte_routing.then(|| self.byte_register.step(cv, bus_word, self.routing.bytebus));
        let routed_byte = if cv.run_v > 2.5 { held_byte } else { None };
        self.routed_byte = routed_byte;
        let bus_word = if self.routing.bytebus.enabled {
            routed_byte.or(bus_word)
        } else {
            bus_word
        };
        let active_morph = morph.filter(|(bank, _)| bank.has_active_targets());
        let reach = control::Reach::of(&cv.controls);
        let mut groups = [[0.; 2]; buses::GROUPS];
        let mut dry_mix = [0.0_f32; 2];
        let mut delay_mix = [0.0_f32; 2];
        let mut fx_mix = [0.0_f32; 2];
        let master_morph = active_morph.filter(|(bank, _)| bank.affects(leviathan_core::control::ControlTarget::Master { parameter: 0 }));
        self.master.buses.automate(&cv.controls, reach.master, master_morph);
        let master_send = if master_morph.is_some() || reach.master {
            let (bank, m) = match master_morph {
                Some((bank, m)) => (Some(bank), m),
                None => (None, 0.0),
            };
            let target_send = control::resolve_master_send(self.master.base_send(), &cv.controls, bank, m);
            let eff_bend = control::resolve_bender_params(self.master.base_bender_params(), &cv.controls, bank, m);
            self.master.set_effective_bender_params(eff_bend);
            self.master.set_effective_space_level(control::resolve_scalar(
                self.master.base_space_level(),
                leviathan_core::control::ControlTarget::Master { parameter: control::MASTER_SPACE_LEVEL },
                &cv.controls, bank, m,
            ));
            self.master.next_send_override(target_send)
        } else {
            self.master.set_effective_bender_params(self.master.base_bender_params());
            self.master.set_effective_space_level(self.master.base_space_level());
            // The normalized base can round differently from the stored target.
            if reach.any { self.master.next_send_override(self.master.base_send()) } else { self.master.next_send() }
        };
        let mut lane_dry = [[0.0; 2]; NUM_LANES];
        let mut tails = samples.release_tails.filter(|_| self.spill_lanes != 0).map(|storage| storage.tails_mut());
        if let Some(tails) = tails.as_deref_mut() {
            if tails.epoch != self.spill_epoch {
                tails.epoch = self.spill_epoch;
                tails.mask = 0;
            }
        }

        let mut cz_layers = samples.cz5000.map(|storage| storage.borrow_mut());
        if let Some(state) = cz_layers.as_deref_mut() {
            let active_cz = self.voices.iter().enumerate().fold(0, |mask, (lane, voice)|
                mask | if voice.active_machine == Some(MachineKind::CzPhaseDist) { 1 << lane } else { 0 });
            state.sync_epoch(self.spill_epoch, active_cz);
        }

        let pre_patch = samples
            .patch_host
            .map(|h| h.pre_voice())
            .unwrap_or_default();

        if samples.patch_host.is_some() {
            for l in 0..NUM_LANES {
                patched_cv.pitch_v[l] += pre_patch.pitch_add_voct[l];
                if let Some(go) = pre_patch.gate_override[l] {
                    patched_cv.gate_v[l] = if go { 10.0 } else { 0.0 };
                    // A patched gate can pluck a string on an empty tracker lane.
                    if go && patched_cv.velocity_v[l] <= 0.0
                        && MachineKind::from_patch_and_lock(&self.lane_patches[l], &patched_cv.locks[l]) == MachineKind::PrismHarp {
                        patched_cv.velocity_v[l] = 10.0;
                    }
                    // The override owns both gate state and retrigger events.
                    // Do not retain this destination's unrelated tracker rhythm.
                    let bit = 1 << l;
                    patched_cv.retrigger_mask = (patched_cv.retrigger_mask & !bit)
                        | (pre_patch.retrigger_mask & bit);
                }
            }
        }
        // Resolve lane actions before routing/kit/capture dispatch and before
        // spillover attack detection. A Reset owns all states for this lane,
        // including its retired tail and kit sample; it leaves base settings intact.
        if reach.voices != 0 {
            for lane in 0..NUM_LANES {
                let (trigger, reset) = control::voice_actions(lane, &patched_cv.controls);
                if reset {
                    self.voices[lane].reset_synthesis();
                    self.droid_parts[lane] = droid_graph::Part::default();
                    self.kit_voices[lane] = otis_kit::Voice::default();
                    if let Some(state) = cz_layers.as_deref_mut() { state.reset_lane(lane); }
                    if let Some(storage) = tails.as_deref_mut() { storage.mask &= !(1 << lane); }
                }
                if trigger {
                    patched_cv.gate_v[lane] = 10.0;
                    patched_cv.retrigger_mask |= 1 << lane;
                    if patched_cv.velocity_v[lane] <= 0.0 { patched_cv.velocity_v[lane] = 10.0; }
                }
            }
            // A voice action is consumed once, never replayed by a cloned tail.
            for value in &mut patched_cv.controls.values {
                if matches!(value.target, leviathan_core::control::ControlTarget::Voice { .. }) {
                    value.action = leviathan_core::control::ControlAction::None;
                }
            }
        }
        let cv_for_lanes = &patched_cv;
        let lane_reach = control::Reach::of(&cv_for_lanes.controls);
        let mut lane_pre_fader = [[0.0_f32; 2]; NUM_LANES];
        let mut kit_sum = [0.0_f32; 2];

        for lane in self.render_order {
            let v = &mut self.voices[lane];
            v.lamp_mod=lamp_mod[lane];
            let bit = 1 << lane;
            let clip = samples.clip_lanes.filter(|clips| clips.mask & bit != 0);
            if cz_layers.as_deref_mut().is_some_and(|state| state.take_reset(lane)) {
                // Changing layer topology re-arms a held CZ note, including any
                // sustained envelope targets previously changed by its macros.
                if v.active_machine == Some(MachineKind::CzPhaseDist) { v.reset_synthesis(); }
                if let Some(tail) = tails.as_deref_mut() {
                    if tail.voices[lane].active_machine == Some(MachineKind::CzPhaseDist) { tail.mask &= !bit; }
                }
            }
            let gate = clip.is_none() && cv_for_lanes.gate_v[lane] > 2.5;
            let lane_bus = pre_patch.lane_bytebus[lane].or(bus_word);
            // Sample before voice dispatch so rests do not lose writes.
            if let (PercLaneMode::Fpga { patch, .. }, PercBackend::Fpga(v)) = (v.perc_mode, &mut v.perc) {
                let (input, high) = if patch.bank == 0 {
                    (lane_bus, cv.bytebus_v[8] > 5.)
                } else {
                    self.muse.bank_output(patch.bank)
                        .map_or((None, false), |(word, clock)| (Some(word), clock))
                };
                if !patch.rewrite || cv.run_v <= 2.5 || input.is_none() {
                    v.lut_word = 0;
                    v.lut_high = false;
                } else if cv.reset_v > 2.5 {
                    v.lut_word = 0;
                    v.lut_high = high;
                } else {
                    if high && !v.lut_high { v.lut_word = input.unwrap_or(0); }
                    v.lut_high = high;
                }
            }
            let lane_frame_byte = pre_patch.lane_bytebus[lane].or(held_byte);
            let attack = gate && (!v.prev_gate || cv_for_lanes.retrigger_mask & bit != 0);
            let spill = clip.is_none() && self.spill_lanes & bit != 0
                && self.routing.inputs[lane] == LaneInput::Instrument;
            let mut tail = tails.as_deref_mut().filter(|_| spill);
            if clip.is_some_and(|clips| clips.attacks & bit != 0) {
                v.mixer_lock = cv.mixer_locks[lane];
            }
            if attack {
                v.mixer_lock = cv_for_lanes.mixer_locks[lane];
                if let Some(tail) = tail.as_deref_mut() {
                    tail.mask &= !bit;
                    if let Some(state) = cz_layers.as_deref_mut() {
                        state.retire(lane, v.active_machine == Some(MachineKind::CzPhaseDist));
                    }
                    // Prism maintains its own polyphonic tails and bridge state.
                    if v.active_machine.is_some_and(|machine| !matches!(machine, MachineKind::OtisKit | MachineKind::PrismHarp)) {
                        tail.voices[lane].clone_from(v);
                        tail.droid_parts[lane].clone_from(&self.droid_parts[lane]);
                        tail.cv.pitch_v[lane] = tail.primary_cv.pitch_v[lane];
                        tail.cv.locks[lane] = tail.primary_cv.locks[lane];
                        tail.controls[lane] = tail.primary_controls[lane];
                        tail.mask |= bit;
                        // Droid's X/Y slew belongs to the lane. Retire the old
                        // note without restarting those controls on the new one.
                        // Keep its machine identity so render() does not mistake
                        // this note reset for a fresh engine assignment; a real
                        // machine change still takes the normal full-reset path.
                        let droid = v.active_machine.filter(|machine| matches!(machine,
                            MachineKind::DroidFoldedPhase | MachineKind::DroidFm
                                | MachineKind::DroidInharmonic | MachineKind::DroidPhaseFeedback
                        )).map(|machine| (machine, v.droid.fresh_note()));
                        let graph_machine = v.active_machine.filter(|machine| machine.droid_source().is_some());
                        v.reset_synthesis();
                        if let Some((machine, voice)) = droid {
                            v.active_machine = Some(machine);
                            v.droid = voice;
                        }
                        if let Some(machine) = graph_machine { v.active_machine = Some(machine); }
                        v.prev_gate = false;
                    }
                }
            }
            if let Some(tail) = tail.as_deref_mut() {
                if gate {
                    tail.primary_cv.pitch_v[lane] = cv_for_lanes.pitch_v[lane];
                    tail.primary_cv.locks[lane] = cv_for_lanes.locks[lane];
                }
                // Triggerless row automation affects the current voice, including
                // release. On replacement, the retired voice keeps its last
                // affine values; later rows/notes address the new primary voice.
                tail.primary_controls[lane] = cv_for_lanes.controls;
                for value in &mut tail.primary_controls[lane].values {
                    value.action = leviathan_core::control::ControlAction::None;
                }
            }
            let lane_morph = active_morph.filter(|(bank, _)| bank.affects(leviathan_core::control::ControlTarget::Voice { lane: lane as u8, parameter: 0 }));
            let voice_controls = lane_reach.voices & bit != 0;
            let morph_patch = if lane_morph.is_some() || voice_controls {
                let (bank, m) = match lane_morph {
                    Some((bank, m)) => (Some(bank), m),
                    None => (None, 0.0),
                };
                Some(control::resolve_lane_patch(
                    self.lane_patches[lane],
                    lane,
                    &cv_for_lanes.controls,
                    bank,
                    m,
                ))
            } else if lane_reach.any {
                // Resolving always bounds the macros, even with no lane target.
                let mut patch = self.lane_patches[lane];
                patch.params = patch.params.map(|value| value.clamp(0.0, 1.0));
                Some(patch)
            } else {
                None
            };
            let patch_ref = morph_patch.as_ref().unwrap_or(&self.lane_patches[lane]);
            let machine = if clip.is_some() {
                // External sources do not clock the lane's synth or extensions.
                MachineKind::KickDrum
            } else if gate {
                MachineKind::from_patch_and_lock(patch_ref, &cv_for_lanes.locks[lane])
            } else { v.active_machine.unwrap_or(patch_ref.machine) };
            // A part has one control/spectrum clock even with an overlapping
            // release tail. Ordinary note retirement must not reset it.
            if gate && v.active_machine.is_some() && v.active_machine != Some(machine) {
                self.droid_parts[lane] = droid_graph::Part::default();
            }
            if let Some(source) = machine.droid_source() {
                let raw_lock = if gate { &cv_for_lanes.locks[lane] } else { &v.note_lock };
                let values = voice::controls(patch_ref.resolve_lock(raw_lock).values, &machine.spec().params);
                let parameters = droid_graph::Params::from_macros(source, &values);
                let tail_sounding = tail.as_deref().is_some_and(|tail| tail.mask & bit != 0
                    && tail.voices[lane].active_machine == Some(machine)
                    && tail.voices[lane].droid_graph.active());
                let sounding = if attack || (gate && v.active_machine != Some(machine)) {
                    cv_for_lanes.velocity_v[lane].is_finite() && cv_for_lanes.velocity_v[lane] > 0.0
                } else { v.droid_graph.active() };
                if sounding && (attack || (gate && v.active_machine != Some(machine))) {
                    self.droid_parts[lane].note_on(lane as u32);
                }
                self.droid_parts[lane].advance_host(parameters, self.sample_rate, sounding || tail_sounding, samples.droid_memory);
            }
            let droid_part = machine.droid_source().map(|_| &self.droid_parts[lane]);
            let native_morph = lane_morph.filter(|(bank, _)| bank.affects_native_voice(lane as u8));
            let cz_enabled = cz_layers.as_deref().is_some_and(|state| state.enabled(lane));
            let current_is_cz = machine == MachineKind::CzPhaseDist;
            let cz_attack = gate && (attack || v.active_machine != Some(MachineKind::CzPhaseDist));
            let cz_override = if cz_enabled && current_is_cz {
                let state = cz_layers.as_deref_mut().unwrap();
                if gate && v.active_machine != Some(MachineKind::CzPhaseDist) { state.enter_cz(lane); }
                let config = control::cz_lane_overlay_with_morph(state.config(lane).unwrap(), lane,
                    &cv_for_lanes.controls, native_morph);
                let raw_lock = if gate { &cv_for_lanes.locks[lane] } else { &v.note_lock };
                let params = voice::controls(patch_ref.resolve_lock(raw_lock).values, &machine.spec().params);
                state.prepare_a(lane, config, if v.cz_chip { v.cz_chip_voice.tone() } else { None }, &params)
            } else { None };
            let mut voice = if let Some(clip) = clip {
                clip.stereo[lane]
            } else {
                v.render_capture(
                    cv_for_lanes,
                    lane,
                    patch_ref,
                    self.sample_rate,
                    &self.sample_bank,
                    lane_bus,
                    self.voice_calibration,
                    self.note_release_lanes & (1 << lane) != 0,
                    samples,
                    &self.routing,
                    &lane_dry,
                    lane_frame_byte,
                    &mut self.kit_voices[lane],
                    &self.kit_slots,
                    self.kit_lanes[lane],
                    native_morph,
                    droid_part,
                    cz_override,
                )
            };
            if v.active_machine == Some(MachineKind::OtisKit) {
                kit_sum[0] += voice[0];
                kit_sum[1] += voice[1];
            }
            let mut cz_stream = [0.0; 2];
            let mut has_cz_stream = false;
            if cz_enabled && current_is_cz {
                let trigger = cz_attack.then(|| if cv_for_lanes.velocity_v[lane].is_finite() {
                    (cv_for_lanes.velocity_v[lane] / 10.0).clamp(0.0, 1.0)
                } else { 0.0 });
                cz_stream = cz_layers.as_deref_mut().unwrap().mix_primary(lane, voice,
                    voice::pitch_hz(v.note_pitch), gate, trigger, self.voice_calibration, v.cz_chip_dac);
                voice = [0.0; 2];
                has_cz_stream = true;
            }
            if let Some(tail) = tail.filter(|tail| tail.mask & bit != 0) {
                let mut tail_cv = tail.cv;
                tail_cv.controls = tail.controls[lane];
                let tail_machine = tail.voices[lane].active_machine;
                let value = if tail_machine == Some(MachineKind::Esq1Hybrid) {
                    tail.voices[lane].render_esq1(
                        &tail_cv, lane, &self.lane_patches[lane], self.sample_rate,
                        lane_bus, native_morph,
                    )
                } else if tail_machine.and_then(MachineKind::droid_source).is_some() {
                    // Retain this note's shaper, filter and envelope settings.
                    // Its X/Y/Z/W and spectrum remain shared while the lane is
                    // the same engine; a changed engine gets the saved part.
                    let retired = &mut tail.voices[lane];
                    let parameters = retired.droid_graph.parameters();
                    let part = if tail_machine == Some(machine) {
                        let shared = droid_part.unwrap();
                        // Keep a current snapshot for a later engine change
                        // without a note edge, or an explicit lane assignment.
                        // Copying never advances its shared control clock.
                        tail.droid_parts[lane].clone_from(shared);
                        shared
                    }
                    else {
                        tail.droid_parts[lane].advance_host(parameters, self.sample_rate, retired.droid_graph.active(), samples.droid_memory);
                        &tail.droid_parts[lane]
                    };
                    [retired.droid_graph.step_host(part, voice::pitch_hz(retired.note_pitch), self.sample_rate,
                        false, None, parameters, 0.0, 0.0, samples.droid_memory); 2]
                } else {
                    [tail.voices[lane].render(
                        &tail_cv, lane, &self.lane_patches[lane], self.sample_rate, &self.sample_bank,
                        samples.extended_sampler, samples.sampler_window, lane_bus, self.voice_calibration,
                        self.note_release_lanes & bit != 0, None, native_morph, None,
                        if cz_enabled && tail_machine == Some(MachineKind::CzPhaseDist) {
                            cz_layers.as_deref().unwrap().retired_a(lane)
                        } else { None },
                    ); 2]
                };
                if cz_enabled && tail_machine == Some(MachineKind::CzPhaseDist) {
                    let value = cz_layers.as_deref_mut().unwrap().mix_retired(lane, value);
                    cz_stream[0] += value[0];
                    cz_stream[1] += value[1];
                    has_cz_stream = true;
                } else {
                    voice[0] += value[0];
                    voice[1] += value[1];
                }
            }
            if has_cz_stream {
                let processed = cz_layers.as_deref_mut().unwrap().chorus(lane, cz_stream, current_is_cz);
                voice[0] += processed[0];
                voice[1] += processed[1];
            }
            if self.live_mask & bit != 0 {
                if self.replace_mask & bit != 0 {voice=[0.;2];}
                voice[0]+=self.live[lane][0];
                voice[1]+=self.live[lane][1];
            }
            if let Some(sweep) = self.sweeps[lane] {
                let beat = (cv_for_lanes.run_v > 2.5).then_some(cv_for_lanes.beat);
                voice = self.sweep_state[lane].step(voice, sweep, beat, self.sample_rate);
            }

            if self.muse.config.output as usize==lane+1 {
                voice[0]+=muse_audio[0];
                voice[1]+=muse_audio[1];
            }
            // Process the actual stereo lane stream, including capture/routed
            // audio and overlapping release tails. Keep state under mute.
            let splice = self.splice_lanes[lane];
            if gate && cv_for_lanes.pitch_v[lane].is_finite() {
                self.splice_note_cvs[lane] = Some(cv_for_lanes.pitch_v[lane]);
            }
            if splice.enabled {
                if let Some(storage) = samples.splice_storage {
                    let note_ratio = if splice.note_tracking {
                        self.splice_note_cvs[lane].map(|pitch| jungle_sampler::pitch_ratio(v_oct_to_hz(pitch))).unwrap_or(1.0)
                    } else { 1.0 };
                    // Host capacity is established before playback. A caller
                    // without sufficient history gets dry rather than a panic.
                    if let Ok(processed) = storage.process(lane,self.splice_epochs[lane],splice,voice,self.sample_rate,note_ratio) {
                        voice = processed;
                    }
                }
            }

            // The patch graph selects the lane's final source before its insert.
            // Its source taps therefore carry pre-insert stereo audio.
            lane_pre_fader[lane] = voice;

            // Keep the voice running under the mute so it resumes at the same phase.
            v.output_gain = slew(
                v.output_gain,
                lane_target(self.audible_mask, lane),
                self.lane_slew,
            );
            let channel_morph = active_morph.filter(|(bank, _)| bank.affects(leviathan_core::control::ControlTarget::Mixer { lane: lane as u8, parameter: 0 }));
            let channel = if channel_morph.is_some() || lane_reach.faders & bit != 0 {
                let (bank, m) = match channel_morph {
                    Some((bank, m)) => (Some(bank), m),
                    None => (None, 0.0),
                };
                control::resolve_lane_channel(self.channels[lane], lane, &cv_for_lanes.controls, bank, m)
            } else {
                self.channels[lane]
            };
            v.channel.slew(channel.with_lock(v.mixer_lock), self.lane_slew);
            let [pan_l, pan_r] = stereo_pan(v.channel.pan);
            let signal = voice.map(|sample| sample * v.output_gain * v.channel.level * 0.45);
            let dry = [signal[0] * pan_l, signal[1] * pan_r];
            // Legacy immediate lane-to-lane inputs retain the source fader/pan,
            // with inserts applied once later to each final destination stream.
            lane_dry[lane] = dry;
        }
        // Graph lane returns resolve before inserts, faders and sends.
        // A return cannot retroactively change an earlier legacy source tap.
        let mut patch_aux = [0.0; 2];
        if let Some(host) = samples.patch_host {
            host.set_lane_state(self.audible_mask, core::mem::take(&mut self.host_retriggers));
            let aux = host.process_frame_with_return(cv,cv.bpm,self.sample_rate,&mut lane_pre_fader,kit_sum,&self.sample_bank,samples.extended_sampler,active_morph,samples.droid_memory,samples.canvas,samples.shader_return.map(|(word, clk)| bytebus_lab::BusSignal::clocked(word, clk)));
            patch_aux = aux;
            if !self.master.buses.enabled() {
                dry_mix[0]+=aux[0];dry_mix[1]+=aux[1];
            }
        }
        // Read after Modular Studio returns, before inserts and faders. A
        // one-sample delay makes cross-lane excitation independent of lane order.
        for (i, voice) in self.voices.iter_mut().enumerate() {
            if let (PercLaneMode::Fof { params, .. }, PercBackend::Fof(v)) = (voice.perc_mode, &mut voice.perc) {
                let src=usize::from(params.source);
                v.feed(if src>0 && src!=i+1 {lane_pre_fader[src-1]} else {[0.;2]});
            }
        }
        // Every lane and node has finished reading the previous bank state.
        // Commit capture only now, so routing cannot recurse in this sample.
        if let Some(memory) = samples.droid_memory {
            memory.capture_frame(&lane_pre_fader, patch_aux);
        }
        let reached = |lanes: u8, lane: usize| (lanes & (1 << lane) != 0).then_some(&cv.controls);
        let master_controls = reach.master.then_some(&cv.controls);
        // Finish every detector source before processing any compressor.
        // The tap includes inserts, high-pass and EQ, and sits before the
        // compressor so cross-routed sidechains have no feedback dependency.
        for (lane, source) in lane_pre_fader.iter_mut().enumerate() {
            let insert_morph = active_morph.filter(|(bank, _)| bank.affects(leviathan_core::control::ControlTarget::LaneInsert { lane: lane as u8, parameter: 0 }));
            let insert = if insert_morph.is_some() || lane_reach.inserts & (1 << lane) != 0 {
                let (bank, m) = match insert_morph {
                    Some((bank, m)) => (Some(bank), m),
                    None => (None, 0.0),
                };
                control::resolve_lane_insert(self.lane_inserts[lane], lane, &cv_for_lanes.controls, bank, m)
            } else {
                self.lane_inserts[lane]
            };
            let voice = self.insert_fx[lane].step(*source, insert, self.sample_rate);
            let voice = self.lane_dynamics[lane].high_pass.process(voice);
            let eq = eq::effective(self.mixer_eq.lanes[lane], Some(lane), reached(reach.eqs, lane), active_morph);
            *source = self.lane_eq[lane].process(voice, eq, self.sample_rate);
        }
        // Sum in lane order even when routing changes voice render order.
        for (lane, frame) in lane_pre_fader.iter().copied().enumerate() {
            let dynamics = &mut self.lane_dynamics[lane];
            let detector = dynamics.sidechain_index.map_or(frame, |source| lane_pre_fader[source]);
            let voice = dynamics.compressor.process_with_detector(frame, detector);
            let drive = drive::effective(self.mixer_drive.lanes[lane], Some(lane), control::DRIVE_DB, reached(reach.drives, lane), active_morph);
            let voice = self.lane_drive[lane].process(voice, drive, self.sample_rate);
            let voice = dynamics.width.process(voice);
            let v = &self.voices[lane];
            let [pan_l, pan_r] = stereo_pan(v.channel.pan);
            let signal = voice.map(|sample| sample * v.output_gain * v.channel.level * 0.45);
            let dry = [signal[0] * pan_l, signal[1] * pan_r];
            lane_dry[lane] = dry;
            let route = self.master.buses.route(lane);
            if route != 0 || !self.master.buses.direct_audible() {
                if route != 0 {
                    for c in 0..2 { groups[route - 1][c] += dry[c]; }
                }
                if let Some(stems) = &mut stems { stems[lane] = dry; }
                continue;
            }
            // Reuse the already-slewed channel once for dry audio and all sends.
            let send_gain = master_send + v.channel.delay_send * (MAX_SEND - master_send);
            let send = dry.map(|sample| sample * send_gain);
            let fx_gain = v.channel.fx_send * 0.5;
            for channel in 0..2 {
                dry_mix[channel] += dry[channel];
                delay_mix[channel] += send[channel];
                fx_mix[channel] += dry[channel] * fx_gain;
            }
            if let Some(stems) = &mut stems {
                stems[lane] = if self.master.buses.enabled() {
                    dry
                } else if let Some(delays) = &mut stem_delays {
                    delays[lane].mix(dry, send)
                } else {
                    dry
                };
            }
        }

        if self.master.buses.enabled() {
            self.master.buses.clock(cv.beat, cv.run_v > 0.);
            self.master.buses.sum(groups, &lane_pre_fader, master_send, self.sample_rate,
                &mut dry_mix, &mut delay_mix, &mut fx_mix);
            if let Some(host) = samples.convolution {
                let wet = self.master.buses.convolve(host, self.sample_rate);
                for c in 0..2 { dry_mix[c] += wet[c]; }
            }
            if !self.master.buses.aux_audible() { patch_aux = [0.; 2]; }
            for c in 0..2 { dry_mix[c] += patch_aux[c]; }
        }
        self.master.eq = eq::effective(self.mixer_eq.master, None, master_controls, active_morph);
        self.master.drive_settings = drive::effective(self.mixer_drive.master, None, control::DRIVE_DB, master_controls, active_morph);
        self.master.echo_drive_settings = drive::effective(self.mixer_drive.echo, None, control::ECHO_DRIVE_DB, master_controls, active_morph);
        let ([left, right], wet) = self.master.process(cv, dry_mix, delay_mix, fx_mix, echo_storage);
        if let Some(taps) = &mut self.mix_taps {
            *taps = MixTaps {
                lanes: lane_dry,
                lane_gain_reduction_db: self.lane_dynamics.each_ref().map(|d| d.compressor.reduction_db()),
                lane_compressor_input_peak: self.lane_dynamics.each_ref().map(|d| d.compressor.detector_peak()),
                fx_return: wet,
                aux_return: patch_aux,
                master: [left, right],
            };
        }
        let captured = match tap {
            Some(CaptureTap::Lane(lane)) => {
                lane_dry.get(usize::from(lane)).copied().unwrap_or_default()
            }
            Some(CaptureTap::Bend) => wet,
            Some(CaptureTap::Master) => [left, right],
            Some(CaptureTap::PatchAux) => patch_aux,
            None => [0.0; 2],
        };
        ((left, right), wet, captured)
    }
}

fn lane_target(audible_mask: u8, lane: usize) -> f32 {
    if audible_mask & (1 << lane) != 0 {
        1.0
    } else {
        0.0
    }
}

// At 48 kHz the legacy floor is g = 0.0288 (about 440 Hz).
// Interpolate only below that floor so existing higher cutoffs stay exact.
fn legacy_cutoff_g(machine: MachineKind, knob: f32, locked: bool, env: f32) -> f32 {
    const FLOOR: f32 = 0.04;
    const G_20_HZ: f32 = 0.001_309;
    let extended = matches!(machine, MachineKind::VarSampler | MachineKind::SubBass);
    let cutoff = if locked {
        knob
    } else {
        (0.22 + (knob - 0.5) * 0.8 + 0.52 * env).clamp(0.05, 0.88)
    };
    let legacy = cutoff.clamp(FLOOR, 0.88) * 0.72;
    if extended && knob < FLOOR {
        // A low unlocked macro (including score automation) scales the
        // enveloped cutoff down, reaching the same floor as a step lock.
        G_20_HZ + (knob.max(0.0) / FLOOR) * (legacy - G_20_HZ)
    } else {
        legacy
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn sampler_and_subbass_cutoff_extend_to_twenty_hz() {
        for machine in [MachineKind::VarSampler, MachineKind::SubBass] {
            let cutoff_hz = |value| {
                f64::from(super::legacy_cutoff_g(machine, value, true, 0.5)).atan() * 48_000.0 / core::f64::consts::PI
            };
            assert!((cutoff_hz(0.0) - 20.0).abs() < 0.01);
            assert!(cutoff_hz(0.02) > 200.0);
            let automated = |value| super::legacy_cutoff_g(machine, value, false, 0.5);
            assert_eq!(automated(0.0), 0.001_309);
            assert!(automated(0.02) > automated(0.0));
            assert!(automated(0.02) < automated(0.04));
            assert_eq!(super::legacy_cutoff_g(machine, 0.04, true, 0.5), 0.04 * 0.72);
            assert_eq!(super::legacy_cutoff_g(machine, 0.3, true, 0.5), 0.3 * 0.72);
        }
        assert_eq!(super::legacy_cutoff_g(MachineKind::FourOpFm, 0.0, true, 0.5), 0.04 * 0.72);
    }


    use super::*;

    #[test]
    fn final_lane_sources_process_inserts_once_and_match_capture_and_stems() {
        use crate::patchbay::{PatchHost, PreVoiceOverrides};
        use core::cell::Cell;
        struct Host { replace: bool, observed: Cell<[f32; 2]> }
        impl Host {
            fn source(frame: u64) -> [f32; 2] {
                [0.35 * (frame as f32 * 0.17).sin(), -0.2 * (frame as f32 * 0.11).cos()]
            }
        }
        impl PatchHost for Host {
            fn pre_voice(&self) -> PreVoiceOverrides { Default::default() }
            fn process_frame(
                &self, cv: &CvFrame, _: f64, _: f32, lanes: &mut [[f32; 2]; NUM_LANES],
                _: [f32; 2], _: &sampler::SampleBank, _: Option<&dyn sampler::ExtendedMemory>,
            ) -> [f32; 2] {
                self.observed.set(lanes[0]);
                if self.replace { lanes[0] = Self::source(cv.sample_position); }
                [0.0; 2]
            }
        }
        std::thread::Builder::new().stack_size(4 * 1024 * 1024).spawn(|| {
            for replace in [false, true] {
                for kind in InsertKind::ALL {
                    let host = Host { replace, observed: Cell::new([0.0; 2]) };
                    let samples = CaptureSamples { patch_host: Some(&host), ..Default::default() };
                    let mut rack = SynthRack::new(48_000.0);
                    let mut stems_rack = SynthRack::new(48_000.0);
                    let insert = LaneInsert { kind, mix: 0.7, ..Default::default() };
                    let mut channels = [LaneChannel { level: 0.0, pan: 0.0, delay_send: 0.0, fx_send: 0.0 }; NUM_LANES];
                    channels[0].level = 1.0;
                    for synth in [&mut rack, &mut stems_rack] {
                        synth.set_lane_channels(channels);
                        synth.set_lane_insert(0, insert);
                        synth.set_master_send(0.0);
                        synth.reset_voices();
                    }
                    let mut expected_fx = lane_fx::InsertFx::default();
                    let mut cv = CvFrame::default();
                    cv.gate_v[0] = 10.0;
                    cv.velocity_v[0] = 8.0;
                    for frame in 0..512 {
                        cv.sample_position = frame;
                        let (master, tap) = rack.render_session(&cv, &samples, Some(CaptureTap::Lane(0)));
                        let source = if replace { Host::source(frame) } else { host.observed.get() };
                        let expected = expected_fx.step(source, insert, 48_000.0)
                            .map(|sample| sample * 0.45 * FRAC_1_SQRT_2);
                        assert_eq!(tap, expected, "{kind:?}, replace={replace}, frame={frame}: insert order/count");
                        let mut stems = [[0.0; 2]; NUM_LANES];
                        let (stem_master, _, _) = stems_rack.render_mix(
                            &cv, Some(&mut stems), None, None, &samples, None, &mut [], None,
                        );
                        assert_eq!(stem_master, master);
                        assert_eq!(stems[0], tap, "lane capture and export stem must hear the same insert");
                    }
                }
            }
        }).unwrap().join().unwrap();
    }

    #[test]
    fn modular_source_taps_are_before_lane_inserts() {
        use crate::patchbay::{PatchHost, PreVoiceOverrides};
        use core::cell::Cell;
        struct Tap(Cell<[f32; 2]>);
        impl PatchHost for Tap {
            fn pre_voice(&self) -> PreVoiceOverrides { Default::default() }
            fn process_frame(
                &self, _: &CvFrame, _: f64, _: f32, lanes: &mut [[f32; 2]; NUM_LANES],
                _: [f32; 2], _: &sampler::SampleBank, _: Option<&dyn sampler::ExtendedMemory>,
            ) -> [f32; 2] { self.0.set(lanes[0]); [0.0; 2] }
        }
        let dry_tap = Tap(Cell::new([0.0; 2]));
        let wet_tap = Tap(Cell::new([0.0; 2]));
        let mut dry = SynthRack::new(48_000.0);
        let mut wet = SynthRack::new(48_000.0);
        wet.set_lane_insert(0, LaneInsert { kind: InsertKind::RingMod, mix: 1.0, ..Default::default() });
        let mut cv = CvFrame::default();
        cv.gate_v[0] = 10.0;
        cv.velocity_v[0] = 8.0;
        let mut changed = false;
        for _ in 0..256 {
            let a = dry.render_session(&cv, &CaptureSamples { patch_host: Some(&dry_tap), ..Default::default() }, Some(CaptureTap::Lane(0))).1;
            let b = wet.render_session(&cv, &CaptureSamples { patch_host: Some(&wet_tap), ..Default::default() }, Some(CaptureTap::Lane(0))).1;
            assert_eq!(dry_tap.0.get(), wet_tap.0.get());
            changed |= a != b;
        }
        assert!(changed, "the destination lane still needs its insert after the source tap");
    }

    #[test]
    fn master_and_modular_capture_taps_preserve_stereo_and_do_not_change_the_mix() {
        struct Aux;
        impl crate::patchbay::PatchHost for Aux {
            fn pre_voice(&self) -> crate::patchbay::PreVoiceOverrides { Default::default() }
            fn process_frame(
                &self, _: &CvFrame, _: f64, _: f32, _: &mut [[f32; 2]; NUM_LANES],
                _: [f32; 2], _: &sampler::SampleBank, _: Option<&dyn sampler::ExtendedMemory>,
            ) -> [f32; 2] { [0.27, -0.13] }
        }
        let host = Aux;
        let samples = CaptureSamples { patch_host: Some(&host), ..Default::default() };
        for tap in [CaptureTap::Master, CaptureTap::PatchAux] {
            let mut capture = SynthRack::new(48_000.0);
            let mut reference = SynthRack::new(48_000.0);
            let mut cv = CvFrame::default();
            cv.gate_v[2] = 10.0;
            cv.velocity_v[2] = 8.0;
            for frame in 0..512 {
                cv.retrigger_mask = if frame == 0 { 1 << 2 } else { 0 };
                let (master, recorded) = capture.render_session(&cv, &samples, Some(tap));
                let (expected, none) = reference.render_session(&cv, &samples, None);
                assert_eq!(master, expected, "tap cannot alter master at frame {frame}");
                assert_eq!(none, [0.0; 2]);
                assert_eq!(recorded, match tap {
                    CaptureTap::Master => [master.0, master.1],
                    CaptureTap::PatchAux => [0.27, -0.13],
                    _ => unreachable!(),
                });
                assert_ne!(recorded[0], recorded[1], "stereo must remain independent");
            }
        }
        let (_, aux) = SynthRack::new(48_000.0).render_session(
            &CvFrame::default(), &CaptureSamples::default(), Some(CaptureTap::PatchAux),
        );
        assert_eq!(aux, [0.0; 2], "an absent patch has no aux output");
    }

    #[test]
    fn patch_gate_override_owns_retriggers_instead_of_destination_pattern() {
        use crate::patchbay::{PatchHost, PreVoiceOverrides};

        struct GateOverride { retrigger: bool }
        impl PatchHost for GateOverride {
            fn pre_voice(&self) -> PreVoiceOverrides {
                let mut pre = PreVoiceOverrides::default();
                pre.gate_override[0] = Some(true);
                pre.retrigger_mask = u8::from(self.retrigger);
                pre
            }
            fn process_frame(
                &self, _: &CvFrame, _: f64, _: f32, _: &mut [[f32; 2]; NUM_LANES],
                _: [f32; 2], _: &sampler::SampleBank, _: Option<&dyn sampler::ExtendedMemory>,
            ) -> [f32; 2] { [0.0; 2] }
        }

        let mut patched = SynthRack::new(48_000.0);
        let mut reference = SynthRack::new(48_000.0);
        let patch = LanePatch::for_machine(MachineKind::ElectroPerc);
        patched.set_lane_patch(0, patch);
        reference.set_lane_patch(0, patch);
        let mut cv = CvFrame::default();
        cv.run_v = 10.0;
        cv.velocity_v[0] = 10.0;
        let mut energy = 0.0;
        for frame in 0..1600 {
            // Destination events must not leak into the patch-owned gate.
            cv.retrigger_mask = u8::from(frame % 47 == 0);
            let host = GateOverride { retrigger: frame == 640 };
            let inputs = CaptureSamples { patch_host: Some(&host), ..Default::default() };
            let mut expected = cv;
            expected.gate_v[0] = 10.0;
            expected.retrigger_mask = u8::from(host.retrigger);
            let actual = patched.render_session(&cv, &inputs, Some(CaptureTap::Lane(0)));
            let want = reference.render_session(&expected, &CaptureSamples::default(), Some(CaptureTap::Lane(0)));
            assert_eq!(actual, want, "frame {frame}");
            energy += actual.1[0].abs();
        }
        assert!(energy > 1.0);
    }
    use leviathan_core::{EngineConfig, NoteCell, Pattern, TrackerEvaluator};

    #[test]
    fn splice_insert_matches_dry_at_unity_delay_and_survives_reset() {
        use splice_insert::{LaneSplice,LaneSpliceStorage,SpliceBank};
        use jungle_splice::SpliceError;
        struct Host(core::cell::RefCell<(SpliceBank,std::vec::Vec<[f32;2]>)>);
        impl LaneSpliceStorage for Host {
            fn process(&self,lane:usize,epoch:u64,settings:LaneSplice,input:[f32;2],rate:f32,note_ratio:f32)->Result<[f32;2],SpliceError>{
                let mut state=self.0.borrow_mut();
                let (bank,history)=&mut *state;
                bank.process(lane,epoch,settings,input,rate,note_ratio,history)
            }
        }
        let host=Host(core::cell::RefCell::new((SpliceBank::default(),std::vec![[0.0;2];SpliceBank::total_frames(48000.0)])));
        let inputs=CaptureSamples{splice_storage:Some(&host),..Default::default()};
        let mut rack=SynthRack::new(48000.0);
        let settings=LaneSplice{enabled:true,..Default::default()};
        // Use static mixer gain and pan; the splice is before both.
        let mut cv=CvFrame::default();
        cv.gate_v[0]=10.0;cv.velocity_v[0]=10.0;
        let reference:std::vec::Vec<_>=(0..512).map(|_|rack.render_session(&cv,&CaptureSamples::default(),Some(CaptureTap::Lane(0))).1).collect();
        assert!(reference.iter().map(|x|x[0]*x[0]).sum::<f32>()>0.01);
        rack.reset_voices();
        assert!(rack.set_lane_splice(0,settings));
        let mut previous=[0.0;2];
        for expected in reference {
            let (_,wet)=rack.render_session(&cv,&inputs,Some(CaptureTap::Lane(0)));
            for ch in 0..2{assert!((wet[ch]-previous[ch]).abs()<1e-6);}
            previous=expected;
        }
        rack.reset_voices();
        assert_eq!(rack.lane_splice(0),Some(settings));
        let (_,wet)=rack.render_session(&cv,&inputs,Some(CaptureTap::Lane(0)));
        assert_eq!(wet,[0.0;2]);
        assert!(!rack.set_lane_splice(NUM_LANES,settings));
        assert!(!rack.set_lane_splice(0,LaneSplice{cycle_ms:f32::NAN,..settings}));
    }

    #[test]
    fn jungle_lane_is_opt_in_and_retains_patch_across_reset() {
        use jungle_sampler::JungleLane;
        use jungle_stretch::StretchParams;
        let mut rack = SynthRack::new(48_000.0);
        let mut settings = JungleLane::s1000();
        settings.grain = Some(StretchParams { anchor_rate: 0.0, ..Default::default() });
        assert!(rack.set_jungle_lane(0, settings));
        assert!(rack.set_jungle_lane(NUM_LANES, settings) == false);
        let tone = cz_env::CzTonePatch::default();
        let mut opm = ym2151::OpmChannelPatch::default();
        opm.alg=7;
        rack.set_cz_lane_config(0,true,Some(tone));
        rack.set_fm_lane_config(0,false,opm);
        rack.reset_voices();
        assert_eq!(rack.jungle_lane(0),Some(settings));
        assert_eq!(rack.cz_lane_tone(0),Some(tone));
        assert_eq!(rack.fm_lane_patch(0),Some(opm));
        rack.set_lane_patch(0,LanePatch::for_machine(MachineKind::VarSampler));
        let mut cv=CvFrame::default();
        cv.gate_v[0]=10.0;cv.velocity_v[0]=10.0;
        let mut energy=0.0;
        for _ in 0..4096 {
            let (_,dry)=rack.render_session(&cv,&CaptureSamples::default(),Some(CaptureTap::Lane(0)));
            assert!(dry.iter().all(|x|x.is_finite()));
            energy+=dry[0]*dry[0];
        }
        assert!(energy>0.01);
        assert!(matches!(&rack.voices[0].cz_chip_voice,ChipBackend::Jungle(..)));
        assert_eq!(rack.cz_lane_tone(0),Some(tone));
        assert_eq!(rack.fm_lane_patch(0),Some(opm));
        cv.gate_v[0]=0.0;
        for _ in 0..2000 { rack.render_stereo(&cv); }
        let (_,dry)=rack.render_session(&cv,&CaptureSamples::default(),Some(CaptureTap::Lane(0)));
        assert_eq!(dry,[0.0;2]);
        rack.set_lane_patch(0,LanePatch::for_machine(MachineKind::FourOpFm));
        cv.gate_v[0]=10.0;
        rack.render_stereo(&cv);
        assert!(matches!(&rack.voices[0].cz_chip_voice,ChipBackend::Opm(..)));
        assert_eq!(rack.jungle_lane(0),Some(settings));
        assert_eq!(rack.cz_lane_tone(0),Some(tone));
        assert_eq!(rack.fm_lane_patch(0),Some(opm));
    }

    #[test]
    fn original_voices_release_at_gate_off_with_one_shot_available() {
        let render = |machine, gate_frames, release_lanes, legacy_fm| {
            let mut rack = SynthRack::new(48_000.0);
            if legacy_fm {
                rack.set_fm_lane_config(0, true, ym2151::OpmChannelPatch::default());
            }
            rack.set_note_release_lanes(release_lanes);
            let mut cv = CvFrame::default();
            cv.gate_v[0] = 10.0;
            cv.velocity_v[0] = 10.0;
            cv.locks[0].machine = machine as i16;
            (0..4_800)
                .map(|frame| {
                    if frame == gate_frames {
                        cv.gate_v[0] = 0.0;
                    }
                    rack.render_session(
                        &cv,
                        &CaptureSamples::default(),
                        Some(CaptureTap::Lane(0)),
                    )
                    .1
                })
                .collect::<std::vec::Vec<_>>()
        };
        let tail_energy = |audio: &[[f32; 2]]| {
            audio[2_400..]
                .iter()
                .map(|frame| frame[0] * frame[0])
                .sum::<f32>()
        };
        for machine in [
            MachineKind::KickDrum,
            MachineKind::FourOpFm,
            MachineKind::SubBass,
            MachineKind::NoiseWash,
            MachineKind::AcidLead,
            MachineKind::ChordStab,
        ] {
            let short = render(machine, 600, ALL_LANES_AUDIBLE, true);
            let held = render(machine, 5_400, ALL_LANES_AUDIBLE, true);
            let one_shot = render(machine, 600, ALL_LANES_AUDIBLE & !1, true);
            assert!(short[..600] == held[..600], "{machine:?}: attack changed");
            assert!(held == one_shot, "{machine:?}: legacy one-shot changed");
            assert!(tail_energy(&held) > 0.01, "{machine:?}");
            assert!(tail_energy(&short) < 1e-5 * tail_energy(&held), "{machine:?}");
        }

        // Native OPM always honors key-off and its register-programmed RR.
        // The legacy one-shot switch must not suppress that release.
        let machine = MachineKind::FourOpFm;
        let short = render(machine, 600, ALL_LANES_AUDIBLE, false);
        let held = render(machine, 5_400, ALL_LANES_AUDIBLE, false);
        let one_shot = render(machine, 600, ALL_LANES_AUDIBLE & !1, false);
        assert!(short[..600] == held[..600], "OPM attack changed");
        assert!(short == one_shot, "legacy gate policy altered native OPM");
        assert!(tail_energy(&held) > 0.01, "OPM held note inaudible");
        assert!(tail_energy(&short) < tail_energy(&held), "OPM key-off did not reduce tail energy");
    }

    #[test]
    fn bend_capture_tap_is_the_wet_stem_before_master_processing() {
        let mut rack = SynthRack::new(48_000.0);
        let mut channels = DEFAULT_LANE_CHANNELS;
        channels[0].fx_send = 0.8;
        rack.set_lane_channels(channels);
        let mut cv = CvFrame::default();
        cv.gate_v[0] = 10.0;
        cv.velocity_v[0] = 10.0;
        let inputs = CaptureSamples::default();
        let mut stems = [[0.0; 2]; NUM_LANES];
        let mut delays: std::boxed::Box<[StereoDelay; NUM_LANES]> =
            core::iter::repeat_with(|| StereoDelay::new(48_000.0))
                .take(NUM_LANES)
                .collect::<std::vec::Vec<_>>()
                .into_boxed_slice()
                .try_into()
                .ok()
                .unwrap();
        let mut echo_memory = std::vec![[0.0; 2]; echo::capacity(48_000.0)];
        for mode in esp::Mode::ALL {
            rack.set_echo_params(echo::Params {
                esp: mode,
                echo_mix: 0.7,
                space_mix: 0.35,
                time: 0.56,
                ..echo::Params::default()
            });
            rack.reset_voices();
            rack.reset_master(0.0);
            let captured: std::vec::Vec<[f32; 2]> = (0..12_000)
                .map(|_| {
                    rack.render_session_with_echo(
                        &cv, &inputs, Some(CaptureTap::Bend), &mut echo_memory,
                    ).1
                })
                .collect();
            assert!(captured.iter().any(|frame| frame[0].abs() > 1e-4));
            assert!(captured.iter().any(|frame| frame[1].abs() > 1e-4));
            rack.reset_voices();
            rack.reset_master(0.0);
            for expected in captured {
                let (_, wet) = rack.render_session_with_echo_stems(
                    &cv, &inputs, &mut stems, &mut delays, &mut echo_memory,
                );
                assert_eq!(wet, expected, "{mode:?}");
            }
        }
    }

    #[test]
    fn muse_rewrites_a_sustained_fpga_voice_without_a_new_attack() {
        let render = |rewrite| {
            let mut rack = SynthRack::new(48_000.);
            rack.set_lane_patch(0, LanePatch::for_machine(MachineKind::ElectroPerc));
            let patch = fpga::Patch { values: fpga::BASE, program: 2, sync: 0, bank:0, rewrite };
            assert!(rack.set_perc_lane_mode(0, PercLaneMode::Fpga { patch, macro_depth: 1. }));
            rack.set_muse(muse::Config { enabled: true, byte_bank: 1, ..Default::default() });
            let mut cv = CvFrame { run_v: 10., ..CvFrame::default() };
            cv.gate_v[0] = 10.;
            cv.velocity_v[0] = 8.;
            core::array::from_fn::<_, 2048, _>(|i| {
                cv.beat = if i < 512 { 0.5 } else { 1.0 };
                rack.render_stereo(&cv)
            })
        };
        let a = render(false);
        let b = render(true);
        assert_eq!(a[..512], b[..512]);
        assert_ne!(a[512..], b[512..]);
        assert_eq!(b, render(true));
    }

    #[test]
    fn independent_muse_banks_share_one_clock_without_changing_rack_routing() {
        let mut rack = SynthRack::new(48_000.);
        // Leave the rack-wide Muse output off and supply an unrelated external byte.
        rack.set_muse(muse::Config { enabled:true, ..Default::default() });
        for bank in 0..=5 {
            let lane = bank as usize;
            rack.set_lane_patch(lane, LanePatch::for_machine(MachineKind::ElectroPerc));
            let patch = fpga::Patch { values:fpga::BASE, program:2, sync:0, bank, rewrite:true };
            assert!(rack.set_perc_lane_mode(lane, PercLaneMode::Fpga {patch,macro_depth:1.}));
        }
        let mut changed = [false;5];
        let mut held = [0u8;5];
        for half in 0..128 {
            let mut cv = CvFrame { run_v:10., beat:f64::from(half)*0.5, ..CvFrame::default() };
            cv.bytebus_v = leviathan_core::encode_bytebus_frame(0xa7,half%2==1);
            rack.render_stereo_with_bytebus(&cv,Some(0xa7));
            let word = |lane:usize| match &rack.voices[lane].perc {
                PercBackend::Fpga(v) => v.lut_word,
                _ => unreachable!(),
            };
            if half>0 {assert_eq!(word(0),0xa7);}
            for i in 0..5 {
                if half%2==0 {
                    let next=(rack.muse_lights()>>(8*i)) as u8;
                    changed[i] |= half>0 && next!=held[i];
                    held[i]=next;
                }
                assert_eq!(word(i+1),held[i]);
            }
        }
        assert_eq!(changed,[true;5]);
    }

    #[test]
    fn fpga_latches_on_rising_edges_even_between_notes() {
        let mut rack = SynthRack::new(48_000.);
        rack.set_lane_patch(0, LanePatch::for_machine(MachineKind::ElectroPerc));
        let patch = fpga::Patch { values: fpga::BASE, program: 2, sync: 0, bank:0, rewrite: true };
        assert!(rack.set_perc_lane_mode(0, PercLaneMode::Fpga { patch, macro_depth: 1. }));
        for (high, input, expected) in [
            (false, 5, 0), (true, 7, 7), (true, 8, 7), (false, 8, 7),
            (true, 0, 0), (false, 1, 0), (true, 52, 52),
        ] {
            let cv = CvFrame { run_v: 10., bytebus_v: leviathan_core::encode_bytebus_frame(input, high), ..CvFrame::default() };
            rack.render_stereo_with_bytebus(&cv, Some(input));
            let PercBackend::Fpga(v) = &rack.voices[0].perc else { panic!() };
            assert_eq!(v.lut_word, expected);
        }
        rack.render_stereo_with_bytebus(&CvFrame::default(), None);
        let PercBackend::Fpga(v) = &rack.voices[0].perc else { panic!() };
        assert_eq!(v.lut_word, 0);
    }

    #[test]
    fn muse_banks_clock_the_rack_and_release_it_when_disabled() {
        let mut rack = SynthRack::new(48_000.);
        let mut routing = RackRouting::default();
        routing.bytebus.enabled = true;
        assert!(rack.set_routing(routing));
        let mut cv = CvFrame { run_v: 10., ..CvFrame::default() };
        for bank in 1..=5 {
            rack.set_muse(muse::Config { enabled:true, byte_bank:bank, ..Default::default() });
            for beat in 0..16 {
                cv.beat = f64::from(beat) + 0.5;
                rack.render_stereo_with_bytebus(&cv, Some(0xff));
                let held = rack.routed_byte();
                cv.beat += 0.25;
                rack.render_stereo_with_bytebus(&cv, Some(0xff));
                assert_eq!(held, rack.routed_byte());
                cv.beat += 0.25;
                rack.render_stereo_with_bytebus(&cv, Some(0xff));
                assert_eq!(rack.routed_byte(), Some((rack.muse_lights() >> (8*(bank-1))) as u8));
            }
        }
        rack.set_muse(Default::default());
        for high in [false,true] {
            cv.bytebus_v = leviathan_core::encode_bytebus_frame(0xa7,high);
            rack.render_stereo_with_bytebus(&cv,Some(0xa7));
        }
        assert_eq!(rack.routed_byte(),Some(0xa7));
    }

    #[test]
    fn byte_route_bypass_matches_direct_bbus_and_uses_the_latched_word_when_enabled() {
        let mut rack = SynthRack::new(48_000.0);
        rack.set_lane_patch(0, LanePatch::for_machine(MachineKind::ByteBusR2r));
        let mut cv = CvFrame {
            run_v: 10.0,
            ..CvFrame::default()
        };
        cv.gate_v[0] = 10.0;
        cv.velocity_v[0] = 10.0;
        cv.pitch_v[0] = 3.0;
        let inputs = CaptureSamples::default();
        let clock = |index: usize| index % 32 == 16;
        let word = |index: usize| (index as u8).wrapping_mul(31);
        let before = core::array::from_fn::<_, 512, _>(|index| {
            rack.render_stereo_with_bytebus(&cv, Some(word(index)))
        });
        rack.reset_voices();
        rack.reset_master(0.0);
        let after = core::array::from_fn::<_, 512, _>(|index| {
            cv.bytebus_v = leviathan_core::encode_bytebus_frame(word(index), clock(index));
            rack.render_session(&cv, &inputs, None).0
        });
        assert_eq!(before, after);
        assert_eq!(rack.routed_byte(), None);

        rack.reset_voices();
        rack.reset_master(0.0);
        let mut routing = RackRouting::default();
        routing.bytebus.enabled = true;
        routing.bytebus.reset_word = 0x77;
        assert!(rack.set_routing(routing));
        let latched = core::array::from_fn::<_, 512, _>(|index| {
            cv.bytebus_v = leviathan_core::encode_bytebus_frame(word(index), clock(index));
            rack.render_session(&cv, &inputs, None).0
        });
        assert_eq!(rack.routed_byte(), Some(word(496)));
        rack.reset_voices();
        rack.reset_master(0.0);
        assert!(rack.set_routing(RackRouting::default()));
        let mut held = 0x77;
        let direct = core::array::from_fn::<_, 512, _>(|index| {
            if clock(index) {
                held = word(index);
            }
            rack.render_stereo_with_bytebus(&cv, Some(held))
        });
        assert_eq!(latched, direct);
        assert_ne!(latched, before);
    }

    #[test]
    fn captured_sampler_keeps_the_current_note_across_slot_replacement() {
        let old_frames = [[8192, -8192]; 32];
        let new_frames = [[-8192, 8192]; 32];
        let old = CaptureSample {
            generation: 1,
            rate: 48_000,
            frames: &old_frames,
        };
        let new = CaptureSample {
            generation: 2,
            rate: 48_000,
            frames: &new_frames,
        };
        let mut rack = SynthRack::new(48_000.0);
        rack.set_lane_channels([LaneChannel::dry(1.0, 0.0); NUM_LANES]);
        rack.set_lane_patch(0, LanePatch::for_machine(MachineKind::VarSampler));
        let mut routing = RackRouting::default();
        routing.inputs[0] = LaneInput::Capture;
        assert!(rack.set_routing(routing));
        rack.reset_voices();
        let mut cv = CvFrame::default();
        cv.gate_v[0] = 10.0;
        cv.velocity_v[0] = 10.0;
        let tap = Some(CaptureTap::Lane(0));
        let mut samples = CaptureSamples {
            current: Some(old),
            ..CaptureSamples::default()
        };
        let (_, before) = rack.render_session(&cv, &samples, tap);
        samples.current = Some(new);
        samples.previous[0] = Some(old);
        let (_, held) = rack.render_session(&cv, &samples, tap);
        assert_eq!(rack.capture_generations()[0], Some(1));
        assert_eq!(before, held);
        cv.retrigger_mask = 1;
        let (_, after) = rack.render_session(&cv, &samples, tap);
        assert_eq!(rack.capture_generations()[0], Some(2));
        assert_eq!(after, [-before[0], -before[1]]);
    }

    #[test]
    fn pan_is_constant_power() {
        assert_eq!(stereo_pan(0.0), [FRAC_1_SQRT_2; 2]);
        assert_eq!(stereo_pan(-1.0)[1], 0.0);
        assert_eq!(stereo_pan(1.0)[0], 0.0);
        for i in -100..=100 {
            let [l, r] = stereo_pan(i as f32 * 0.01);
            assert!((l * l + r * r - 1.0).abs() < 5e-7);
        }
    }

    #[test]
    fn live_mixer_changes_slew_then_reach_the_snapshot_values() {
        let mut rack = SynthRack::new(48_000.0);
        let mut target = DEFAULT_LANE_CHANNELS;
        target[0] = LaneChannel {
            level: 0.0,
            pan: 1.0,
            delay_send: 1.0,
            fx_send: 1.0,
        };
        rack.set_lane_channels(target);
        rack.render_stereo(&CvFrame::default());
        let actual = rack.voices[0].channel;
        let initial_level = DEFAULT_LANE_CHANNELS[0].level;
        assert!((initial_level * 0.99..initial_level).contains(&actual.level));
        assert!(actual.pan > 0.0 && actual.pan < 0.01);
        assert!((0.0..0.01).contains(&actual.delay_send));
        assert!(actual.delay_send > 0.0);
        assert_eq!(actual.fx_send, actual.delay_send);
        for _ in 0..4096 {
            rack.render_stereo(&CvFrame::default());
        }
        assert_eq!(rack.voices[0].channel, target[0]);
        assert_eq!(rack.voices[1].channel, target[1]);
    }

    #[test]
    fn lane_mute_slews_for_a_sustained_voice_and_keeps_other_lanes_audible() {
        let cv = CvFrame {
            gate_v: [10.0; NUM_LANES],
            velocity_v: [10.0; NUM_LANES],
            ..CvFrame::default()
        };
        let mut rack = SynthRack::new(48_000.0);
        let mut stems = [[0.0; 2]; NUM_LANES];
        for _ in 0..160 {
            rack.render_stereo_with_stems(&cv, &mut stems);
        }
        rack.set_lane_audible_mask(ALL_LANES_AUDIBLE & !(1 << 1));
        let mut previous = 1.0;
        for _ in 0..192 {
            rack.render_stereo_with_stems(&cv, &mut stems);
            let gain = rack.voices[1].output_gain;
            assert!(gain <= previous && previous - gain < 0.006);
            previous = gain;
        }
        assert!((0.36..0.38).contains(&previous));
        assert_eq!(rack.voices[0].output_gain, 1.0);
        for _ in 0..3000 {
            rack.render_stereo_with_stems(&cv, &mut stems);
        }
        assert_eq!(stems[1], [0.0; 2]);
        assert!(stems[0].iter().any(|value| value.abs() > 1e-5));

        rack.set_lane_audible_mask(ALL_LANES_AUDIBLE);
        rack.render_stereo_with_stems(&cv, &mut stems);
        assert!((0.0..0.006).contains(&rack.voices[1].output_gain));
        assert!(rack.voices[1].prev_gate);
    }

    #[test]
    fn upper_lanes_play_step_locks_and_follow_sweeps_and_the_audible_mask() {
        let mut rack = SynthRack::new(48_000.0);
        let sweep = LaneSweep { level: Some([0.0, 1.0]), ..Default::default() };
        let mut sweeps = [None; NUM_LANES];
        let mut cv = CvFrame { run_v: 10.0, ..CvFrame::default() };
        for lane in [6, 7] {
            cv.gate_v[lane] = 10.0;
            cv.velocity_v[lane] = 10.0;
            cv.locks[lane].machine = MachineKind::FourOpFm as i16;
            cv.locks[lane].mask = 1;
            cv.locks[lane].values[0] = 0.8;
            sweeps[lane] = Some(sweep);
        }
        rack.set_lane_sweeps(sweeps);
        let mut stems = [[0.0; 2]; NUM_LANES];
        rack.render_stereo_with_stems(&cv, &mut stems);
        assert_eq!(stems, [[0.0; 2]; NUM_LANES]);

        cv.beat = 2.0;
        let mut peak = [0.0_f32; NUM_LANES];
        for _ in 0..256 {
            rack.render_stereo_with_stems(&cv, &mut stems);
            for lane in [6, 7] {
                assert_eq!(rack.voices[lane].active_machine, Some(MachineKind::FourOpFm));
                peak[lane] = peak[lane].max(stems[lane][0].abs());
            }
        }
        assert!(peak[6] > 0.01 && peak[7] > 0.01);

        rack.set_lane_audible_mask(1 << 7);
        for _ in 0..3000 {
            rack.render_stereo_with_stems(&cv, &mut stems);
        }
        assert_eq!(stems[6], [0.0; 2]);
        assert!(stems[7][0].abs() > 1e-5);
    }

    #[test]
    fn synth_rack_renders_fm_and_sampler_sound_locks() {
        let mut pat = Pattern::default();
        pat.lanes[1][0] = NoteCell {
            active: true,
            midi: 64,
            velocity: 118,
            lock: SoundLock {
                machine: MachineKind::FourOpFm as i16,
                mask: 0b0111_1011,
                values: [0.55, 0.80, 0.70, 0.0, 0.55, 0.30, 0.50, 0.15],
            },
            ..NoteCell::default()
        };
        pat.lanes[4][0] = NoteCell {
            active: true,
            midi: 57,
            velocity: 120,
            lock: SoundLock {
                machine: MachineKind::VarSampler as i16,
                mask: 0b1111_1011,
                values: [0.70, 0.18, 0.65, 0.60, 0.10, 0.45, 0.35, 0.80],
            },
            ..NoteCell::default()
        };

        let mut eval = TrackerEvaluator::new(EngineConfig::default());
        eval.playing = true;
        let mut rack = SynthRack::new(48_000.0);

        let mut energy = 0.0_f32;
        for _ in 0..512 {
            let cv = eval.step_sample(&pat);
            let (l, r) = rack.render_stereo(&cv);
            assert!(l.is_finite() && r.is_finite());
            energy += l.abs() + r.abs();
        }
        assert!(energy > 0.25);
    }

    #[test]
    fn master_bounds_hot_eight_lane_chords_and_reports_the_overload() {
        let lock = SoundLock {
            machine: MachineKind::AcidLead as i16,
            mask: 0b101,
            values: [0.98, 0.0, 0.88, 0.0, 0.0, 0.0, 0.0, 0.0],
        };
        let cv = CvFrame {
            pitch_v: [-12, -8, -5, 0, 4, 7, 12, 16].map(|semitones| semitones as f32 / 12.0),
            gate_v: [10.0; NUM_LANES],
            velocity_v: [10.0; NUM_LANES],
            locks: [lock; NUM_LANES],
            ..CvFrame::default()
        };
        let mut rack = SynthRack::new(48_000.0);
        rack.reset_master(1.0);
        for _ in 0..8192 {
            let (left, right) = rack.render_stereo(&cv);
            assert!((-1.0..=1.0).contains(&left));
            assert!((-1.0..=1.0).contains(&right));
        }
        let peaks = rack.master_peaks();
        assert_eq!(peaks.clipped, [true, true], "{peaks:?}");
        assert!(peaks.output.iter().all(|peak| *peak > 0.9));
    }

    #[test]
    fn calibration_narrows_factory_peak_spread() {
        let render_peaks = |enabled: bool| {
            let mut lows = f32::INFINITY;
            let mut highs = 0.0_f32;
            let mut rack = SynthRack::new(48_000.0);
            rack.set_lane_channels([LaneChannel::dry(0.8, 0.0); NUM_LANES]);
            rack.set_lane_audible_mask(1);
            rack.set_voice_calibration(enabled);
            for machine in MachineKind::ALL {
                // This survey measures machines with a self-contained patch.
                // PCM-dependent instruments are exercised with populated
                // banks in their capture/host fixtures; empty memory is silent.
                // The Ion's lane machines live in host storage, as on export.
                if matches!(machine, MachineKind::OtisKit | MachineKind::DroidGranular | MachineKind::DroidImprint | MachineKind::Ion) {
                    continue;
                }
                let patch = if enabled {
                    LanePatch::for_machine_with_calibration(machine)
                } else {
                    LanePatch::for_machine(machine)
                };
                rack.set_lane_patch(0, patch);
                rack.reset_voices();
                rack.reset_master(0.0);
                let mut cv = CvFrame {
                    run_v: 10.0,
                    bytebus_v: leviathan_core::encode_bytebus_frame(1, false),
                    ..CvFrame::default()
                };
                cv.gate_v[0] = 10.0;
                cv.velocity_v[0] = 10.0;
                let mut peak = 0.0_f32;
                for i in 0..12_000 {
                    if i == 6_000 {
                        cv.gate_v[0] = 0.0;
                    }
                    let (left, right) = rack.render_stereo(&cv);
                    assert!(left.is_finite() && right.is_finite());
                    peak = peak.max(left.abs()).max(right.abs());
                }
                assert!(peak > 0.01, "{machine:?} {peak}");
                lows = lows.min(peak);
                highs = highs.max(peak);
            }
            highs / lows
        };
        let legacy = render_peaks(false);
        let calibrated = render_peaks(true);
        assert!(calibrated < 0.65 * legacy, "{legacy} -> {calibrated}");
    }

    #[test]
    fn pendulum_counter_bounces_cleanly() {
        let mut ctr = ByteBusCounter {
            mode: CounterMode::Pendulum,
            modulus: 3,
            ..ByteBusCounter::default()
        };
        let mut seq = [0u8; 5];
        for slot in &mut seq {
            ctr.step(false, false);
            *slot = ctr.step(true, false);
        }
        assert_eq!(seq, [1, 2, 1, 0, 1]);
    }
    #[test]
    fn opz_backend_is_explicit_and_retains_both_patches() {
        let mut rack=SynthRack::new(48000.0);
        let mut opm=ym2151::OpmChannelPatch::default();
        opm.alg=7;
        let opz=ym2414::Tx81zCleanPreset::DarksideReese.patch();
        assert_eq!(rack.opz_fm_lanes(),0);
        assert!(rack.set_fm_backends(0,false,true,opm,opz));
        assert!(!rack.set_fm_backends(0,true,true,opm,opz));
        let mut invalid=opz;invalid.ops[0].waveform=8;
        assert!(!rack.set_fm_backends(0,false,true,opm,invalid));
        rack.reset_voices();
        assert_eq!(rack.opz_fm_lanes(),1);
        assert_eq!(rack.fm_lane_patch(0),Some(opm));
        assert_eq!(rack.opz_lane_patch(0),Some(opz));
        rack.set_lane_patch(0,LanePatch::for_machine(MachineKind::FourOpFm));
        let mut cv=CvFrame::default();
        cv.gate_v[0]=10.0;cv.velocity_v[0]=10.0;
        let mut energy=0.0;
        for _ in 0..2048{
            let (_,sample)=rack.render_session(&cv,&CaptureSamples::default(),Some(CaptureTap::Lane(0)));
            assert!(sample.iter().all(|x|x.is_finite()));
            energy+=sample[0]*sample[0];
        }
        assert!(energy>0.01);
        assert!(matches!(&rack.voices[0].cz_chip_voice,ChipBackend::Opz(..)));
        assert!(rack.set_fm_backends(0,false,false,opm,opz));
        rack.render_stereo(&cv);
        assert!(matches!(&rack.voices[0].cz_chip_voice,ChipBackend::Opm(..)));
        assert_eq!(rack.opz_lane_patch(0),Some(opz));
        assert_eq!(rack.fm_lane_patch(0),Some(opm));
    }
    #[test]
    fn native_fm4_retains_register_patch_across_resets_and_cz_switches() {
        let mut rack = SynthRack::new(48_000.0);
        let mut patch = ym2151::OpmChannelPatch::default();
        patch.alg = 7;
        patch.ops[0].tl = 12;
        let tone = cz_env::CzTonePatch::default();
        rack.set_fm_lane_config(0,false,patch);
        rack.set_cz_lane_config(0,true,Some(tone));
        rack.reset_voices();
        assert_eq!(rack.fm_lane_patch(0),Some(patch));
        assert_eq!(rack.cz_lane_tone(0),Some(tone));
        assert_eq!(rack.legacy_fm_lanes(),0);
        let mut cv = CvFrame::default();
        cv.gate_v[0]=10.0; cv.velocity_v[0]=10.0;
        rack.set_lane_patch(0,LanePatch::for_machine(MachineKind::FourOpFm));
        let mut energy=0.0;
        for _ in 0..1024 {
            let (l,r)=rack.render_stereo(&cv);
            assert!(l.is_finite() && r.is_finite());
            energy += l.abs()+r.abs();
        }
        assert!(energy>0.1);
        assert!(matches!(&rack.voices[0].cz_chip_voice,ChipBackend::Opm(..)));
        assert_eq!(rack.cz_lane_tone(0),Some(tone));
        rack.set_lane_patch(0,LanePatch::for_machine(MachineKind::CzPhaseDist));
        rack.render_stereo(&cv);
        assert!(matches!(&rack.voices[0].cz_chip_voice,ChipBackend::Tone(..)));
        assert_eq!(rack.fm_lane_patch(0),Some(patch));
    }

    #[test]
    fn dual_lanes_same_machine_render_independent_base_patches() {
        let mut rack = SynthRack::new(48_000.0);
        let mut patch_a = LanePatch::for_machine(MachineKind::FourOpFm);
        patch_a.params[1] = 0.05;
        let mut patch_b = LanePatch::for_machine(MachineKind::FourOpFm);
        patch_b.params[1] = 0.95;
        // This historical test exercises the legacy macro backend explicitly.
        for lane in 0..2 { rack.set_fm_lane_config(lane,true,ym2151::OpmChannelPatch::default()); }
        rack.set_lane_patch(0, patch_a);
        rack.set_lane_patch(1, patch_b);

        let mut cv = CvFrame::default();
        cv.gate_v[0] = 5.0;
        cv.gate_v[1] = 5.0;
        cv.velocity_v[0] = 8.0;
        cv.velocity_v[1] = 8.0;

        let mut energy_a = 0.0_f32;
        let mut energy_b = 0.0_f32;
        let mut diff_energy = 0.0_f32;
        let mut stems = [[0.0_f32; 2]; NUM_LANES];
        for _ in 0..256 {
            let (l, r) = rack.render_stereo_with_stems(&cv, &mut stems);
            assert!(l.is_finite() && r.is_finite());
            let a = stems[0][0] + stems[0][1];
            let b = stems[1][0] + stems[1][1];
            energy_a += a * a;
            energy_b += b * b;
            diff_energy += (a - b) * (a - b);
        }
        assert!(energy_a > 1e-4);
        assert!(energy_b > 1e-4);
        assert!(diff_energy > 1e-3);
    }

    #[test]
    fn gendyn_tracker_locks_replay_and_chip_programs_survive_switches() {
        let mut rack = SynthRack::new(48_000.0);
        let tone = cz_env::CzTonePatch::default();
        rack.voices[0].cz_chip_voice.set_tone(Some(tone));
        let opm = rack.voices[0].cz_chip_voice.opm_patch();
        rack.set_lane_patch(0, LanePatch::for_machine(MachineKind::Gendyn));
        let mut render = |walk: f32| {
            rack.reset_voices();
            rack.reset_master(0.0);
            let mut cv = CvFrame { run_v: 10.0, ..Default::default() };
            cv.velocity_v[0] = 10.0;
            cv.gate_v[0] = 10.0;
            cv.locks[0].mask = 3;
            cv.locks[0].values[0] = walk;
            let mut audio = [0.0; 1024];
            for x in &mut audio { *x = rack.render_stereo(&cv).0; }
            cv.locks[0].machine = MachineKind::CzPhaseDist as i16;
            rack.render_stereo(&cv);
            assert_eq!(rack.voices[0].cz_chip_voice.tone(), Some(tone));
            assert_eq!(rack.voices[0].cz_chip_voice.opm_patch(), opm);
            audio
        };
        let a = render(0.65);
        assert_eq!(a, render(0.65));
        assert_ne!(a, render(0.0));
    }

    #[test]
    fn machine_spec_slugs_and_masked_step_locks_preserve_base_patch() {
        for (id, kind) in MachineKind::ALL.into_iter().enumerate() {
            assert_eq!(MachineKind::from_id(id), kind);
            assert_eq!(usize::from(kind.spec().id), id);
            assert_eq!(MachineKind::from_slug(kind.slug()), Some(kind));
            assert_eq!(kind.short_name(), kind.spec().badge);
            assert!(LanePatch::for_machine(kind).is_valid());
        }
        for (kind, id, slug, badge) in [
            (MachineKind::VastFunSynth, 9, "vast", "VAST"),
            (MachineKind::ElectroPerc, 10, "perc", "PERC"),
            (MachineKind::WestCoastLpg, 11, "west", "WEST"),
            (MachineKind::OtisTranswave, 12, "otis", "OTIS"),
            (MachineKind::ByteBusR2r, 13, "bbus", "BBUS"),
            (MachineKind::OtisTwin, 14, "otis2", "OT2"),
            (MachineKind::Fs77FormantFm, 15, "fs77", "FS77"),
            (MachineKind::VastTriple, 16, "k26", "K26"),
            (MachineKind::OtisKit, 17, "okit", "OKIT"),
            (MachineKind::AnalogDrum, 18, "anadrum", "ANDR"),
            (MachineKind::DigitalWave, 19, "digiwave", "DGWV"),
            (MachineKind::FmPercussion, 20, "fmperc", "FMPC"),
            (MachineKind::Ensemble, 21, "ens", "ENS"),
            (MachineKind::Bass, 22, "bass", "BASS"),
            (MachineKind::Sid, 23, "sid", "SID"),
            (MachineKind::DroidFoldedPhase, 24, "droid_fold", "DFLD"),
            (MachineKind::DroidFm, 25, "droid_fm", "DFM2"),
            (MachineKind::DroidInharmonic, 26, "droid_inharm", "DINH"),
            (MachineKind::DroidPhaseFeedback, 27, "droid_feedback", "DPFB"),
            (MachineKind::DroidResonator, 28, "droid_resonator", "DRES"),
            (MachineKind::DroidCoupledPhase, 29, "droid_coupled", "DCPH"),
            (MachineKind::DroidNeural, 30, "droid_neural", "DNEU"),
            (MachineKind::DroidRecurrent, 31, "droid_recurrent", "DREC"),
            (MachineKind::DroidGranular, 32, "droid_granular", "DGRN"),
            (MachineKind::DroidImprint, 33, "droid_imprint", "DIMP"),
            (MachineKind::PrismHarp, 37, "prism", "HARP"),
            (MachineKind::Gendyn, 36, "gendyn", "GEND"),
        ] {
            assert_eq!((kind.spec().id, kind.slug(), kind.short_name()), (id, slug, badge));
        }
        let mut patch = LanePatch::for_machine(MachineKind::ChordStab);
        patch.params[0] = 0.90;
        patch.params[2] = 0.80;
        let mut step_lock = SoundLock::default();
        step_lock.mask = 1 << 2;
        step_lock.values[2] = 0.12;
        let resolved = patch.resolve_lock(&step_lock);
        assert_eq!(resolved.machine, MachineKind::ChordStab as i16);
        assert!((resolved.values[0] - 0.90).abs() < 1e-6);
        assert!((resolved.values[2] - 0.12).abs() < 1e-6);
        assert!(MachineKind::is_step_lock_valid(-1));
        assert!(!MachineKind::is_step_lock_valid(-2));
        assert!(!MachineKind::is_step_lock_valid(MACHINE_COUNT as i16));
        assert_eq!(
            MachineKind::from_patch_and_lock(
                &patch,
                &SoundLock {
                    machine: i16::MAX,
                    ..SoundLock::default()
                },
            ),
            patch.machine
        );
    }

    #[test]
    fn rack_uses_clocked_zero_until_the_next_publication() {
        let mut rack = SynthRack::new(48_000.0);
        rack.set_lane_patch(0, LanePatch::for_machine(MachineKind::ByteBusR2r));
        let mut cv = CvFrame::default();
        cv.gate_v[0] = 10.0;
        cv.velocity_v[0] = 10.0;
        let render = |rack: &mut SynthRack, unpublished| {
            rack.reset_voices();
            rack.reset_master(0.0);
            let mut receiver = ByteBusReceiver::default();
            let mut samples = [0.0; 256];
            for (i, sample) in samples.iter_mut().enumerate() {
                let byte = if i < 128 { 0 } else { unpublished };
                let raw = leviathan_core::encode_bytebus_frame(byte, i == 0);
                let word = receiver.step(ByteBusSource::Clocked, &raw);
                *sample = rack.render_stereo_with_bytebus(&cv, word).0;
            }
            samples
        };
        let held = render(&mut rack, 0);
        assert!(held.iter().any(|sample| sample.abs() > 0.03));
        assert_eq!(render(&mut rack, 0xf7), held);
    }

    #[test]
    fn expansion_lanes_render_independently_and_keep_release_until_next_gate() {
        let mut rack = SynthRack::new(48_000.0);
        let engines = [
            MachineKind::CzPhaseDist,
            MachineKind::PolivoksSub,
            MachineKind::VastFunSynth,
            MachineKind::ElectroPerc,
            MachineKind::WestCoastLpg,
            MachineKind::OtisTranswave,
            MachineKind::OtisTwin,
            MachineKind::Fs77FormantFm,
        ];
        for (lane, engine) in engines.into_iter().enumerate() {
            rack.set_lane_patch(lane, LanePatch::for_machine(engine));
        }
        let mut stems = [[0.0; 2]; NUM_LANES];
        rack.render_stereo_with_stems(&CvFrame::default(), &mut stems);
        assert_eq!(stems, [[0.0; 2]; NUM_LANES]);

        let mut cv = CvFrame::default();
        for lane in 0..engines.len() {
            cv.gate_v[lane] = 10.0;
            cv.velocity_v[lane] = 10.0;
        }
        let mut energy = [0.0_f32; NUM_LANES];
        for _ in 0..1024 {
            rack.render_stereo_with_stems(&cv, &mut stems);
            for (sum, stem) in energy.iter_mut().zip(stems) {
                assert!(stem.iter().all(|sample| sample.is_finite()));
                *sum += stem[0].abs() + stem[1].abs();
            }
        }
        assert!(energy.iter().all(|&sum| sum > 0.1));
        assert_eq!(
            rack.voices[0].active_machine,
            Some(MachineKind::CzPhaseDist)
        );
        assert_eq!(
            rack.voices[2].active_machine,
            Some(MachineKind::VastFunSynth)
        );

        cv.gate_v[0] = 0.0;
        cv.locks[0].machine = MachineKind::PolivoksSub as i16;
        rack.render_stereo_with_stems(&cv, &mut stems);
        assert_eq!(
            rack.voices[0].active_machine,
            Some(MachineKind::CzPhaseDist)
        );
        assert!(stems[0][0].abs() > 1e-5);
        cv.gate_v[0] = 10.0;
        rack.render_stereo_with_stems(&cv, &mut stems);
        assert_eq!(
            rack.voices[0].active_machine,
            Some(MachineKind::PolivoksSub)
        );

        rack.set_lane_patch(0, LanePatch::for_machine(MachineKind::VastFunSynth));
        cv.locks[0] = SoundLock::default();
        cv.gate_v[0] = 0.0;
        rack.render_stereo_with_stems(&cv, &mut stems);
        assert_eq!(stems[0], [0.0; 2]);
        assert_eq!(
            rack.voices[2].active_machine,
            Some(MachineKind::VastFunSynth)
        );
    }

    const DROID_MACHINES: [MachineKind; 4] = [
        MachineKind::DroidFoldedPhase,
        MachineKind::DroidFm,
        MachineKind::DroidInharmonic,
        MachineKind::DroidPhaseFeedback,
    ];

    #[test]
    fn droid_lanes_keep_release_until_a_new_gate_and_reset_shared_state() {
        let mut rack = SynthRack::new(48_000.0);
        for (lane, machine) in DROID_MACHINES.into_iter().enumerate() {
            rack.set_lane_patch(lane, LanePatch::for_machine(machine));
        }
        let mut cv = CvFrame::default();
        let mut stems = [[0.0_f32; 2]; NUM_LANES];
        rack.render_stereo_with_stems(&cv, &mut stems);
        assert_eq!(stems, [[0.0; 2]; NUM_LANES]);
        for lane in 0..DROID_MACHINES.len() {
            cv.gate_v[lane] = 10.0;
            cv.velocity_v[lane] = 10.0;
        }
        let mut energy = [0.0_f32; 4];
        let mut difference = [0.0_f32; 3];
        for _ in 0..1024 {
            rack.render_stereo_with_stems(&cv, &mut stems);
            for lane in 0..4 {
                assert!(stems[lane].iter().all(|sample| sample.is_finite()));
                assert_eq!(stems[lane][0], stems[lane][1], "centered lane {lane}");
                energy[lane] += stems[lane][0].abs();
                if lane > 0 {
                    difference[lane - 1] += (stems[lane][0] - stems[0][0]).abs();
                }
            }
        }
        assert!(energy.into_iter().all(|sum| sum > 0.1));
        assert!(difference.into_iter().all(|sum| sum > 0.1));

        // A future step's machine selection cannot replace the releasing note.
        cv.gate_v[0] = 0.0;
        cv.locks[0].machine = MachineKind::DroidFm as i16;
        let mut tail_energy = 0.0_f32;
        for _ in 0..128 {
            rack.render_stereo_with_stems(&cv, &mut stems);
            assert_eq!(rack.voices[0].active_machine, Some(MachineKind::DroidFoldedPhase));
            tail_energy += stems[0][0].abs();
        }
        assert!(tail_energy > 0.01);
        cv.gate_v[0] = 10.0;
        rack.render_stereo_with_stems(&cv, &mut stems);
        assert_eq!(rack.voices[0].active_machine, Some(MachineKind::DroidFm));

        // An explicit patch change clears the shared Droid state immediately.
        rack.set_lane_patch(0, LanePatch::for_machine(MachineKind::DroidInharmonic));
        cv.gate_v[0] = 0.0;
        cv.locks[0] = SoundLock::default();
        rack.render_stereo_with_stems(&cv, &mut stems);
        assert_eq!(stems[0], [0.0; 2]);
        assert_eq!(rack.voices[0].active_machine, None);
        assert_eq!(rack.voices[3].active_machine, Some(MachineKind::DroidPhaseFeedback));

        rack.reset_voices();
        cv.gate_v = [0.0; NUM_LANES];
        rack.render_stereo_with_stems(&cv, &mut stems);
        assert_eq!(stems, [[0.0; 2]; NUM_LANES]);
    }

    #[test]
    fn droid_macro_controls_match_base_patch_edits_with_masked_step_locks() {
        use leviathan_core::control::{ControlTarget, ControlValue};

        for machine in DROID_MACHINES {
            let mut rack = SynthRack::new(48_000.0);
            let base = LanePatch::for_machine(machine);
            for lane in 0..3 { rack.set_lane_patch(lane, base); }
            let mut cv = CvFrame::default();
            for lane in 0..3 {
                cv.gate_v[lane] = 10.0;
                cv.velocity_v[lane] = 10.0;
            }
            let mut stems = [[0.0_f32; 2]; NUM_LANES];
            let mut difference = 0.0_f32;
            for frame in 0..1536 {
                if frame == 256 {
                    cv.controls.values[0] = ControlValue {
                        target: ControlTarget::Voice { lane: 0, parameter: control::VOICE_MACRO_BASE },
                        base_mix: 0.0, offset: 0.85, ..Default::default()
                    };
                    let mut equivalent = base;
                    equivalent.params[0] = 0.85;
                    rack.set_lane_patch(1, equivalent);
                }
                if frame == 768 {
                    for lane in 0..3 {
                        cv.locks[lane].mask = 1 << 1;
                        cv.locks[lane].values[1] = 0.9;
                    }
                }
                if frame == 1024 { cv.gate_v = [0.0; NUM_LANES]; }
                rack.render_stereo_with_stems(&cv, &mut stems);
                assert_eq!(stems[0], stems[1], "{machine:?} frame {frame}");
                if frame >= 256 { difference += (stems[0][0] - stems[2][0]).abs(); }
            }
            assert!(difference > 0.1, "{machine:?} must respond without retriggering");
            assert_eq!(rack.lane_patch(0), base, "score controls must preserve the saved base");
        }
    }

    #[test]
    fn droid_retrigger_and_control_reset_reach_the_running_voice() {
        use leviathan_core::control::{ControlAction, ControlTarget, ControlValue};

        let bank = SampleBank::new();
        for machine in DROID_MACHINES {
            let patch = LanePatch::for_machine(machine);
            let mut voice = VoiceState::default();
            let mut cv = CvFrame::default();
            cv.gate_v[0] = 10.0;
            cv.velocity_v[0] = 10.0;
            for _ in 0..512 { raw_control_voice(&mut voice, &patch, &cv, &bank); }
            let mut untriggered = voice.clone();
            let mut difference = 0.0_f32;
            for frame in 0..256 {
                let expected = raw_control_voice(&mut untriggered, &patch, &cv, &bank);
                let mut retriggered = cv;
                if frame == 0 { retriggered.retrigger_mask = 1; }
                let actual = raw_control_voice(&mut voice, &patch, &retriggered, &bank);
                difference += (actual - expected).abs();
            }
            assert!(difference > 0.1, "{machine:?} must honor a retrigger with gate held high");

            cv.gate_v[0] = 0.0;
            cv.controls.values[0] = ControlValue {
                target: ControlTarget::Voice { lane: 0, parameter: 0 },
                action: ControlAction::Reset, ..Default::default()
            };
            assert_eq!(raw_control_voice(&mut voice, &patch, &cv, &bank), 0.0);
            cv.controls = Default::default();
            cv.gate_v[0] = 10.0;
            let mut fresh = VoiceState::default();
            for _ in 0..128 {
                assert_eq!(raw_control_voice(&mut voice, &patch, &cv, &bank),
                    raw_control_voice(&mut fresh, &patch, &cv, &bank), "{machine:?} clean restart");
            }
        }
    }

    #[test]
    fn droid_spillover_keeps_primary_xy_slew_but_engine_changes_and_reset_clear_it() {
        use leviathan_core::control::{ControlTarget, ControlValue};

        std::thread::Builder::new().stack_size(4 * 1024 * 1024).spawn(|| {
            for (index, machine) in DROID_MACHINES.into_iter().enumerate() {
                let tails = core::cell::RefCell::new(ReleaseTails::default());
                let inputs = CaptureSamples { release_tails: Some(&tails), ..Default::default() };
                let mut rack = SynthRack::new(48_000.0);
                for lane in 0..2 { rack.set_lane_patch(lane, LanePatch::for_machine(machine)); }
                rack.set_release_spillover(1);
                let mut cv = CvFrame::default();
                for lane in 0..2 {
                    cv.gate_v[lane] = 10.0;
                    cv.velocity_v[lane] = 10.0;
                }
                let set_xy = |cv: &mut CvFrame, xy: [f32; 2]| {
                    for lane in 0..2 {
                        for (slot, value) in xy.into_iter().enumerate() {
                            cv.controls.values[lane * 2 + slot] = ControlValue {
                                target: ControlTarget::Voice {
                                    lane: lane as u8,
                                    parameter: control::VOICE_MACRO_BASE + slot as u16,
                                },
                                base_mix: 0.0, offset: value, ..Default::default()
                            };
                        }
                    }
                };
                for frame in 0..768 {
                    cv.retrigger_mask = 0;
                    if frame == 256 || frame == 384 {
                        set_xy(&mut cv, if frame == 256 { [0.95, 0.05] } else { [0.1, 0.9] });
                        cv.retrigger_mask = 3;
                        cv.pitch_v[0] += 0.25;
                        cv.pitch_v[1] += 0.25;
                    }
                    rack.render_session(&cv, &inputs, None);
                    assert_eq!(rack.voices[0].droid.xy(), rack.voices[1].droid.xy(),
                        "{machine:?} frame {frame}: spillover must not change primary control slew");
                    if frame == 256 {
                        assert!(rack.voices[0].droid.xy()[0] < 0.3, "new X target must slew");
                        assert!(rack.voices[0].droid.xy()[1] > 0.3, "new Y target must slew");
                        assert_eq!(tails.borrow().mask & 1, 1);
                    }
                }

                // A different engine starts at its authored controls even when
                // a release tail from the old engine is retained.
                let next = DROID_MACHINES[(index + 1) % DROID_MACHINES.len()];
                for lane in 0..2 { cv.locks[lane].machine = next as i16; }
                cv.retrigger_mask = 3;
                set_xy(&mut cv, [0.65, 0.15]);
                rack.render_session(&cv, &inputs, None);
                for lane in 0..2 {
                    assert_eq!(rack.voices[lane].active_machine, Some(next));
                    assert_eq!(rack.voices[lane].droid.xy(), [0.65, 0.15]);
                }

                // Global reset must also discard the carried controls and tail.
                rack.reset_voices();
                cv.retrigger_mask = 0;
                set_xy(&mut cv, [0.8, 0.2]);
                rack.render_session(&cv, &inputs, None);
                for lane in 0..2 { assert_eq!(rack.voices[lane].droid.xy(), [0.8, 0.2]); }
                assert_eq!(tails.borrow().mask & 1, 0);
            }
        }).unwrap().join().unwrap();
    }

    #[test]
    fn droid_graph_spillover_shares_one_part_clock_and_preserves_retired_settings() {
        use leviathan_core::control::{ControlAction, ControlTarget, ControlValue};
        std::thread::Builder::new().stack_size(4 * 1024 * 1024).spawn(|| {
            let machines = [MachineKind::DroidResonator, MachineKind::DroidCoupledPhase,
                MachineKind::DroidNeural, MachineKind::DroidRecurrent];
            for (index, machine) in machines.into_iter().enumerate() {
                let tails = core::cell::RefCell::new(ReleaseTails::default());
                let inputs = CaptureSamples { release_tails: Some(&tails), ..Default::default() };
                let mut rack = SynthRack::new(48_000.0);
                let mut patch = LanePatch::for_machine(machine);
                patch.params[4] = 1.0;
                for lane in 0..2 { rack.set_lane_patch(lane, patch); }
                rack.set_release_spillover(1);
                let mut cv = CvFrame::default();
                for lane in 0..2 { cv.gate_v[lane] = 10.0; cv.velocity_v[lane] = 10.0; }
                for frame in 0..2048 {
                    cv.retrigger_mask = if frame == 513 || frame == 1027 { 3 } else { 0 };
                    if frame >= 513 {
                        for lane in 0..2 {
                            cv.controls.values[lane] = ControlValue {
                                target: ControlTarget::Voice { lane: lane as u8, parameter: control::VOICE_MACRO_BASE },
                                base_mix: 0.0, offset: 0.9, ..Default::default()
                            };
                        }
                    }
                    rack.render_session(&cv, &inputs, None);
                    assert_eq!(rack.droid_parts[0].clock(), frame + 1);
                    assert_eq!(rack.droid_parts[0].clock(), rack.droid_parts[1].clock());
                    assert_eq!(rack.droid_parts[0].controls(), rack.droid_parts[1].controls());
                    assert_eq!(rack.droid_parts[0].spectrum_sample(0.173, 0.01),
                        rack.droid_parts[1].spectrum_sample(0.173, 0.01));
                    if frame == 513 {
                        assert!(rack.droid_parts[0].controls()[0] < 0.3);
                        assert_eq!(tails.borrow().mask & 1, 1);
                    }
                }
                // A different machine gets a fresh live part; the retired note
                // continues its old source, shared clock and last parameters.
                cv.controls = Default::default();
                let next = machines[(index + 1) % machines.len()];
                cv.locks[0].machine = next as i16;
                cv.locks[0].mask = 1;
                cv.locks[0].values[0] = 0.65;
                cv.retrigger_mask = 1;
                rack.render_session(&cv, &inputs, None);
                assert_eq!(rack.voices[0].active_machine, Some(next));
                assert_eq!(rack.droid_parts[0].clock(), 1);
                assert_eq!(rack.droid_parts[0].controls()[0], 0.65);
                {
                    let saved = tails.borrow();
                    assert_eq!(saved.voices[0].active_machine, Some(machine));
                    assert_eq!(saved.droid_parts[0].clock(), 2049);
                    assert_eq!(saved.voices[0].droid_graph.parameters().shaper, droid_graph::Shaper::Saturate);
                    assert_eq!(saved.voices[0].droid_graph.parameters().xyzw[0], 0.9);
                }
                // One lane Reset clears both live and retired graph state.
                cv.gate_v[0] = 0.0;
                cv.retrigger_mask = 0;
                cv.controls.values[0] = ControlValue {
                    target: ControlTarget::Voice { lane: 0, parameter: 0 },
                    action: ControlAction::Reset, ..Default::default()
                };
                rack.render_session(&cv, &inputs, None);
                assert!(!rack.voices[0].droid_graph.active());
                assert_eq!(tails.borrow().mask & 1, 0);
                assert_eq!(rack.droid_parts[1].clock(), 2050);
                rack.reset_voices();
                assert_eq!(rack.droid_parts[0].clock(), 0);
                assert_eq!(rack.droid_parts[1].clock(), 0);
            }
        }).unwrap().join().unwrap();
    }

    #[test]
    fn droid_graph_tail_does_not_rewind_when_engine_changes_without_a_gate_edge() {
        std::thread::Builder::new().stack_size(4 * 1024 * 1024).spawn(|| {
            let tails = core::cell::RefCell::new(ReleaseTails::default());
            let inputs = CaptureSamples { release_tails: Some(&tails), ..Default::default() };
            let mut rack = SynthRack::new(48_000.0);
            rack.set_lane_patch(0, LanePatch::for_machine(MachineKind::DroidRecurrent));
            rack.set_release_spillover(1);
            let mut cv = CvFrame::default();
            cv.gate_v[0] = 10.0;
            cv.velocity_v[0] = 10.0;
            for frame in 0..1024 {
                cv.retrigger_mask = if frame == 256 { 1 } else { 0 };
                if frame >= 512 { cv.locks[0].mask = 1; cv.locks[0].values[0] = 0.9; }
                rack.render_session(&cv, &inputs, None);
            }
            let mut expected = rack.droid_parts[0].clone();
            let retained_params = tails.borrow().voices[0].droid_graph.parameters();
            expected.advance(retained_params, 48_000.0, true);
            cv.locks[0].machine = MachineKind::AcidLead as i16;
            rack.render_session(&cv, &inputs, None);
            let saved = tails.borrow();
            assert_eq!(saved.voices[0].active_machine, Some(MachineKind::DroidRecurrent));
            assert_eq!(saved.droid_parts[0].clock(), 1025);
            assert_eq!(saved.droid_parts[0].controls(), expected.controls());
            assert_eq!(saved.droid_parts[0].spectrum_sample(0.173, 0.01), expected.spectrum_sample(0.173, 0.01));
        }).unwrap().join().unwrap();
    }

    #[test]
    fn droid_graph_macro_morph_and_step_locks_match_authored_parameters() {
        use leviathan_core::control::{ControlTarget, ControlValue};
        use leviathan_core::morph::{MorphBank, MorphEntry};
        use leviathan_core::morph_compiled::CompiledMorph;
        std::thread::Builder::new().stack_size(4 * 1024 * 1024).spawn(|| {
            for machine in [MachineKind::DroidResonator, MachineKind::DroidCoupledPhase,
                MachineKind::DroidNeural, MachineKind::DroidRecurrent] {
                let mut rack = SynthRack::new(48_000.0);
                let patch = LanePatch::for_machine(machine);
                rack.set_lane_patch(0, patch);
                rack.set_lane_patch(1, patch);
                let mut cv = CvFrame::default();
                for lane in 0..2 { cv.gate_v[lane] = 10.0; cv.velocity_v[lane] = 8.0; }
                let target = ControlTarget::Voice { lane: 0, parameter: control::VOICE_MACRO_BASE };
                let mut bank = MorphBank { active_a: 0, active_b: 1, ..Default::default() };
                bank.snapshots[1].entries[0] = MorphEntry { target, value: 0.8, depth: 1.0 };
                let morph = CompiledMorph::new(&bank);
                for frame in 0..1536 {
                    let amount = (frame.min(1024) as f32) / 1024.0;
                    cv.controls.values[0] = ControlValue { target, base_mix: 0.0, offset: 0.4, ..Default::default() };
                    let mut authored = patch;
                    authored.params[0] = control::resolve_scalar(patch.params[0], target, &cv.controls, Some(&morph), amount);
                    rack.set_lane_patch(1, authored);
                    // A masked note lock owns the destination over both sources.
                    if frame == 512 || frame == 1024 {
                        cv.retrigger_mask = 3;
                        for lane in 0..2 {
                            cv.locks[lane].mask = if frame == 512 { 1 } else { 0 };
                            cv.locks[lane].values[0] = 0.2;
                        }
                    } else { cv.retrigger_mask = 0; }
                    rack.render_session_with_morph(&cv, &CaptureSamples::default(), None, Some((&morph, amount)));
                    assert_eq!(rack.droid_parts[0].controls(), rack.droid_parts[1].controls(), "{machine:?}, {frame}");
                    assert_eq!(rack.droid_parts[0].spectrum_sample(0.173, 0.01),
                        rack.droid_parts[1].spectrum_sample(0.173, 0.01));
                    assert_eq!(rack.voices[0].droid_graph.parameters(), rack.voices[1].droid_graph.parameters());
                }
            }
        }).unwrap().join().unwrap();
    }

    #[test]
    fn cz_chip_lanes_render_ratchets_and_preserve_legacy_float_when_disabled() {
        let mut pattern = Pattern::default();
        pattern.lanes[0][0] = NoteCell {
            active: true,
            midi: 69,
            velocity: 127,
            gate_fraction: 0.8,
            retrig: 4,
            ..NoteCell::default()
        };
        let mut patch = LanePatch::for_machine(MachineKind::CzPhaseDist);
        patch.params[3] = 0.0;
        let render_lane0 = |chip_mask: u8, dac_profile: dac::ConverterProfile| {
            let mut evaluator = TrackerEvaluator::new(EngineConfig {
                bpm: 120.0,
                ..EngineConfig::default()
            });
            evaluator.playing = true;
            let mut rack = SynthRack::new(48_000.0);
            rack.set_lane_patch(0, patch);
            rack.set_cz_chip_lanes(chip_mask);
            rack.set_cz_chip_dac(dac_profile);
            let mut peaks = [0.0_f32; 4];
            let mut stems = [[0.0; 2]; NUM_LANES];
            let mut attacks = 0usize;
            let mut samples = std::vec::Vec::with_capacity(6_000);
            for _ in 0..6_000 {
                let cv = evaluator.step_sample(&pattern);
                if cv.retrigger_mask & 1 != 0 {
                    attacks += 1;
                    assert!(attacks <= peaks.len());
                }
                rack.render_stereo_with_stems(&cv, &mut stems);
                samples.push(stems[0][0]);
                if attacks > 0 {
                    peaks[attacks - 1] = peaks[attacks - 1]
                        .max(stems[0][0].abs())
                        .max(stems[0][1].abs());
                }
            }
            assert_eq!(attacks, 4);
            (peaks, samples)
        };
        let (_, float_baseline) = render_lane0(0, dac::ConverterProfile::Bypass);
        let (chip_peaks, chip_audio) = render_lane0(1, dac::ConverterProfile::Bypass);
        let (companded_peaks, companded_audio) = render_lane0(
            1,
            dac::ConverterProfile::CzProvisional {
                range: dac::CzRange::Syllabic,
                track: 0.4,
            },
        );
        assert!(chip_peaks.into_iter().all(|p| p > 0.04), "{chip_peaks:?}");
        assert!(companded_peaks.into_iter().all(|p| p > 0.04), "{companded_peaks:?}");
        assert_ne!(float_baseline, chip_audio);
        assert_ne!(chip_audio, companded_audio);

        let mut evaluator = TrackerEvaluator::new(EngineConfig {
            bpm: 120.0,
            ..EngineConfig::default()
        });
        evaluator.playing = true;
        let mut rack = SynthRack::new(48_000.0);
        rack.set_lane_patch(0, patch);
        rack.set_cz_chip_lanes(1);
        rack.set_cz_chip_lanes(0);
        let mut stems = [[0.0; 2]; NUM_LANES];
        let restored: std::vec::Vec<f32> = (0..6_000)
            .map(|_| {
                let cv = evaluator.step_sample(&pattern);
                rack.render_stereo_with_stems(&cv, &mut stems);
                stems[0][0]
            })
            .collect();
        assert_eq!(float_baseline, restored);
    }

    #[test]
    fn explicit_cz_tones_rearm_held_gates_and_survive_rack_reset() {
        let mut rack = SynthRack::new(48_000.0);
        rack.voices[0].active_machine = Some(MachineKind::CzPhaseDist);
        rack.voices[0].prev_gate = true;
        let tone = cz_env::CzTonePatch::preset(cz_env::CzPreset::StepArpWaveSeq);
        rack.set_cz_lane_tone(0, Some(tone));
        assert_eq!(rack.cz_chip_lanes() & 1, 1);
        assert!(!rack.voices[0].prev_gate);
        assert_eq!(rack.cz_lane_tone(0), Some(tone));
        rack.reset_voices();
        assert_eq!(rack.voices[0].cz_chip_voice.tone(), Some(tone));
        rack.voices[0].active_machine = Some(MachineKind::CzPhaseDist);
        rack.voices[0].prev_gate = true;
        rack.set_cz_lane_tone(0, None);
        assert!(!rack.voices[0].prev_gate);
        assert_eq!(rack.cz_chip_lanes() & 1, 1);
        assert_eq!(rack.cz_lane_tone(0), None);
        assert_eq!(rack.load_cz_lane_sysex(NUM_LANES, &[]), Err(cz_env::CzSysexError::InvalidLane));
    }

    #[test]
    fn cz_chip_toggle_rearms_a_held_cz_gate_only() {
        let mut rack = SynthRack::new(48_000.0);
        rack.voices[0].active_machine = Some(MachineKind::CzPhaseDist);
        rack.voices[0].prev_gate = true;
        rack.voices[1].prev_gate = true;
        rack.set_cz_chip_lanes(0b11);
        assert!(!rack.voices[0].prev_gate);
        assert!(rack.voices[1].prev_gate);
        rack.voices[0].prev_gate = true;
        rack.set_cz_chip_lanes(0b11);
        assert!(rack.voices[0].prev_gate);
        rack.set_cz_chip_lanes(0);
        assert!(!rack.voices[0].prev_gate);
        assert!(rack.voices[1].prev_gate);
    }

    #[test]
    fn cz_and_electro_perc_render_every_tracker_ratchet() {
        let mut pattern = Pattern::default();
        pattern.lanes[0][0] = NoteCell {
            active: true,
            midi: 69,
            velocity: 127,
            gate_fraction: 0.8,
            retrig: 4,
            ..NoteCell::default()
        };
        let mut evaluator = TrackerEvaluator::new(EngineConfig {
            bpm: 120.0,
            ..EngineConfig::default()
        });
        evaluator.playing = true;
        let mut rack = SynthRack::new(48_000.0);
        let mut patch = LanePatch::for_machine(MachineKind::CzPhaseDist);
        patch.params[3] = 0.0;
        rack.set_lane_patch(0, patch);
        pattern.lanes[1][0] = pattern.lanes[0][0];
        rack.set_lane_patch(1, LanePatch::for_machine(MachineKind::ElectroPerc));
        let mut peaks = [[0.0_f32; 2]; 4];
        let mut stems = [[0.0; 2]; NUM_LANES];
        let mut attacks = 0;
        for _ in 0..6000 {
            let cv = evaluator.step_sample(&pattern);
            if cv.retrigger_mask & 1 != 0 {
                attacks += 1;
            }
            assert_eq!(cv.retrigger_mask & 1, (cv.retrigger_mask >> 1) & 1);
            rack.render_stereo_with_stems(&cv, &mut stems);
            if attacks > 0 {
                for (peak, [left, right]) in peaks[attacks - 1].iter_mut().zip(stems) {
                    *peak = peak.max(left.abs()).max(right.abs());
                }
            }
        }
        assert_eq!(attacks, 4);
        assert!(peaks.into_iter().flatten().all(|peak| peak > 0.04), "{peaks:?}");
    }

    #[test]
    fn pitch_conversion_stays_within_a_tenth_of_a_cent() {
        for semitone in -60..=60 {
            let volts = semitone as f32 / 12.0;
            let want = 261.625_58_f64 * 2f64.powf(f64::from(semitone) / 12.0);
            let cents = 1200.0 * (f64::from(v_oct_to_hz(volts)) / want).log2();
            assert!(cents.abs() < 0.1, "semitone {semitone}: {cents:.3} cents");
        }
    }

    #[test]
    fn reenabling_oversampling_on_a_silent_lane_does_not_replay_history() {
        let capture = CaptureSamples::default();
        let dry_peak = |rack: &mut SynthRack, cv: &CvFrame, frames| {
            (0..frames).fold(0.0_f32, |peak, _| {
                let (_, dry) = rack.render_session(cv, &capture, Some(CaptureTap::Lane(0)));
                peak.max(dry[0].abs())
            })
        };
        for machine in [MachineKind::Fs77FormantFm, MachineKind::FourOpFm] {
            let mut rack = SynthRack::new(48_000.0);
            if machine == MachineKind::FourOpFm { rack.set_fm_lane_config(0,true,ym2151::OpmChannelPatch::default()); }
            let mut patch = LanePatch::for_machine(machine);
            patch.params[0] = 0.0;
            rack.set_lane_patch(0, patch);
            let mut cv = CvFrame::default();
            cv.gate_v[0] = 10.0;
            cv.velocity_v[0] = 10.0;
            assert!(dry_peak(&mut rack, &cv, 2_800) > 0.01);
            rack.set_alias_grit_lanes(1);
            cv.gate_v[0] = 0.0;
            dry_peak(&mut rack, &cv, 48_000);
            assert!(dry_peak(&mut rack, &cv, 128) < 1e-7);
            rack.set_alias_grit_lanes(0);
            assert!(dry_peak(&mut rack, &cv, 128) < 1e-7, "{machine:?}");
        }
    }

    #[test]
    fn bbus_grit_lanes_survive_voice_resets() {
        let mut rack = SynthRack::new(48_000.0);
        rack.set_bbus_grit_lanes(0b101);
        rack.set_otis_warm_tables(false);
        rack.set_alias_grit_lanes(0b10);
        rack.reset_voices();
        assert!(rack.voices[0].oversample && !rack.voices[1].oversample);
        assert_eq!(rack.bbus_grit_lanes(), 0b101);
        assert!(rack.voices.iter().all(|voice| !voice.otis_warm_tables));
        assert!(rack.voices[0].bbus_grit && !rack.voices[1].bbus_grit && rack.voices[2].bbus_grit);
    }

    #[test]
    fn calibrated_kick_hits_restart_from_zero_with_the_same_attack() {
        let mut rack = SynthRack::new(48_000.0);
        rack.set_lane_patch(0, LanePatch::for_machine(MachineKind::KickDrum));
        rack.set_voice_calibration(true);
        rack.reset_voices();
        let mut stems = [[0.0; 2]; NUM_LANES];
        let mut cv = CvFrame::default();
        let mut onsets = std::vec::Vec::new();
        for _ in 0..4 {
            let mut first = [0.0f32; 4];
            for n in 0..6_000 {
                cv.gate_v[0] = if n < 4_200 { 10.0 } else { 0.0 };
                cv.velocity_v[0] = 10.0;
                rack.render_stereo_with_stems(&cv, &mut stems);
                if n < 4 {
                    first[n] = stems[0][0] + stems[0][1];
                }
            }
            onsets.push(first);
        }
        for hit in &onsets[1..] {
            for (a, b) in hit.iter().zip(&onsets[0]) {
                assert!((a - b).abs() < 1e-3, "{onsets:?}");
            }
        }
        assert!(onsets[0][0].abs() < 0.01);
    }

    #[test]
    fn held_legacy_envelopes_reach_zero_instead_of_denormals() {
        let mut rack = SynthRack::new(8_000.0);
        rack.set_lane_patch(0, LanePatch::for_machine(MachineKind::SubBass));
        rack.reset_voices();
        let mut cv = CvFrame::default();
        cv.gate_v[0] = 10.0;
        cv.velocity_v[0] = 10.0;
        // A held note for 60 s at 8 kHz decays far past 1e-20.
        for _ in 0..480_000 {
            rack.render_stereo(&cv);
        }
        assert_eq!(rack.voices[0].env, 0.0);
        assert_eq!(rack.voices[0].pitch_env, 0.0);
    }

    #[test]
    fn percussion_step_locks_apply_only_with_macro_depth_and_reset_deterministically() {
        for mut mode in [
            PercLaneMode::Fpga { patch: fpga::Patch { values:fpga::BASE, program:2, sync:0, bank:0, rewrite:false }, macro_depth:0.8 },
            PercLaneMode::Scanned { patch: scanned::Patch { values:scanned::BASE, mesh:2, path:2 }, macro_depth:0.8 },
            PercLaneMode::Fof { params: fof::Params::default(), macro_depth: 0.8 },
            PercLaneMode::BesselMembrane { params: bessel_membrane::MembranePreset::TightFieldSnare.params(), macro_depth: 0.8 },
            PercLaneMode::BeaterImpulse { params: beater_impulse::BeaterPreset::SubPunchClick.params(), macro_depth: 0.8 },
        ] {
            let mut rack = SynthRack::new(48_000.0);
            rack.set_lane_patch(0, LanePatch::for_machine(MachineKind::ElectroPerc));
            assert!(rack.set_perc_lane_mode(0, mode));
            let mut render = |locked| {
                rack.reset_voices();
                let mut cv = CvFrame::default();
                cv.gate_v[0] = 10.0;
                cv.velocity_v[0] = 8.0;
                if locked {
                    cv.locks[0].mask = 1 << 5;
                    cv.locks[0].values[5] = 0.0;
                }
                let mut out = [0.0; 512];
                let mut stems = [[0.0; 2]; NUM_LANES];
                for sample in &mut out {
                    rack.render_stereo_with_stems(&cv, &mut stems);
                    *sample = stems[0][0];
                }
                out
            };
            let base = render(false);
            assert_eq!(base, render(false));
            assert_ne!(base, render(true));
            match &mut mode {
                PercLaneMode::Fpga { macro_depth, .. } | PercLaneMode::Scanned { macro_depth, .. } | PercLaneMode::Fof { macro_depth, .. } | PercLaneMode::BesselMembrane { macro_depth, .. } | PercLaneMode::BeaterImpulse { macro_depth, .. } => *macro_depth = 0.0,
                PercLaneMode::Classic => unreachable!(),
            }
            assert!(rack.set_perc_lane_mode(0, mode));
            let mut outputs = [[0.0; 512]; 2];
            for (locked, output) in outputs.iter_mut().enumerate() {
                rack.reset_voices();
                let mut cv = CvFrame::default();
                cv.gate_v[0] = 10.0;
                cv.velocity_v[0] = 8.0;
                cv.locks[0].mask = if locked == 1 { 1 << 5 } else { 0 };
                cv.locks[0].values[5] = 0.0;
                let mut stems = [[0.0; 2]; NUM_LANES];
                for sample in output {
                    rack.render_stereo_with_stems(&cv, &mut stems);
                    *sample = stems[0][0];
                }
            }
            assert_eq!(outputs[0], outputs[1]);
        }
    }

    #[test]
    fn perc_lane_bessel_and_beater_modes_retain_across_resets_and_switch_while_gated() {
        let mut rack = SynthRack::new(48_000.0);
        rack.set_lane_patch(0, LanePatch::for_machine(MachineKind::ElectroPerc));
        let bessel = PercLaneMode::BesselMembrane {
            params: bessel_membrane::MembranePreset::TightFieldSnare.params(),
            macro_depth: 0.85,
        };
        let beater = PercLaneMode::BeaterImpulse {
            params: beater_impulse::BeaterPreset::XorGlitchTick.params(),
            macro_depth: 0.85,
        };
        assert!(rack.set_perc_lane_mode(0, bessel));
        assert!(!rack.set_perc_lane_mode(NUM_LANES, bessel));
        rack.reset_voices();
        assert_eq!(rack.perc_lane_mode(0), Some(bessel));

        let mut cv = CvFrame::default();
        cv.gate_v[0] = 10.0;
        cv.velocity_v[0] = 10.0;
        cv.pitch_v[0] = -0.5;
        let mut stems = [[0.0_f32; 2]; NUM_LANES];
        let mut e_bessel = 0.0_f32;
        for _ in 0..1024 {
            rack.render_stereo_with_stems(&cv, &mut stems);
            assert!(stems[0][0].is_finite() && stems[0][1].is_finite());
            e_bessel += stems[0][0] * stems[0][0];
        }
        assert!(e_bessel > 0.01, "e_bessel={e_bessel}");

        assert!(rack.set_perc_lane_mode(0, beater));
        let mut e_beater = 0.0_f32;
        for _ in 0..1024 {
            rack.render_stereo_with_stems(&cv, &mut stems);
            assert!(stems[0][0].is_finite() && stems[0][1].is_finite());
            e_beater += stems[0][0] * stems[0][0];
        }
        assert!(e_beater > 0.1 && (e_bessel - e_beater).abs() > 0.005);
    }


    fn raw_control_voice(voice: &mut VoiceState, patch: &LanePatch, cv: &CvFrame, bank: &SampleBank) -> f32 {
        voice.render(cv, 0, patch, 48_000.0, bank, None, sampler::SamplerWindow::Off, None, false, false, None, None, None, None)
    }

    #[test]
    fn jungle_control_ramps_and_return_match_a_continuous_grain_voice() {
        use leviathan_core::control::{ControlTarget, ControlValue};
        let mut voice = VoiceState::default();
        let mut base = jungle_sampler::JungleLane::s950();
        base.grain.as_mut().unwrap().anchor_rate = 0.0;
        voice.jungle = base;
        let patch = LanePatch::for_machine(MachineKind::VarSampler);
        let bank = SampleBank::new();
        let mut direct = jungle_sampler::JungleVoice::default();
        let mut cv = CvFrame::default();
        cv.gate_v[0] = 10.0;
        cv.velocity_v[0] = 10.0;
        let raw = SoundLock::default();
        let resolved = patch.resolve_lock(&raw);
        let pitch = jungle_sampler::pitch_ratio(v_oct_to_hz(0.0));
        let mut energy = 0.0;
        for frame in 0..2048 {
            let mut settings = base;
            if (512..1536).contains(&frame) {
                let speed = (frame - 512) as f32 / 1024.0;
                settings.grain.as_mut().unwrap().anchor_rate = speed;
                settings.converter = jungle_converter::ConverterModel::S950 {
                    clock_hz: 6000.0, tracking: jungle_converter::ClockTracking::Downward, carry_error: true,
                };
                cv.controls.values[0] = ControlValue { target: ControlTarget::Voice { lane: 0, parameter: 0x400 }, base_mix: 0.0, offset: speed, ..Default::default() };
                cv.controls.values[1] = ControlValue { target: ControlTarget::Voice { lane: 0, parameter: 0x405 }, base_mix: 0.0, offset: 6000.0, ..Default::default() };
            } else { cv.controls = Default::default(); }
            let actual = raw_control_voice(&mut voice, &patch, &cv, &bank);
            let expected = direct.step(&bank, 48_000.0, pitch, &raw, &resolved, sampler::SamplerWindow::Off, true,
                (frame == 0).then_some(1.0), settings);
            assert_eq!(actual, expected, "frame {frame}: state must not restart on a scalar edit");
            assert!(actual.is_finite());
            energy += actual * actual;
        }
        assert!(energy > 0.01);
        assert_eq!(voice.jungle, base);
    }

    #[test]
    fn native_fm_controls_preserve_chip_envelopes_and_authored_patches() {
        use leviathan_core::control::{ControlTarget, ControlValue};
        for opz in [false, true] {
            let mut voice = VoiceState::default();
            voice.opz_fm = opz;
            let patch = LanePatch::for_machine(MachineKind::FourOpFm);
            let opm_base = voice.cz_chip_voice.opm_patch();
            let opz_base = voice.opz_patch;
            let mut opm_direct = ym2151::FmChipVoice::new();
            let mut opz_direct = ym2414::Tx81zVoice::new();
            let bank = SampleBank::new();
            let mut cv = CvFrame::default();
            cv.gate_v[0] = 10.0; cv.velocity_v[0] = 10.0;
            let mut energy = 0.0;
            for frame in 0..2048 {
                let changed = (512..1536).contains(&frame);
                cv.controls.values[0] = if changed {
                    ControlValue { target: ControlTarget::Voice { lane: 0, parameter: 0x703 }, base_mix: 0.0, offset: 95.0, ..Default::default() }
                } else { ControlValue::default() };
                let trigger = (frame == 0).then_some(1.0);
                let actual = raw_control_voice(&mut voice, &patch, &cv, &bank);
                let expected = if opz {
                    let mut effective = opz_base;
                    if changed { effective.ops[3].tl = 95; }
                    opz_direct.set_patch(Some(effective));
                    opz_direct.step(v_oct_to_hz(0.0), 48_000.0, true, trigger, &SoundLock::default(), &SoundLock::default(), false)
                } else {
                    let mut effective = opm_base;
                    if changed { effective.ops[3].tl = 95; }
                    opm_direct.set_patch(Some(effective));
                    opm_direct.step(v_oct_to_hz(0.0), 48_000.0, true, trigger, &SoundLock::default(), false, true)
                };
                assert_eq!(actual, expected, "backend opz={opz}, frame {frame}: no key-on or envelope reset");
                assert!(actual.is_finite());
                energy += actual * actual;
                assert_eq!(voice.cz_chip_voice.opm_patch(), opm_base);
                assert_eq!(voice.opz_patch, opz_base);
            }
            assert!(energy > 0.01);
        }
    }

    #[test]
    fn deep_percussion_named_controls_reach_running_physical_models() {
        use leviathan_core::control::{ControlTarget, ControlValue};
        for membrane in [false, true] {
            let mut voice = VoiceState::default();
            let membrane_base = bessel_membrane::MembraneParams::default();
            let beater_base = beater_impulse::BeaterParams::default();
            let base = if membrane {
                PercLaneMode::BesselMembrane { params: membrane_base, macro_depth: 0.0 }
            } else { PercLaneMode::BeaterImpulse { params: beater_base, macro_depth: 0.0 } };
            voice.perc_mode = base;
            let mut membrane_direct = bessel_membrane::CompactMembraneVoice::default();
            let mut beater_direct = beater_impulse::BeaterVoice::default();
            let mut rng = voice.rng;
            let patch = LanePatch::for_machine(MachineKind::ElectroPerc);
            let bank = SampleBank::new();
            let mut cv = CvFrame::default();
            cv.gate_v[0] = 10.0; cv.velocity_v[0] = 10.0;
            let mut energy = 0.0;
            for frame in 0..2048 {
                let changed = (512..1536).contains(&frame);
                cv.controls.values[0] = if changed {
                    ControlValue { target: ControlTarget::Voice { lane: 0, parameter: if membrane { 0x500 } else { 0x604 } },
                        base_mix: 0.0, offset: 0.1, ..Default::default() }
                } else { ControlValue::default() };
                let actual = raw_control_voice(&mut voice, &patch, &cv, &bank);
                let trigger = (frame == 0).then_some(1.0);
                let expected = if membrane {
                    let mut params = membrane_base;
                    if changed { params.decay = 0.1; }
                    membrane_direct.step(voice::pitch_hz(0.0), 48_000.0, trigger, &params, &mut rng)
                } else {
                    let mut params = beater_base;
                    if changed { params.pitch_sweep = 0.1; }
                    beater_direct.step(voice::pitch_hz(0.0), 48_000.0, trigger, None, &params)
                };
                assert_eq!(actual, expected, "membrane={membrane}, frame {frame}");
                assert!(actual.is_finite());
                energy += actual * actual;
            }
            assert!(energy > 0.01);
            assert_eq!(voice.perc_mode, base);
        }
    }

    #[test]
    fn voice_control_actions_do_not_reset_other_lanes() {
        use leviathan_core::control::{ControlAction, ControlTarget, ControlValue};
        let mut rack = SynthRack::new(48_000.0);
        let mut reference = SynthRack::new(48_000.0);
        for synth in [&mut rack, &mut reference] {
            for lane in [0, 1] { synth.set_lane_patch(lane, LanePatch::for_machine(MachineKind::ElectroPerc)); }
        }
        let mut cv = CvFrame::default();
        cv.gate_v[0] = 10.0; cv.gate_v[1] = 10.0; cv.velocity_v[0] = 10.0; cv.velocity_v[1] = 10.0;
        let mut stems = [[0.0; 2]; NUM_LANES];
        let mut reference_stems = stems;
        for frame in 0..1024 {
            let mut controlled = cv;
            if frame == 512 {
                controlled.controls.values[0] = ControlValue { target: ControlTarget::Voice { lane: 0, parameter: 0 }, action: ControlAction::Reset, ..Default::default() };
            }
            rack.render_stereo_with_stems(&controlled, &mut stems);
            reference.render_stereo_with_stems(&cv, &mut reference_stems);
            assert_eq!(stems[1], reference_stems[1], "non-target lane changed at {frame}");
        }
        assert_ne!(stems[0], reference_stems[0]);
    }


    #[test]
    fn control_spillover_keeps_the_retired_voices_overlay_and_reset_clears_it() {
        use leviathan_core::control::{ControlAction, ControlTarget, ControlValue};
        std::thread::Builder::new().stack_size(4 * 1024 * 1024).spawn(|| {
            let tails = core::cell::RefCell::new(ReleaseTails::default());
            let inputs = CaptureSamples { release_tails: Some(&tails), ..Default::default() };
            let mut rack = SynthRack::new(48_000.0);
            let mut reference = SynthRack::new(48_000.0);
            for synth in [&mut rack, &mut reference] { synth.set_lane_patch(0, LanePatch::for_machine(MachineKind::FourOpFm)); }
            rack.set_release_spillover(1);
            let mut cv = CvFrame::default();
            cv.gate_v[0] = 10.0; cv.velocity_v[0] = 10.0;
            cv.controls.values[0] = ControlValue { target: ControlTarget::Voice { lane: 0, parameter: 0x7FF }, base_mix: 0.0, offset: 0.0, ..Default::default() };
            for _ in 0..1024 {
                let silent = rack.render_session(&cv, &inputs, Some(CaptureTap::Lane(0))).1;
                reference.render_session(&CvFrame::default(), &CaptureSamples::default(), None);
                assert_eq!(silent, [0.0; 2]);
            }
            // Return affects the new note. The previous note's still-running
            // release must retain the zero-gain overlay that belonged to it.
            cv.controls = Default::default();
            cv.pitch_v[0] = 0.5;
            let mut energy = 0.0;
            for frame in 0..1024 {
                cv.retrigger_mask = if frame == 0 { 1 } else { 0 };
                let actual = rack.render_session(&cv, &inputs, Some(CaptureTap::Lane(0))).1;
                let expected = reference.render_session(&cv, &CaptureSamples::default(), Some(CaptureTap::Lane(0))).1;
                assert_eq!(actual, expected, "retired overlay changed at frame {frame}");
                energy += actual[0].abs();
            }
            assert!(energy > 0.1);
            assert_eq!(tails.borrow().mask & 1, 1);
            assert_eq!(tails.borrow().controls[0].values[0].offset, 0.0);
            assert_eq!(tails.borrow().controls[0].values[0].base_mix, 0.0);
            cv.gate_v[0] = 0.0;
            cv.controls.values[0] = ControlValue { target: ControlTarget::Voice { lane: 0, parameter: 0 }, action: ControlAction::Reset, ..Default::default() };
            assert_eq!(rack.render_session(&cv, &inputs, Some(CaptureTap::Lane(0))).1, [0.0; 2]);
            assert_eq!(tails.borrow().mask & 1, 0);
        }).unwrap().join().unwrap();
    }

    #[test]
    fn control_actions_reach_kit_and_captured_routes_before_voice_dispatch() {
        use leviathan_core::control::{ControlAction, ControlTarget, ControlValue};
        struct Memory;
        static PCM: [i16; 2048] = [8192; 2048];
        impl otis_kit::Memory for Memory {
            fn current(&self, _: usize) -> Option<otis_kit::Sample<'_>> {
                Some(otis_kit::Sample { generation: 1, rate: 48_000, pcm: &PCM })
            }
            fn previous(&self, _: usize, slot: usize, _: u64) -> Option<otis_kit::Sample<'_>> { self.current(slot) }
        }
        let action = |action| ControlValue { target: ControlTarget::Voice { lane: 0, parameter: 0 }, action, ..Default::default() };
        let mut rack = SynthRack::new(48_000.0);
        rack.set_lane_patch(0, LanePatch::for_machine(MachineKind::OtisKit));
        let kit = CaptureSamples { kit: Some(&Memory), ..Default::default() };
        let mut cv = CvFrame::default();
        cv.controls.values[0] = action(ControlAction::Trigger);
        let mut energy = rack.render_session(&cv, &kit, Some(CaptureTap::Lane(0))).1[0].abs();
        assert_ne!(rack.kit_sounding()[0], 0);
        cv.controls = Default::default();
        for _ in 0..64 { energy += rack.render_session(&cv, &kit, Some(CaptureTap::Lane(0))).1[0].abs(); }
        assert!(energy > 0.01);
        cv.controls.values[0] = action(ControlAction::Reset);
        assert_eq!(rack.render_session(&cv, &kit, Some(CaptureTap::Lane(0))).1, [0.0; 2]);
        assert_eq!(rack.kit_sounding()[0], 0);

        rack.set_lane_patch(0, LanePatch::for_machine(MachineKind::VarSampler));
        let mut routing = RackRouting::default();
        routing.inputs[0] = LaneInput::Capture;
        assert!(rack.set_routing(routing));
        let frames = [[8192, -4096]; 256];
        let captured = CaptureSamples { current: Some(CaptureSample { generation: 1, rate: 48_000, frames: &frames }), ..Default::default() };
        cv.controls.values[0] = action(ControlAction::Trigger);
        let sample = rack.render_session(&cv, &captured, Some(CaptureTap::Lane(0))).1;
        assert!(sample.iter().any(|sample| sample.abs() > 0.01));
        assert_eq!(rack.voices[0].capture.generation(), Some(1));
        cv.controls.values[0] = action(ControlAction::Reset);
        assert_eq!(rack.render_session(&cv, &captured, Some(CaptureTap::Lane(0))).1, [0.0; 2]);
        assert_eq!(rack.voices[0].capture.generation(), None);
    }

    #[test]
    fn performance_morph_is_bit_identical_when_empty_and_modulates_audio_when_populated() {
        use leviathan_core::control::ControlTarget;
        use leviathan_core::morph::MorphEntry;

        let mut dry_rack = SynthRack::new(48_000.0);
        let mut morph_rack = SynthRack::new(48_000.0);
        let mut patch = LanePatch::for_machine(MachineKind::Bass);
        patch.params[1] = 0.2;
        dry_rack.set_lane_patch(0, patch);
        morph_rack.set_lane_patch(0, patch);
        let insert = LaneInsert { kind: InsertKind::RingMod, mix: 0.0, rate: 0.5, depth: 0.8, tone: 0.5 };
        dry_rack.set_lane_insert(0, insert);
        morph_rack.set_lane_insert(0, insert);

        let mut cv = CvFrame::default();
        cv.run_v = 10.0;
        cv.gate_v[0] = 10.0;
        cv.velocity_v[0] = 10.0;
        cv.pitch_v[0] = 0.0;

        // 1. Empty MorphBank must match None bit-for-bit.
        let empty_bank = MorphBank::default();
        let samples = CaptureSamples::default();
        for _ in 0..128 {
            let a = dry_rack.render_session(&cv, &samples, None).0;
            let b = morph_rack.render_session_with_morph(&cv, &samples, None, Some((&empty_bank, 0.75))).0;
            assert_eq!(a, b);
        }

        // 2. Populated MorphBank modulating voice macro, mixer level, insert mix, and master delay send.
        let mut bank = MorphBank { active_a: 0, active_b: 1, ..Default::default() };
        bank.snapshots[1].entries[0] = MorphEntry {
            target: ControlTarget::Voice { lane: 0, parameter: control::VOICE_MACRO_BASE + 1 },
            value: 0.95,
            depth: 1.0,
        };
        bank.snapshots[1].entries[1] = MorphEntry {
            target: ControlTarget::Mixer { lane: 0, parameter: control::MIXER_LEVEL },
            value: 0.25,
            depth: 1.0,
        };
        bank.snapshots[1].entries[2] = MorphEntry {
            target: ControlTarget::LaneInsert { lane: 0, parameter: control::INSERT_MIX },
            value: 1.0,
            depth: 1.0,
        };
        bank.snapshots[1].entries[3] = MorphEntry {
            target: ControlTarget::Master { parameter: control::MASTER_DELAY_SEND },
            value: 0.9,
            depth: 1.0,
        };
        let mut diff = 0.0_f32;
        for _ in 0..512 {
            let a = dry_rack.render_session(&cv, &samples, None).0;
            let b = morph_rack.render_session_with_morph(&cv, &samples, None, Some((&bank, 1.0))).0;
            diff += (a.0 - b.0).abs() + (a.1 - b.1).abs();
            assert!(b.0.is_finite() && b.1.is_finite());
        }
        assert!(diff > 0.5, "expected audible morph divergence, got diff={diff}");
    }

    #[test]
    fn native_morph_matches_score_controls_without_restarting_voices() {
        use leviathan_core::control::{ControlTarget, ControlValue};
        use leviathan_core::morph::MorphEntry;
        use leviathan_core::morph_compiled::CompiledMorph;
        for backend in 0..5 {
            let mut controlled = VoiceState::default();
            let (machine, parameter, value) = match backend {
                0 | 1 => {
                    controlled.opz_fm = backend == 1;
                    (MachineKind::FourOpFm, 0x703, 95.0)
                },
                2 => {
                    controlled.jungle = jungle_sampler::JungleLane::s950();
                    (MachineKind::VarSampler, 0x400, 0.8)
                },
                3 => {
                    controlled.perc_mode = PercLaneMode::BesselMembrane {
                        params: Default::default(), macro_depth: 0.0,
                    };
                    (MachineKind::ElectroPerc, 0x500, 0.1)
                },
                _ => {
                    controlled.perc_mode = PercLaneMode::BeaterImpulse {
                        params: Default::default(), macro_depth: 0.0,
                    };
                    (MachineKind::ElectroPerc, 0x604, 0.1)
                },
            };
            let mut morphed = controlled.clone();
            let patch = LanePatch::for_machine(machine);
            let memory = SampleBank::new();
            let target = ControlTarget::Voice { lane: 0, parameter };
            let mut bank = MorphBank { active_a: 0, active_b: 1, ..Default::default() };
            bank.snapshots[1].entries[0] = MorphEntry { target, value, depth: 1.0 };
            let plan = CompiledMorph::new(&bank);
            let mut cv = CvFrame::default();
            cv.gate_v[0] = 10.0; cv.velocity_v[0] = 10.0;
            let mut energy = 0.0;
            for frame in 0..2048 {
                let active = (512..1536).contains(&frame);
                let mut score = cv;
                if active { score.controls.values[0] = ControlValue {
                    target, base_mix: 0.0, offset: value, ..Default::default()
                }; }
                let expected = raw_control_voice(&mut controlled, &patch, &score, &memory);
                let actual = morphed.render(&cv, 0, &patch, 48_000.0, &memory, None,
                    sampler::SamplerWindow::Off, None, false, false, None,
                    Some((&plan, if active { 1.0 } else { 0.0 })), None, None);
                assert_eq!(actual, expected, "backend {backend} frame {frame}");
                energy += actual * actual;
            }
            assert!(energy > 0.01, "backend {backend}");
        }
    }

    #[test]
    fn compiled_morph_matches_reference_with_ramps_and_unrelated_domains() {
        use leviathan_core::control::{ControlTarget, ControlValue};
        use leviathan_core::morph::MorphEntry;
        use leviathan_core::morph_compiled::CompiledMorph;
        let mut reference = SynthRack::new(48_000.0);
        let mut compiled = SynthRack::new(48_000.0);
        let mut bank = MorphBank { active_a: 0, active_b: 1, ..Default::default() };
        let entries = [
            (ControlTarget::Voice { lane: 0, parameter: 1 }, 0.2),
            (ControlTarget::Mixer { lane: 1, parameter: control::MIXER_LEVEL }, 0.4),
            (ControlTarget::LaneInsert { lane: 2, parameter: control::INSERT_MIX }, 0.8),
            (ControlTarget::Master { parameter: control::MASTER_DELAY_SEND }, 0.5),
            (ControlTarget::Optical { parameter: control::OPTICAL_GAIN }, 0.6),
        ];
        for (index, (target, value)) in entries.into_iter().enumerate() {
            bank.snapshots[0].entries[index] = MorphEntry { target, value: value * 0.5, depth: 0.3 };
            bank.snapshots[1].entries[index] = MorphEntry { target, value, depth: 0.8 };
        }
        let plan = CompiledMorph::new(&bank);
        let mut cv = CvFrame { run_v: 10.0, bpm: 120.0, gate_v: [10.0; NUM_LANES],
            velocity_v: [8.0; NUM_LANES], ..Default::default() };
        for frame in 0..1024 {
            let m = frame as f32 / 1023.0;
            cv.controls.values[0] = ControlValue { target: entries[1].0,
                base_mix: 1.0 - m, offset: m * 0.3, ..Default::default() };
            let a = reference.render_session_with_morph(&cv, &CaptureSamples::default(), None, Some((&bank, m)));
            let b = compiled.render_session_with_morph(&cv, &CaptureSamples::default(), None, Some((&plan, m)));
            assert_eq!(a, b, "frame {frame}");
        }
    }

    #[test]
    fn synth_rack_delivers_shader_return_to_patch_host() {
        use crate::patchbay::{PatchHost, PreVoiceOverrides};
        use crate::bytebus_lab::BusSignal;
        use crate::sampler::SampleBank;
        use std::cell::RefCell;

        struct TestHost {
            received: RefCell<Vec<Option<BusSignal>>>,
        }

        impl PatchHost for TestHost {
            fn pre_voice(&self) -> PreVoiceOverrides { Default::default() }
            fn process_frame(
                &self, _cv: &CvFrame, _bpm: f64, _rate: f32,
                _lanes: &mut [[f32; 2]; NUM_LANES], _kit: [f32; 2],
                _bank: &SampleBank, _extended: Option<&dyn sampler::ExtendedMemory>,
            ) -> [f32; 2] {
                [0.0; 2]
            }
            fn process_frame_with_return(
                &self, _cv: &CvFrame, _bpm: f64, _rate: f32,
                _lanes: &mut [[f32; 2]; NUM_LANES], _kit: [f32; 2],
                _bank: &SampleBank, _extended: Option<&dyn sampler::ExtendedMemory>,
                _morph: MorphInput<'_>,
                _memory: Option<&dyn droid_memory_bank::Host>,
                _canvas: Option<&dyn spectral_canvas::SpectralCanvasHost>,
                shader_return: Option<BusSignal>,
            ) -> [f32; 2] {
                self.received.borrow_mut().push(shader_return);
                [0.0; 2]
            }
        }

        let host = TestHost { received: RefCell::new(vec![]) };
        let samples = CaptureSamples {
            patch_host: Some(&host),
            shader_return: Some((0x3C, true)),
            ..Default::default()
        };
        let mut rack = SynthRack::new(48_000.0);
        let cv = CvFrame::default();
        rack.render_session(&cv, &samples, None);

        let received = host.received.borrow();
        assert!(!received.is_empty(), "host should have been called");
        // The host's process_frame_with_return should have been called
        // and it should have received the BusSignal from samples.shader_return
        assert_eq!(received[0], Some(BusSignal::clocked(0x3C, true)));

        // Also test with None
        let host2 = TestHost { received: RefCell::new(vec![]) };
        let samples2 = CaptureSamples {
            patch_host: Some(&host2),
            shader_return: None,
            ..Default::default()
        };
        rack.render_session(&cv, &samples2, None);

        let received2 = host2.received.borrow();
        assert!(!received2.is_empty(), "host should have been called");
        assert_eq!(received2[0], None);
    }

}
