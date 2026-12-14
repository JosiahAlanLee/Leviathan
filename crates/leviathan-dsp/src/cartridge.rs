// SPDX-License-Identifier: BSD-3-Clause
//! Fixed-storage effect cartridge interface and stereo host.
use crate::seance::flush_denorm;
pub mod cathedral;

pub type Pair = [f32; 2];
pub const PROGRAMS: usize = 8;

#[derive(Clone, Copy, Default)]
pub struct Controls {
    pub bus: Option<u8>,
    pub pitch: f32,
    pub macros: [f32; 3],
    pub freeze: bool,
    pub strike: bool,
    pub gate: bool,
}

pub struct Frame {
    pub input: Pair,
    pub feedback: Pair,
    pub return_gain: f32,
    pub sr: f32,
    pub bpm: f32,
    pub pitch: f32,
    pub macros: [f32; 3],
    pub weights: [f32; PROGRAMS],
    pub freeze: f32,
    pub strike: bool,
}

pub trait Cartridge: Sized {
    type Settings;
    const PROGRAM_NAMES: [&'static str; PROGRAMS];
    const MACROS: [&'static str; 3];
    fn init(slot: &mut core::mem::MaybeUninit<Self>) -> &mut Self;
    fn reset(&mut self);
    fn render(&mut self, frame: &Frame, settings: &Self::Settings) -> Pair;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Patch<S> {
    pub program: f32,
    pub macros: [f32; 3],
    pub mix: f32,
    pub feedback: f32,
    pub freeze: bool,
    pub settings: S,
}

#[derive(Default)]
struct State {
    gate: bool,
    rate: f32,
    weights: [f32; PROGRAMS],
    freeze: f32,
    mix: f32,
    feedback: f32,
}

/// One instance per patch. Program changes interpolate routing inside the
/// cartridge, without allocating another engine or resetting delay lines.
pub struct Host<C: Cartridge> {
    state: State,
    engine: C,
}

impl<C: Cartridge> Host<C> {
    pub fn init(slot: &mut core::mem::MaybeUninit<Self>) -> &mut Self {
        init_fields!(slot, Self {
            state: State::default(),
            engine => C::init,
        })
    }

    pub fn reset(&mut self) {
        self.state = State::default();
        self.engine.reset();
    }

    /// Returns the insert output and an independent wet-only send.
    pub fn process(
        &mut self,
        input: Pair,
        ret: Option<Pair>,
        sr: f32,
        bpm: f32,
        p: &Patch<C::Settings>,
        ctl: Controls,
    ) -> (Pair, Pair) {
        let sr = if sr.is_finite() {
            sr.clamp(8000.0, 384000.0)
        } else {
            48000.0
        };
        let fresh = self.state.rate != sr;
        if fresh {
            self.reset();
            self.state.rate = sr;
        }
        let s = &mut self.state;
        let program = ctl
            .bus
            .map_or((p.program + 0.5) as usize, |bus| usize::from(bus & 7));
        let slew = if fresh { 1.0 } else { 1.0 / (1.0 + sr * 0.012) };
        for (i, w) in s.weights.iter_mut().enumerate() {
            let target = if i == program { 1.0 } else { 0.0 };
            *w += (target - *w) * slew;
            if (*w - target).abs() < 1e-6 {
                *w = target;
            }
        }
        s.mix += (p.mix - s.mix) * slew;
        s.feedback += (p.feedback - s.feedback) * slew;
        let sign = if p.freeze || ctl.freeze { 1.0 } else { -1.0 };
        s.freeze = (s.freeze + sign / (sr * 0.008)).clamp(0.0, 1.0);
        let clean = |x: f32| flush_denorm(x).clamp(-2.0, 2.0);
        let dry = input.map(|x| if x.is_finite() { x } else { 0.0 });
        let frame = Frame {
            input: dry.map(clean),
            return_gain: if ret.is_some() { s.feedback } else { 0.0 },
            feedback: ret
                .unwrap_or_default()
                .map(|x| clean(x) * s.feedback.clamp(0.0, 1.0)),
            sr,
            bpm: if bpm.is_finite() {
                bpm.clamp(10.0, 999.0)
            } else {
                120.0
            },
            pitch: clean_cv(ctl.pitch).clamp(-4.0, 4.0),
            macros: core::array::from_fn(|i| {
                (p.macros[i] + clean_cv(ctl.macros[i]) * 0.1).clamp(0.0, 1.0)
            }),
            weights: s.weights,
            freeze: s.freeze,
            strike: ctl.strike || (ctl.gate && !s.gate),
        };
        s.gate = ctl.gate;
        let wet = self.engine.render(&frame, &p.settings).map(clean);
        let main = core::array::from_fn(|i| dry[i] * (1.0 - s.mix) + wet[i] * s.mix);
        (main, wet)
    }
}

fn clean_cv(x: f32) -> f32 {
    flush_denorm(x).clamp(-10.0, 10.0)
}
