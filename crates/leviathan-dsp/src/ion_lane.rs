//! The Ion engine as a tracker lane. Its eight lane knobs bend the Ion's init
//! program; each sits on the init program's own value at its default. The
//! lanes live in host-provided storage, outside SynthRack's stack budget.

use crate::ion::{
    IonDriveType, IonEnvLoop, IonEnvSlope, IonFilterType, IonFmAlg, IonFx1Type, IonFx2Type, IonLaneMachine,
    IonOscWave, IonPartState, IonProgram, IonSyncMode, IonTrackingGrid, IonUnfilteredSrc,
};
use leviathan_core::NUM_LANES;

/// One edited program per lane; `None` plays the init program.
pub type IonPrograms = [Option<IonProgram>; NUM_LANES];

/// The Ion's init program.
pub fn init_program() -> IonProgram {
    // SAFETY: IonProgram holds only numbers, bools and fieldless enums whose
    // first variant is 0, so all-zero bytes are a valid value; init_default
    // then writes the init program over it.
    let mut program: IonProgram = unsafe { core::mem::zeroed() };
    program.init_default();
    program
}

/// A panel part (the panel edits `IonPartState`s) holding `program`.
pub fn panel_part(program: IonProgram) -> IonPartState {
    // SAFETY: as for init_program; every other field is a number or a bool.
    let mut part: IonPartState = unsafe { core::mem::zeroed() };
    part.program = program;
    part.volume = 1.0;
    part.enabled = true;
    part
}

pub struct IonLane {
    machine: IonLaneMachine,
    base: IonProgram,
    knobs: [f32; 8],
    note: u8,
    held: bool,
}

/// One Ion lane machine per tracker lane (about 10 KB each).
pub struct IonLanes {
    lanes: [IonLane; NUM_LANES],
}

/// Host-owned Ion lane storage, borrowed by the rack while it renders.
pub trait Host {
    fn lanes(&self) -> core::cell::RefMut<'_, IonLanes>;
}

impl Host for core::cell::RefCell<IonLanes> {
    fn lanes(&self) -> core::cell::RefMut<'_, IonLanes> {
        self.borrow_mut()
    }
}

/// # Safety
/// `lane` must be valid for writes of one `IonLane`; it need not be initialized.
unsafe fn init_lane(lane: *mut IonLane, rate: f32) {
    let machine = core::ptr::addr_of_mut!((*lane).machine);
    IonLaneMachine::init_in_place(machine, rate);
    core::ptr::addr_of_mut!((*lane).base).write((*machine).program);
    core::ptr::addr_of_mut!((*lane).knobs).write([-1.0; 8]);
    core::ptr::addr_of_mut!((*lane).note).write(60);
    core::ptr::addr_of_mut!((*lane).held).write(false);
}

impl IonLanes {
    /// Build the lanes in caller-owned storage without a stack copy.
    pub fn init(slot: &mut core::mem::MaybeUninit<Self>, rate: f32) -> &mut Self {
        // SAFETY: a field address within the slot; nothing is read.
        let first = unsafe { core::ptr::addr_of_mut!((*slot.as_mut_ptr()).lanes) }.cast::<IonLane>();
        for lane in 0..NUM_LANES {
            // SAFETY: each pointer addresses one lane of the slot's array.
            unsafe { init_lane(first.add(lane), rate) };
        }
        // SAFETY: every lane, and so every field, was initialized above.
        unsafe { slot.assume_init_mut() }
    }

    pub fn reset(&mut self) {
        for lane in 0..NUM_LANES {
            self.reset_lane(lane);
        }
    }

    /// Silence a lane and clear its voices; its program stays.
    pub fn reset_lane(&mut self, lane: usize) {
        let rate = self.lanes[lane].machine.sample_rate;
        let base = self.lanes[lane].base;
        let wheels = self.lanes[lane].machine.wheels;
        // SAFETY: the lane holds only plain data, so it may be rebuilt in place.
        unsafe { init_lane(&mut self.lanes[lane], rate) };
        self.lanes[lane].base = base;
        self.lanes[lane].machine.wheels = wheels;
    }

    /// Set a lane's wheels: pitch (-1..1), M1 and M2 (0..1).
    pub fn set_wheels(&mut self, lane: usize, wheels: [f32; 3]) {
        self.lanes[lane].machine.wheels = clamp_wheels(wheels);
    }

    /// Install a lane's program (`None` = init); sounding notes carry on.
    pub fn set_program(&mut self, lane: usize, program: Option<&IonProgram>) {
        let lane = &mut self.lanes[lane];
        lane.base = program.copied().unwrap_or_else(init_program);
        lane.knobs = [-1.0; 8];
    }

    pub fn set_programs(&mut self, programs: Option<&IonPrograms>) {
        for lane in 0..NUM_LANES {
            self.set_program(lane, programs.and_then(|programs| programs[lane].as_ref()));
        }
    }

    pub(crate) fn lane(&mut self, lane: usize) -> &mut IonLane {
        &mut self.lanes[lane]
    }
}

/// Piecewise-linear bend through `(0, at0)`, `(default, base)` and `(1, at1)`.
fn bend(v: f32, default: f32, base: f32, at0: f32, at1: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v <= default {
        if default <= 0.0 { base } else { at0 + (base - at0) * (v / default) }
    } else {
        base + (at1 - base) * ((v - default) / (1.0 - default))
    }
}

const FILTERS: [IonFilterType; 20] = [
    IonFilterType::Mg4PoleLp, IonFilterType::Ob2PoleLp, IonFilterType::Ob2PoleBp, IonFilterType::Ob2PoleHp,
    IonFilterType::Rp4PoleLp, IonFilterType::Tb3PoleLp, IonFilterType::Jp4PoleLp, IonFilterType::EightPoleLp,
    IonFilterType::Op4PoleHp, IonFilterType::OctaveDualBp, IonFilterType::SixPoleBp, IonFilterType::PhaseWarp,
    IonFilterType::Comb1, IonFilterType::Comb2, IonFilterType::Comb3, IonFilterType::Comb4,
    IonFilterType::VocalFormant1, IonFilterType::VocalFormant2, IonFilterType::VocalFormant3, IonFilterType::BandLimit,
];

/// Decay, Cutoff, Resonance, Filter, Shape, FM, Drive, Filt Env.
fn knob_program(base: &IonProgram, k: &[f32; 8]) -> IonProgram {
    let mut p = *base;
    let time = crate::droid_math::exp2((k[0].clamp(0.0, 1.0) - 0.5) * 8.0);
    p.envs[0].decay_s = base.envs[0].decay_s * time;
    p.envs[0].release_s = base.envs[0].release_s * time;
    let f1 = &mut p.filters[0];
    f1.cutoff_hz = (base.filters[0].cutoff_hz * crate::droid_math::exp2((k[1].clamp(0.0, 1.0) - 0.5) * 10.0)).clamp(20.0, 20_000.0);
    f1.resonance = bend(k[2], 0.35, base.filters[0].resonance, 0.0, 0.97);
    if k[3] > 0.0 {
        f1.kind = FILTERS[((k[3].min(1.0) * FILTERS.len() as f32) as usize).min(FILTERS.len() - 1)];
    }
    f1.env_amt = bend(k[7], 0.5, base.filters[0].env_amt, -1.0, 1.0);
    for osc in 0..2 {
        p.oscs[osc].shape = bend(k[4], 0.5, base.oscs[osc].shape, -1.0, 1.0);
    }
    if k[5] > 0.0 {
        if p.fm_alg == IonFmAlg::Off {
            p.fm_alg = IonFmAlg::Lin2To1;
        }
        p.fm_amt = bend(k[5], 0.0, base.fm_amt, 0.0, 1.0);
    }
    p.drive_level = bend(k[6], 0.2, base.drive_level, 0.0, 1.0);
    p
}

impl IonLane {
    /// One stereo sample.
    pub(crate) fn step(&mut self, note: u8, rate: f32, gate: bool, trigger: Option<f32>, params: &[f32; 8]) -> [f32; 2] {
        if self.machine.sample_rate != rate {
            self.machine.sample_rate = rate;
            self.machine.inv_sr = 1.0 / rate;
        }
        if *params != self.knobs {
            self.knobs = *params;
            self.machine.program = knob_program(&self.base, params);
        }
        if let Some(velocity) = trigger {
            if self.held {
                self.machine.note_off(self.note, 0.5);
            }
            self.machine.note_on(note, velocity);
            self.note = note;
            self.held = true;
        } else if self.held && !gate {
            self.machine.note_off(self.note, 0.5);
            self.held = false;
        }
        let (left, right) = self.machine.tick_sample(0.0);
        [left, right]
    }
}

/// Wheels in range: pitch -1..1, M1 and M2 0..1; anything not finite is 0.
pub fn clamp_wheels(wheels: [f32; 3]) -> [f32; 3] {
    let finite = |v: f32| if v.is_finite() { v } else { 0.0 };
    [finite(wheels[0]).clamp(-1.0, 1.0), finite(wheels[1]).clamp(0.0, 1.0), finite(wheels[2]).clamp(0.0, 1.0)]
}

/// Numbers in a saved Ion program.
pub const PROGRAM_WORDS: usize = 215;

/// A program as plain numbers, field by field, for saving.
pub fn program_words(program: &IonProgram) -> [f32; PROGRAM_WORDS] {
    let mut words = [0.0; PROGRAM_WORDS];
    let mut program = *program;
    let mut out = Out { words: &mut words, at: 0 };
    let _ = visit(&mut program, &mut out);
    debug_assert_eq!(out.at, PROGRAM_WORDS);
    words
}

/// The program saved by `program_words`; `None` if any number is out of range.
pub fn program_from_words(words: &[f32]) -> Option<IonProgram> {
    if words.len() != PROGRAM_WORDS {
        return None;
    }
    let mut program = init_program();
    let mut input = In { words, at: 0 };
    visit(&mut program, &mut input)?;
    (input.at == PROGRAM_WORDS).then_some(program)
}

trait Visit {
    fn num(&mut self, x: &mut f32) -> Option<()>;
    fn int(&mut self, x: &mut i32, lo: i32, hi: i32) -> Option<()>;
}

struct Out<'a> {
    words: &'a mut [f32; PROGRAM_WORDS],
    at: usize,
}

impl Visit for Out<'_> {
    fn num(&mut self, x: &mut f32) -> Option<()> {
        self.words[self.at] = *x;
        self.at += 1;
        Some(())
    }
    fn int(&mut self, x: &mut i32, _: i32, _: i32) -> Option<()> {
        self.words[self.at] = *x as f32;
        self.at += 1;
        Some(())
    }
}

struct In<'a> {
    words: &'a [f32],
    at: usize,
}

impl Visit for In<'_> {
    fn num(&mut self, x: &mut f32) -> Option<()> {
        let word = *self.words.get(self.at)?;
        self.at += 1;
        word.is_finite().then(|| *x = word)
    }
    fn int(&mut self, x: &mut i32, lo: i32, hi: i32) -> Option<()> {
        let word = *self.words.get(self.at)?;
        self.at += 1;
        let whole = word as i32;
        (whole as f32 == word && (lo..=hi).contains(&whole)).then(|| *x = whole)
    }
}

fn flag(v: &mut impl Visit, x: &mut bool) -> Option<()> {
    let mut i = i32::from(*x);
    v.int(&mut i, 0, 1)?;
    *x = i == 1;
    Some(())
}

fn byte(v: &mut impl Visit, x: &mut u8) -> Option<()> {
    let mut i = i32::from(*x);
    v.int(&mut i, 0, 255)?;
    *x = i as u8;
    Some(())
}

fn signed(v: &mut impl Visit, x: &mut i8) -> Option<()> {
    let mut i = i32::from(*x);
    v.int(&mut i, -128, 127)?;
    *x = i as i8;
    Some(())
}

fn pick<T: Copy + PartialEq>(v: &mut impl Visit, x: &mut T, all: &[T]) -> Option<()> {
    let mut i = all.iter().position(|item| item == x).unwrap_or(0) as i32;
    v.int(&mut i, 0, all.len() as i32 - 1)?;
    *x = all[i as usize];
    Some(())
}

fn nums(v: &mut impl Visit, xs: &mut [f32]) -> Option<()> {
    xs.iter_mut().try_for_each(|x| v.num(x))
}

/// Saved by index (program words, patch modules): the order of these tables is
/// part of the save format.
use IonDriveType as D;
use IonEnvSlope as S;
use IonFx1Type as F1;
use IonFx2Type as F2;
use IonUnfilteredSrc as U;
pub const WAVES: [IonOscWave; 3] = [IonOscWave::Sine, IonOscWave::TriSaw, IonOscWave::Pulse];
pub const SYNCS: [IonSyncMode; 5] =
    [IonSyncMode::Off, IonSyncMode::Hard2To1, IonSyncMode::Hard2And3To1, IonSyncMode::Soft2To1, IonSyncMode::Soft2And3To1];
pub const FMS: [IonFmAlg; 6] =
    [IonFmAlg::Off, IonFmAlg::Lin2To1, IonFmAlg::Lin2And3To1, IonFmAlg::Lin3To2To1, IonFmAlg::Exp2To1, IonFmAlg::Exp3To2To1];
pub const ALL_FILTERS: [IonFilterType; 21] = {
    let mut all = [IonFilterType::Bypass; 21];
    let mut i = 0;
    while i < FILTERS.len() {
        all[i + 1] = FILTERS[i];
        i += 1;
    }
    all
};
pub const UNFILTERED: [U; 7] = [U::Osc1, U::Osc2, U::Osc3, U::Filter1In, U::Filter2In, U::RingMod, U::Noise];
pub const DRIVES: [D; 7] = [D::Bypass, D::Compressor, D::RmsLimiter, D::TubeOverdrive, D::Distortion, D::TubeAmp, D::FuzzPedal];
pub const SLOPES: [S; 3] = [S::Linear, S::ExpPositive, S::ExpNegative];
pub const LOOPS: [IonEnvLoop; 3] = [IonEnvLoop::Off, IonEnvLoop::DecayHold, IonEnvLoop::FreeRun];
pub const GRIDS: [IonTrackingGrid; 2] = [IonTrackingGrid::Points12, IonTrackingGrid::Points16];
pub const FX1: [F1; 8] = [F1::Bypass, F1::Chorus, F1::ThetaFlanger, F1::ThruZeroFlanger, F1::SuperPhaser, F1::StringPhaser, F1::Slapback, F1::Vocoder40];
pub const FX2: [F2; 7] = [F2::Bypass, F2::MonoDelay, F2::StereoDelay, F2::SplitLrDelay, F2::HallReverb, F2::PlateReverb, F2::RoomReverb];

/// Every field of a program, in declaration order.
fn visit(p: &mut IonProgram, v: &mut impl Visit) -> Option<()> {
    for osc in &mut p.oscs {
        pick(v, &mut osc.wave, &WAVES)?;
        signed(v, &mut osc.octave)?;
        signed(v, &mut osc.semitone)?;
        flag(v, &mut osc.pitch_wheel_enable)?;
        v.num(&mut osc.fine_cents)?;
        v.num(&mut osc.shape)?;
    }
    pick(v, &mut p.sync_mode, &SYNCS)?;
    pick(v, &mut p.fm_alg, &FMS)?;
    flag(v, &mut p.noise_pink)?;
    v.num(&mut p.fm_amt)?;
    v.num(&mut p.analog_drift)?;
    nums(v, &mut p.pre_level)?;
    nums(v, &mut p.pre_f1_f2_bal)?;
    for filter in &mut p.filters {
        pick(v, &mut filter.kind, &ALL_FILTERS)?;
        flag(v, &mut filter.offset_link)?;
        v.num(&mut filter.cutoff_hz)?;
        v.num(&mut filter.resonance)?;
        v.num(&mut filter.keytrack)?;
        v.num(&mut filter.env_amt)?;
    }
    v.num(&mut p.series_routing)?;
    nums(v, &mut p.post_level)?;
    nums(v, &mut p.post_pan)?;
    for inverted in &mut p.post_polarity_inv {
        flag(v, inverted)?;
    }
    pick(v, &mut p.unfiltered_src, &UNFILTERED)?;
    pick(v, &mut p.drive_type, &DRIVES)?;
    v.num(&mut p.drive_level)?;
    v.num(&mut p.program_level)?;
    for env in &mut p.envs {
        v.num(&mut env.attack_s)?;
        v.num(&mut env.decay_s)?;
        v.num(&mut env.sustain_lvl)?;
        v.num(&mut env.sustain_time_s)?;
        v.num(&mut env.release_s)?;
        v.num(&mut env.velocity_amt)?;
        v.num(&mut env.rel_vel_amt)?;
        pick(v, &mut env.atk_slope, &SLOPES)?;
        pick(v, &mut env.dec_slope, &SLOPES)?;
        pick(v, &mut env.rel_slope, &SLOPES)?;
        pick(v, &mut env.loop_mode, &LOOPS)?;
        flag(v, &mut env.free_run)?;
        flag(v, &mut env.legato_reset)?;
    }
    for lfo in &mut p.lfos {
        v.num(&mut lfo.rate_hz)?;
        v.num(&mut lfo.m1_slider_amt)?;
        byte(v, &mut lfo.wave)?;
        flag(v, &mut lfo.tempo_sync)?;
        flag(v, &mut lfo.key_reset)?;
    }
    v.num(&mut p.sh_rate_hz)?;
    v.num(&mut p.sh_smooth)?;
    byte(v, &mut p.sh_input_src)?;
    flag(v, &mut p.sh_reset)?;
    byte(v, &mut p.unison_voices)?;
    flag(v, &mut p.porta_legato)?;
    v.num(&mut p.porta_time_s)?;
    for slot in &mut p.mod_matrix {
        byte(v, &mut slot.src)?;
        byte(v, &mut slot.dst)?;
        v.num(&mut slot.level)?;
        v.num(&mut slot.offset)?;
    }
    byte(v, &mut p.tracking.input_src)?;
    pick(v, &mut p.tracking.grid, &GRIDS)?;
    nums(v, &mut p.tracking.points)?;
    pick(v, &mut p.fx1_type, &FX1)?;
    pick(v, &mut p.fx2_type, &FX2)?;
    v.num(&mut p.fx1_mix)?;
    v.num(&mut p.fx2_bal)?;
    nums(v, &mut p.fx1_params)?;
    nums(v, &mut p.fx2_params)
}
