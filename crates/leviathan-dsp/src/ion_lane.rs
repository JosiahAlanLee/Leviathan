//! The Ion engine as a tracker lane. Its eight lane knobs bend the Ion's init
//! program; each sits on the init program's own value at its default. The
//! lanes live in host-provided storage, outside SynthRack's stack budget.

use crate::ion::{IonFilterType, IonFmAlg, IonLaneMachine, IonProgram};
use leviathan_core::NUM_LANES;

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

    pub fn reset_lane(&mut self, lane: usize) {
        let rate = self.lanes[lane].machine.sample_rate;
        // SAFETY: the lane holds only plain data, so it may be rebuilt in place.
        unsafe { init_lane(&mut self.lanes[lane], rate) };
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
    f1.kind = FILTERS[((k[3].clamp(0.0, 1.0) * FILTERS.len() as f32) as usize).min(FILTERS.len() - 1)];
    f1.env_amt = bend(k[7], 0.5, base.filters[0].env_amt, -1.0, 1.0);
    for osc in 0..2 {
        p.oscs[osc].shape = bend(k[4], 0.5, base.oscs[osc].shape, -1.0, 1.0);
    }
    if k[5] > 0.0 {
        if p.fm_alg == IonFmAlg::Off {
            p.fm_alg = IonFmAlg::Lin2To1;
        }
        p.fm_amt = k[5].min(1.0);
    }
    p.drive_level = k[6].clamp(0.0, 1.0);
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
