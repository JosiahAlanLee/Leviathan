// SPDX-License-Identifier: BSD-3-Clause
// Copyright (c) 2026, Josiah Alan Lee

//! Droid's dynamic graph sources and their original shaper/DC blocker/SVF.
//!
//! Ported at the author's request from Leviathan_Droid at
//! 455a9a300db925c5640ad34080f2a59b0a8a6970. The shared control clock lives
//! in `Part`; note phases, resonators and envelopes live in `Voice`. A rack
//! advances a part once, then borrows it for both its note and release tail.
//! `Instrument` provides the same split for a single Patch Studio node.

use crate::droid_coupled::Lattice;
use crate::droid_imprint::{ImprintAnalyzer, ImprintState};
use crate::droid_math::{exp, exp2, sin_radians, tanh};
use crate::droid_memory::{GranularVoice, MemoryView};
use crate::droid_memory_bank::Host as MemoryHost;
use crate::droid_spectrum::{decode, RecurrentState, SpectralState, INTERVAL};
use crate::wrap_turns;
use core::f32::consts::{FRAC_PI_2, PI, TAU};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Resonator,
    CoupledPhase,
    Neural,
    Recurrent,
    Granular,
    Imprint,
}

impl Source {
    pub const ALL: [Self; 6] = [
        Self::Resonator,
        Self::CoupledPhase,
        Self::Neural,
        Self::Recurrent,
        Self::Granular,
        Self::Imprint,
    ];
    pub const fn from_index(index: usize) -> Self {
        Self::ALL[index % 6]
    }
    pub const fn index(self) -> usize {
        self as usize
    }
    pub const fn label(self) -> &'static str {
        match self {
            Self::Resonator => "Resonator lattice",
            Self::CoupledPhase => "Coupled phase",
            Self::Neural => "Neural spectrum",
            Self::Recurrent => "Recurrent spectrum",
            Self::Granular => "Granular memory",
            Self::Imprint => "Spectral imprint",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shaper {
    Bypass,
    SineFold,
    Ring,
    Saturate,
}

impl Shaper {
    pub const ALL: [Self; 4] = [Self::Bypass, Self::SineFold, Self::Ring, Self::Saturate];
    pub const fn from_index(index: usize) -> Self {
        Self::ALL[index % 4]
    }
    pub const fn index(self) -> usize {
        self as usize
    }
    pub const fn label(self) -> &'static str {
        match self {
            Self::Bypass => "Bypass",
            Self::SineFold => "Sine fold",
            Self::Ring => "Ring",
            Self::Saturate => "Saturate",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    Bypass,
    LowPass,
    BandPass,
    HighPass,
}

impl Filter {
    pub const ALL: [Self; 4] = [Self::Bypass, Self::LowPass, Self::BandPass, Self::HighPass];
    pub const fn from_index(index: usize) -> Self {
        Self::ALL[index % 4]
    }
    pub const fn index(self) -> usize {
        self as usize
    }
    pub const fn label(self) -> &'static str {
        match self {
            Self::Bypass => "Bypass",
            Self::LowPass => "Low pass",
            Self::BandPass => "Band pass",
            Self::HighPass => "High pass",
        }
    }
}

/// Controls are normalized except attack/release, which are seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Params {
    pub source: Source,
    pub xyzw: [f32; 4],
    pub shaper: Shaper,
    pub filter: Filter,
    pub neural_mix: f32,
    pub depth: f32,
    pub attack: f32,
    pub release: f32,
    pub level: f32,
    /// Zero-based host bank. Empty or unavailable memory is silent.
    pub memory_bank: u8,
    pub reverse: bool,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            source: Source::Resonator,
            xyzw: [32.0 / 127.0, 45.0 / 127.0, 64.0 / 127.0, 64.0 / 127.0],
            shaper: Shaper::Bypass,
            filter: Filter::Bypass,
            neural_mix: 1.0,
            depth: 96.0 / 127.0,
            attack: 0.004,
            release: 0.085,
            level: 0.7,
            memory_bank: 0,
            reverse: false,
        }
    }
}

impl Params {
    pub fn sanitized(self) -> Self {
        let default = Self::default();
        Self {
            xyzw: core::array::from_fn(|i| finite(self.xyzw[i], 0.0, 1.0, default.xyzw[i])),
            neural_mix: finite(self.neural_mix, 0.0, 1.0, default.neural_mix),
            depth: finite(self.depth, 0.0, 1.0, default.depth),
            attack: finite(self.attack, 0.001, 0.301, default.attack),
            release: finite(self.release, 0.005, 2.005, default.release),
            level: finite(self.level, 0.0, 1.0, default.level),
            memory_bank: self
                .memory_bank
                .min((crate::droid_memory_bank::BANKS - 1) as u8),
            ..self
        }
    }

    /// Eight tracker macros. Each machine names its last two controls in
    /// the registry; the Patch Studio node exposes the full parameter set.
    pub(crate) fn from_macros(source: Source, p: &[f32; 8]) -> Self {
        let mut out = Self {
            source,
            xyzw: [p[0], p[1], p[2], p[3]],
            shaper: Shaper::from_index((finite(p[4], 0.0, 1.0, 0.0) * 3.0 + 0.5) as usize),
            filter: Filter::from_index((finite(p[5], 0.0, 1.0, 0.0) * 3.0 + 0.5) as usize),
            ..Self::default()
        };
        match source {
            Source::Resonator | Source::CoupledPhase => {
                out.attack = crate::macro_units::droid_attack(p[6]);
                out.release = crate::macro_units::droid_release(p[7]);
            }
            Source::Neural => {
                out.neural_mix = p[6];
                out.release = crate::macro_units::droid_release(p[7]);
            }
            Source::Recurrent => {
                out.neural_mix = p[6];
                out.depth = p[7];
            }
            Source::Granular | Source::Imprint => {
                out.memory_bank = (finite(p[6], 0.0, 1.0, 0.0)
                    * (crate::droid_memory_bank::BANKS - 1) as f32
                    + 0.5) as u8;
                if source == Source::Granular {
                    out.reverse = p[7] >= 0.5;
                } else {
                    out.release = crate::macro_units::droid_release(p[7]);
                }
            }
        }
        out.sanitized()
    }
}

#[inline]
fn finite(value: f32, min: f32, max: f32, fallback: f32) -> f32 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        fallback
    }
}

#[inline]
fn rate(sample_rate: f32) -> f32 {
    finite(sample_rate, 8_000.0, 768_000.0, 48_000.0)
}

/// Source order: shaper -> DC removal -> continuously running SVF -> tap.
/// Even the bypass tap has the source's 12 Hz DC removal.
#[derive(Clone, Debug, Default)]
struct GraphState {
    low: f32,
    dc: f32,
    band: f32,
}

impl GraphState {
    fn process(
        &mut self,
        mut x: f32,
        aux: f32,
        shape: Shaper,
        filter: Filter,
        drive: f32,
        g: f32,
        k: f32,
        dc_coefficient: f32,
    ) -> f32 {
        x = match shape {
            Shaper::Bypass => x,
            Shaper::SineFold => sin_radians(TAU * (x * (0.25 + 1.75 * drive))),
            Shaper::Ring => x + (x * aux - x) * drive,
            Shaper::Saturate => tanh(x * (1.0 + 12.0 * drive)),
        };
        let clean = x - self.dc;
        self.dc += dc_coefficient * clean;
        let b = (self.band + g * (clean - self.low)) / (1.0 + g * (g + k));
        let l = self.low + g * b;
        self.band = 2.0 * b - self.band;
        self.low = 2.0 * l - self.low;
        if !self.band.is_finite() || !self.low.is_finite() || !self.dc.is_finite() {
            *self = Self::default();
            return 0.0;
        }
        if self.band.abs() < 1e-20 {
            self.band = 0.0;
        }
        if self.low.abs() < 1e-20 {
            self.low = 0.0;
        }
        if self.dc.abs() < 1e-20 {
            self.dc = 0.0;
        }
        match filter {
            Filter::Bypass => clean,
            Filter::LowPass => tanh(l),
            Filter::BandPass => tanh(b),
            Filter::HighPass => tanh(clean - k * b - l),
        }
    }
}

/// One per tracker lane, shared by its simultaneous sounding notes.
#[derive(Clone, Debug, Default)]
pub(crate) struct Part {
    controls: [f32; 4],
    ready: bool,
    tick: u32,
    sample_rate: f32,
    smooth: f32,
    dc_coefficient: f32,
    g: f32,
    k: f32,
    neural: SpectralState,
    recurrent: RecurrentState,
    imprint: ImprintState,
    memory_clear_epoch: Option<u64>,
    note_age: u32,
    granular_seed: u32,
    memory_bank: u8,
    reverse: bool,
}

impl Part {
    /// The host's lane/node identity and note allocation replace Droid's
    /// four-part MIDI allocator; the original hash and default seed remain.
    pub(crate) fn note_on(&mut self, identity: u32) {
        self.note_age = self.note_age.wrapping_add(1);
        self.granular_seed = self.note_age.wrapping_mul(0x9e37_79b9)
            ^ 65_u32.wrapping_mul(0x85eb_ca6b)
            ^ identity.wrapping_add(1);
    }

    pub(crate) fn advance(&mut self, params: Params, sample_rate: f32, sounding: bool) {
        self.advance_memory(params, sample_rate, sounding, None);
    }

    pub(crate) fn advance_host(
        &mut self,
        params: Params,
        sample_rate: f32,
        sounding: bool,
        memory: Option<&dyn MemoryHost>,
    ) {
        if let Some(host) = memory.filter(|_| params.source == Source::Imprint) {
            let params = params.sanitized();
            host.with_bank(
                usize::from(params.memory_bank),
                &mut |view, analyzer, epoch| {
                    self.advance_memory(
                        params,
                        sample_rate,
                        sounding,
                        Some((view, analyzer, epoch)),
                    );
                    0.0
                },
            );
        } else {
            self.advance(params, sample_rate, sounding);
        }
    }

    fn advance_memory(
        &mut self,
        params: Params,
        sample_rate: f32,
        sounding: bool,
        memory: Option<(MemoryView<'_>, &ImprintAnalyzer, u64)>,
    ) {
        let p = params.sanitized();
        let sr = rate(sample_rate);
        self.memory_bank = p.memory_bank;
        self.reverse = p.reverse;
        let rate_changed = sr != self.sample_rate;
        if rate_changed {
            self.sample_rate = sr;
            self.smooth = 1.0 - exp(-1.0 / (0.012 * sr));
            self.dc_coefficient = 1.0 - exp(-TAU * 12.0 / sr);
        }
        if !self.ready {
            self.controls = p.xyzw;
            self.ready = true;
        }
        for (value, target) in self.controls.iter_mut().zip(p.xyzw) {
            let delta = target - *value;
            if delta.abs() < 1e-20 {
                *value = target;
            } else {
                *value += self.smooth * delta;
            }
        }
        let tick = self.tick;
        self.tick = self.tick.wrapping_add(1);
        if tick & 15 == 0 || rate_changed {
            let hz = (30.0 * exp2(9.228_819 * self.controls[0])).min(sr * 0.40);
            let angle = PI * hz / sr;
            self.g = sin_radians(angle) / sin_radians(angle + FRAC_PI_2);
            self.k = 2.0 - 1.7 * self.controls[3];
        }
        if tick as usize & (INTERVAL - 1) == 0 {
            let used = sounding
                && p.neural_mix > 0.0
                && matches!(p.source, Source::Neural | Source::Recurrent);
            if used {
                let latent = if p.source == Source::Recurrent {
                    self.recurrent
                        .advance(self.controls, INTERVAL as f64 / f64::from(sr), p.depth)
                } else {
                    self.recurrent.reset();
                    self.controls
                };
                self.neural.target(decode(latent), p.neural_mix);
            } else if self.neural.active {
                self.recurrent.reset();
                if self.neural.mix > 0.00001 {
                    self.neural.target([0.0; 16], 0.0);
                } else {
                    self.neural = SpectralState::new();
                }
            }
        }
        if self.neural.active {
            self.neural.advance();
        }
        if let Some((_, _, epoch)) = memory {
            if self.memory_clear_epoch != Some(epoch) {
                self.imprint = ImprintState::default();
                self.memory_clear_epoch = Some(epoch);
            }
        } else if p.source == Source::Imprint {
            self.imprint = ImprintState::default();
        }
        if tick & 255 == 0 {
            if let Some((view, analyzer, _)) =
                memory.filter(|_| sounding && p.source == Source::Imprint)
            {
                self.imprint.target(
                    analyzer.analyze(view, self.controls[0], self.controls[1]),
                    usize::from(p.memory_bank),
                    view.version(),
                    self.controls[3],
                );
            } else {
                self.imprint = ImprintState::default();
            }
        }
        self.imprint.advance();
    }

    #[cfg(test)]
    pub(crate) fn controls(&self) -> [f32; 4] {
        self.controls
    }

    #[cfg(test)]
    pub(crate) fn clock(&self) -> u32 {
        self.tick
    }

    #[cfg(test)]
    pub(crate) fn spectrum_sample(&self, phase: f32, inc: f32) -> f32 {
        self.neural.sample(phase, inc)
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Voice {
    params: Params,
    phase: f32,
    mod_phase: f32,
    lattice: Lattice,
    granular: GranularVoice,
    graph: GraphState,
    envelope: f32,
    velocity: f32,
    active: bool,
    previous: f32,
    stolen: f32,
    steal_weight: f32,
    sample_rate: f32,
    attack_seconds: f32,
    release_seconds: f32,
    attack: f32,
    release: f32,
    steal: f32,
}

impl Voice {
    pub(crate) fn active(&self) -> bool {
        self.active
    }
    pub(crate) fn parameters(&self) -> Params {
        self.params
    }

    pub(crate) fn step(
        &mut self,
        part: &Part,
        hz: f32,
        sample_rate: f32,
        gate: bool,
        trigger: Option<f32>,
        params: Params,
        phase_mod: f32,
        amp_mod: f32,
    ) -> f32 {
        self.step_memory(
            part,
            hz,
            sample_rate,
            gate,
            trigger,
            params,
            phase_mod,
            amp_mod,
            MemoryView::empty(),
        )
    }

    pub(crate) fn step_host(
        &mut self,
        part: &Part,
        hz: f32,
        sample_rate: f32,
        gate: bool,
        trigger: Option<f32>,
        params: Params,
        phase_mod: f32,
        amp_mod: f32,
        memory: Option<&dyn MemoryHost>,
    ) -> f32 {
        if let Some(host) = memory.filter(|_| params.source == Source::Granular) {
            host.with_bank(usize::from(part.memory_bank), &mut |view, _, _| {
                self.step_memory(
                    part,
                    hz,
                    sample_rate,
                    gate,
                    trigger,
                    params,
                    phase_mod,
                    amp_mod,
                    view,
                )
            })
        } else {
            self.step(
                part,
                hz,
                sample_rate,
                gate,
                trigger,
                params,
                phase_mod,
                amp_mod,
            )
        }
    }

    fn step_memory(
        &mut self,
        part: &Part,
        hz: f32,
        sample_rate: f32,
        gate: bool,
        trigger: Option<f32>,
        params: Params,
        phase_mod: f32,
        amp_mod: f32,
        memory: MemoryView<'_>,
    ) -> f32 {
        let p = params.sanitized();
        self.params = p;
        let sr = rate(sample_rate);
        if sr != self.sample_rate || p.attack != self.attack_seconds {
            self.attack = 1.0 - exp(-1.0 / (p.attack * sr));
        }
        if sr != self.sample_rate || p.release != self.release_seconds {
            self.release = exp(-1.0 / (p.release * sr));
        }
        if sr != self.sample_rate {
            self.steal = exp(-1.0 / (0.003 * sr));
        }
        self.sample_rate = sr;
        self.attack_seconds = p.attack;
        self.release_seconds = p.release;
        if let Some(velocity) = trigger {
            let velocity = finite(velocity, 0.0, 1.0, 0.0);
            let stealing = self.active && velocity > 0.0;
            self.stolen = if stealing { self.previous } else { 0.0 };
            self.steal_weight = if stealing { 1.0 } else { 0.0 };
            self.phase = 0.0;
            self.mod_phase = 0.0;
            self.lattice = Lattice::default();
            self.granular = GranularVoice::default();
            self.granular.seed(part.granular_seed);
            self.graph = GraphState::default();
            self.envelope = 0.0;
            self.velocity = velocity;
            self.active = velocity > 0.0;
            self.previous = 0.0;
        }
        if !self.active {
            return 0.0;
        }
        if gate {
            self.envelope += (1.0 - self.envelope) * self.attack;
        } else {
            self.envelope *= self.release;
            if self.envelope < 0.0001 {
                self.active = false;
                self.envelope = 0.0;
                self.previous = 0.0;
                self.stolen = 0.0;
                self.steal_weight = 0.0;
                return 0.0;
            }
        }
        let inc = (finite(hz, 0.0, sr, 0.0) / sr).min(0.2);
        self.phase = wrap_turns(self.phase + inc);
        let phase = wrap_turns(self.phase + 0.25 * finite(phase_mod, -1.0, 1.0, 0.0));
        let [x, y, z, w] = part.controls;
        self.mod_phase = wrap_turns(self.mod_phase + (inc * (1.0 + 3.0 * z)).min(0.45));
        let aux = sin_radians(TAU * self.mod_phase);
        let source = match p.source {
            Source::Resonator => self.lattice.step(self.phase, inc, z, w, 0.35 + 0.65 * x),
            Source::CoupledPhase => self.lattice.oscillator(phase, inc, x, z, w),
            Source::Neural | Source::Recurrent => part.neural.sample(phase, inc),
            Source::Granular => self.granular.sample(
                memory,
                usize::from(part.memory_bank),
                sr,
                finite(hz, 0.0, sr, 0.0) / 261.625_58,
                [x, y, z, w],
                part.reverse,
            ),
            Source::Imprint => part
                .imprint
                .sample(wrap_turns(phase + 0.25 * (z - 0.5)), inc),
        };
        let raw = self.graph.process(
            source,
            aux,
            p.shaper,
            p.filter,
            y,
            part.g,
            part.k,
            part.dc_coefficient,
        );
        let signal = raw
            * self.envelope
            * self.velocity
            * p.level
            * (1.0 + 0.5 * finite(amp_mod, -1.0, 1.0, 0.0));
        // Same bounded 3 ms note-steal crossfade as the classic Droid ports.
        let out = signal + (self.stolen - signal) * self.steal_weight;
        self.steal_weight *= self.steal;
        if self.steal_weight < 1e-20 {
            self.steal_weight = 0.0;
            self.stolen = 0.0;
        }
        self.previous = out;
        out
    }
}

/// One graph node, including its independent control history and note state.
#[derive(Clone, Debug, Default)]
pub struct Instrument {
    part: Part,
    voice: Voice,
}

impl Instrument {
    pub fn step(
        &mut self,
        hz: f32,
        sample_rate: f32,
        gate: bool,
        trigger: Option<f32>,
        params: Params,
        phase_mod: f32,
        amp_mod: f32,
    ) -> f32 {
        self.step_host(
            hz,
            sample_rate,
            gate,
            trigger,
            params,
            phase_mod,
            amp_mod,
            None,
            0,
        )
    }

    /// The same source graph with access to host-owned rolling capture banks.
    /// `identity` supplies a stable lane/node number for granular jitter seeds.
    pub fn step_host(
        &mut self,
        hz: f32,
        sample_rate: f32,
        gate: bool,
        trigger: Option<f32>,
        params: Params,
        phase_mod: f32,
        amp_mod: f32,
        memory: Option<&dyn MemoryHost>,
        identity: u32,
    ) -> f32 {
        if trigger.is_some_and(|v| v.is_finite() && v > 0.0) {
            self.part.note_on(identity);
        }
        self.part.advance_host(
            params,
            sample_rate,
            trigger.map_or(self.voice.active, |v| v.is_finite() && v > 0.0),
            memory,
        );
        self.voice.step_host(
            &self.part,
            hz,
            sample_rate,
            gate,
            trigger,
            params,
            phase_mod,
            amp_mod,
            memory,
        )
    }

    pub fn envelope(&self) -> f32 {
        self.voice.envelope
    }
}

const _: () = assert!(core::mem::size_of::<Instrument>() <= 640);

#[cfg(test)]
#[path = "droid_memory_lifecycle.rs"]
mod memory_lifecycle;

#[cfg(test)]
#[path = "droid_memory_graph_reference.rs"]
mod memory_reference;

#[cfg(test)]
mod extra_graph_tests {
    use super::*;

    #[test]
    fn sanitized_clamps_xyzw_and_falls_back_on_nan() {
        let p = Params {
            xyzw: [-1.0, 2.0, f32::NAN, f32::INFINITY],
            ..Params::default()
        };
        let s = p.sanitized();
        assert_eq!(s.xyzw[0], 0.0);
        assert_eq!(s.xyzw[1], 1.0);
        let d = Params::default();
        assert_eq!(s.xyzw[2], d.xyzw[2]);
        assert_eq!(s.xyzw[3], d.xyzw[3]);
    }

    #[test]
    fn sanitized_bounds_attack_release_and_neural_mix() {
        let p = Params {
            attack: 0.0,
            release: 100.0,
            neural_mix: -5.0,
            depth: 7.0,
            level: 3.0,
            ..Params::default()
        };
        let s = p.sanitized();
        assert!(s.attack >= 0.001 && s.attack <= 0.301);
        assert!(s.release >= 0.005 && s.release <= 2.005);
        assert!(s.neural_mix >= 0.0 && s.neural_mix <= 1.0);
        assert!(s.depth >= 0.0 && s.depth <= 1.0);
        assert!(s.level.is_finite());
    }

    #[test]
    fn from_index_round_trips_and_wraps() {
        for i in 0..12usize {
            assert_eq!(Source::from_index(i).index(), i % Source::ALL.len());
            assert_eq!(Shaper::from_index(i).index(), i % Shaper::ALL.len());
            assert_eq!(Filter::from_index(i).index(), i % Filter::ALL.len());
        }
        for s in Source::ALL { assert_eq!(Source::from_index(s.index()), s); }
        for s in Shaper::ALL { assert_eq!(Shaper::from_index(s.index()), s); }
        for f in Filter::ALL { assert_eq!(Filter::from_index(f.index()), f); }
    }

    #[test]
    fn default_params_sanitize_to_themselves() {
        let s = Params::default().sanitized();
        assert_eq!(s.xyzw, Params::default().xyzw);
        assert!((s.neural_mix - Params::default().neural_mix).abs() < 1e-7);
    }

    #[test]
    fn step_is_finite_for_extreme_and_invalid_inputs() {
        let mut inst = Instrument::default();
        for (hz, sr) in [
            (0.0, 48_000.0),
            (f32::NAN, 48_000.0),
            (440.0, 0.0),
            (440.0, f32::NAN),
            (1e9, 8_000.0),
            (-10.0, 48_000.0),
        ] {
            let out = inst.step(hz, sr, true, Some(0.5), Params::default(), 0.0, 0.0);
            assert!(out.is_finite(), "output not finite for hz={hz} sr={sr}");
        }
    }

    #[test]
    fn identical_instruments_are_deterministic() {
        let params = Params::default();
        let mut a = Instrument::default();
        let mut b = Instrument::default();
        for i in 0..64 {
            let hz = 110.0 + (i as f32) * 7.0;
            assert_eq!(
                a.step(hz, 48_000.0, true, Some(0.8), params, 0.0, 0.0),
                b.step(hz, 48_000.0, true, Some(0.8), params, 0.0, 0.0)
            );
        }
    }

    #[test]
    fn idle_voice_reports_inactive_and_zero_output() {
        let mut inst = Instrument::default();
        let out = inst.step(440.0, 48_000.0, false, None, Params::default(), 0.0, 0.0);
        assert_eq!(out, 0.0);
        assert!(!inst.voice.active());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dynamic_voices_match_observed_cpp_controls_envelopes_and_outputs() {
        struct Reader {
            bytes: &'static [u8],
            cursor: usize,
        }
        impl Reader {
            fn u32(&mut self) -> u32 {
                let value = u32::from_le_bytes(
                    self.bytes[self.cursor..self.cursor + 4].try_into().unwrap(),
                );
                self.cursor += 4;
                value
            }
            fn f32(&mut self) -> f32 {
                f32::from_bits(self.u32())
            }
            fn array<const N: usize>(&mut self) -> [f32; N] {
                core::array::from_fn(|_| self.f32())
            }
        }
        let bytes = include_bytes!("../tests/fixtures/droid_dynamic_455a9a3.bin");
        assert_eq!(&bytes[..8], b"LDDY0001");
        let mut r = Reader { bytes, cursor: 8 };
        let cases = r.u32();
        assert_eq!(cases, 48);
        for case in 0..cases {
            let source = match r.u32() {
                4 => Source::Resonator,
                5 => Source::CoupledPhase,
                6 => Source::Neural,
                9 => Source::Recurrent,
                _ => unreachable!(),
            };
            let shaper = Shaper::from_index(r.u32() as usize);
            let filter = Filter::from_index(r.u32() as usize);
            let sr = r.u32() as f32;
            let _note = r.u32();
            let frames = r.u32();
            let note_off = r.u32();
            let controls_change = r.u32();
            let mix_off = r.u32();
            let depth_change = r.u32();
            let records = r.u32();
            let hz = r.f32();
            let level = r.f32();
            let velocity = r.f32();
            let neural_mix = r.f32();
            let depth = r.f32();
            let initial = r.array();
            let target = r.array();
            let mut params = Params {
                source,
                xyzw: initial,
                shaper,
                filter,
                level,
                neural_mix,
                depth,
                ..Params::default()
            };
            let mut instrument = Instrument::default();
            let mut next = r.u32();
            let mut recorded = 0;
            for frame in 0..frames {
                if frame == controls_change {
                    params.xyzw = target;
                }
                if frame == depth_change {
                    params.depth = 1.0;
                }
                if frame == mix_off {
                    params.neural_mix = 0.0;
                }
                let sample = instrument.step(
                    hz,
                    sr,
                    frame < note_off,
                    (frame == 0).then_some(velocity),
                    params,
                    0.0,
                    0.0,
                );
                if frame != next {
                    continue;
                }
                let expected: [f32; 17] = r.array();
                // The source observer is before stereo panning/master; its
                // voice still includes Droid's fixed 0.10 part headroom.
                assert!(
                    (sample - expected[16] * 10.0).abs() < 2e-6,
                    "case {case} {source:?}/{shaper:?}/{filter:?}, frame {frame}: {sample} vs {}",
                    expected[16] * 10.0
                );
                assert!((instrument.envelope() - expected[2]).abs() < 1.2e-7);
                assert_eq!(instrument.voice.phase, expected[3]);
                assert_eq!(instrument.voice.mod_phase, expected[4]);
                assert!((instrument.part.g - expected[6]).abs() < 1e-5);
                assert_eq!(instrument.part.k, expected[7]);
                assert_eq!(instrument.part.controls(), expected[8..12]);
                assert_eq!(instrument.part.neural.mix, expected[12]);
                for (actual, expected) in [
                    instrument.voice.graph.low,
                    instrument.voice.graph.dc,
                    instrument.voice.graph.band,
                ]
                .into_iter()
                .zip(expected[13..16].iter().copied())
                {
                    assert!(
                        (actual - expected).abs() < 1e-5,
                        "case {case}, frame {frame}: graph state"
                    );
                }
                assert_eq!(instrument.part.clock(), frame + 1);
                recorded += 1;
                if recorded < records {
                    next = r.u32();
                }
            }
            assert_eq!(recorded, records);
        }
        assert_eq!(r.cursor, bytes.len());
    }

    #[test]
    fn zero_velocity_trigger_deactivates_the_model_on_its_control_tick() {
        for velocity in [0.0, f32::NAN, f32::INFINITY] {
            let params = Params {
                source: Source::Recurrent,
                ..Params::default()
            };
            let mut instrument = Instrument::default();
            for frame in 0..1024 {
                instrument.step(
                    220.0,
                    48_000.0,
                    true,
                    (frame == 0).then_some(1.0),
                    params,
                    0.0,
                    0.0,
                );
            }
            let previous_mix = instrument.part.neural.mix;
            assert_eq!(
                instrument.step(220.0, 48_000.0, true, Some(velocity), params, 0.0, 0.0),
                0.0
            );
            assert!(!instrument.voice.active());
            assert!(instrument.part.neural.mix < previous_mix);
        }
    }

    #[test]
    fn graph_processor_matches_unmodified_cpp_header() {
        let bytes = include_bytes!("../tests/fixtures/droid_graph_455a9a3.bin");
        assert_eq!(&bytes[..8], b"LDGR0001");
        let mut cursor = 8;
        let u32_at = |cursor: &mut usize| {
            let word = u32::from_le_bytes(bytes[*cursor..*cursor + 4].try_into().unwrap());
            *cursor += 4;
            word
        };
        let float_at = |cursor: &mut usize| f32::from_bits(u32_at(cursor));
        let cases = u32_at(&mut cursor);
        assert_eq!(cases, 52);
        for case in 0..cases {
            let shape = Shaper::from_index(u32_at(&mut cursor) as usize);
            let filter = Filter::from_index(u32_at(&mut cursor) as usize);
            let frames = u32_at(&mut cursor);
            let _sr = float_at(&mut cursor);
            let mut graph = GraphState {
                low: float_at(&mut cursor),
                dc: float_at(&mut cursor),
                band: float_at(&mut cursor),
            };
            for frame in 0..frames {
                let expected: [f32; 10] = core::array::from_fn(|_| float_at(&mut cursor));
                let actual = graph.process(
                    expected[0],
                    expected[1],
                    shape,
                    filter,
                    expected[2],
                    expected[3],
                    expected[4],
                    expected[5],
                );
                for (index, (actual, expected)) in [actual, graph.low, graph.dc, graph.band]
                    .into_iter()
                    .zip(expected[6..].iter().copied())
                    .enumerate()
                {
                    assert!((actual - expected).abs() < 2e-5,
                        "case {case}, {shape:?}/{filter:?}, frame {frame}, field {index}: {actual} vs {expected}");
                }
            }
        }
        assert_eq!(cursor, bytes.len());
    }

    #[test]
    fn filter_mapping_and_clocks_follow_source_at_each_rate() {
        for sr in [8_000.0, 44_100.0, 48_000.0, 96_000.0, 192_000.0] {
            for i in 0..=128 {
                let x = i as f32 / 128.0;
                let p = Params {
                    xyzw: [x, 0.5, 0.5, 1.0 - x],
                    ..Params::default()
                };
                let mut part = Part::default();
                part.advance(p, sr, true);
                let hz = (30.0 * 600.0_f32.powf(x)).min(sr * 0.4);
                let g = (PI * hz / sr).tan();
                assert!((part.g - g).abs() < 1e-5, "{sr}, X={x}: {} vs {g}", part.g);
                assert_eq!(part.k, 2.0 - 1.7 * (1.0 - x));
                assert!((part.dc_coefficient - (1.0 - (-TAU * 12.0 / sr).exp())).abs() < 1.2e-7);
            }
            let mut part = Part::default();
            let mut p = Params::default();
            part.advance(p, sr, false);
            let first_g = part.g;
            p.xyzw[0] = 1.0;
            for _ in 1..16 {
                part.advance(p, sr, false);
                assert_eq!(part.g, first_g);
            }
            part.advance(p, sr, false);
            assert!(part.g > first_g);
            assert_eq!(part.clock(), 17);
        }
    }

    #[test]
    fn spectrum_and_slew_continue_across_notes_but_panic_restarts_them() {
        for source in [Source::Neural, Source::Recurrent] {
            let mut params = Params {
                source,
                ..Params::default()
            };
            let mut a = Instrument::default();
            for frame in 0..4096 {
                a.step(
                    220.0,
                    48_000.0,
                    true,
                    (frame == 0).then_some(1.0),
                    params,
                    0.0,
                    0.0,
                );
            }
            let mut b = a.clone();
            params.xyzw = [1.0, 0.0, 0.9, 0.2];
            for frame in 0..512 {
                a.step(
                    440.0,
                    48_000.0,
                    true,
                    (frame % 31 == 0).then_some(0.8),
                    params,
                    0.0,
                    0.0,
                );
                b.step(220.0, 48_000.0, true, None, params, 0.0, 0.0);
                assert_eq!(a.part.controls(), b.part.controls());
                assert_eq!(a.part.clock(), b.part.clock());
                assert_eq!(
                    a.part.spectrum_sample(0.173, 0.01),
                    b.part.spectrum_sample(0.173, 0.01)
                );
            }
            a = Instrument::default();
            b = Instrument::default();
            for frame in 0..512 {
                let trigger = (frame == 0).then_some(0.8);
                assert_eq!(
                    a.step(440.0, 48_000.0, true, trigger, params, 0.0, 0.0),
                    b.step(440.0, 48_000.0, true, trigger, params, 0.0, 0.0)
                );
            }
        }
    }

    #[test]
    fn phase_modulation_cannot_excite_the_resonator() {
        let p = Params {
            source: Source::Resonator,
            ..Params::default()
        };
        let mut a = Instrument::default();
        let mut b = Instrument::default();
        for frame in 0..4096 {
            let trigger = (frame == 0).then_some(1.0);
            let modulation = if frame % 2 == 0 { -1.0 } else { 1.0 };
            let plain = a.step(110.0, 48_000.0, true, trigger, p, 0.0, 0.0);
            let modulated = b.step(110.0, 48_000.0, true, trigger, p, modulation, 0.0);
            assert_eq!(plain, modulated, "sample {frame}");
        }
    }

    #[test]
    fn idle_parts_fade_spectrum_and_release_voices_to_exact_silence() {
        for source in Source::ALL {
            let p = Params {
                source,
                ..Params::default()
            };
            let mut instrument = Instrument::default();
            assert_eq!(
                instrument.step(220.0, 48_000.0, true, None, p, 0.0, 0.0),
                0.0
            );
            let mut energy = 0.0;
            for frame in 0..4096 {
                let sample = instrument.step(
                    220.0,
                    48_000.0,
                    true,
                    (frame == 0).then_some(1.0),
                    p,
                    0.0,
                    0.0,
                );
                energy += sample * sample;
            }
            if matches!(source, Source::Granular | Source::Imprint) {
                assert_eq!(energy, 0.0, "unavailable memory must be silent");
            } else {
                assert!(energy > 0.01, "{source:?}");
            }
            for _ in 0..48_000 {
                instrument.step(220.0, 48_000.0, false, None, p, 0.0, 0.0);
            }
            assert!(!instrument.voice.active());
            assert_eq!(instrument.envelope(), 0.0);
            assert!(!instrument.part.neural.active);
            assert_eq!(
                instrument.step(220.0, 48_000.0, false, None, p, 0.0, 0.0),
                0.0
            );
        }
    }

    #[test]
    fn bounded_retriggers_extremes_and_invalid_inputs_remain_finite() {
        for source in Source::ALL {
            for shaper in Shaper::ALL {
                for filter in Filter::ALL {
                    let mut params = Params {
                        source,
                        shaper,
                        filter,
                        level: 1.0,
                        xyzw: [1.0; 4],
                        attack: 0.001,
                        ..Params::default()
                    };
                    let mut instrument = Instrument::default();
                    for frame in 0..2048 {
                        if frame == 1024 {
                            params.xyzw = [0.0; 4];
                        }
                        let sample = instrument.step(
                            20_000.0,
                            8_000.0,
                            true,
                            (frame % 31 == 0).then_some(1.0),
                            params,
                            (frame % 2) as f32 * 2.0 - 1.0,
                            1.0,
                        );
                        assert!(
                            sample.is_finite() && sample.abs() <= 3.01,
                            "{source:?}/{shaper:?}/{filter:?}: {sample}"
                        );
                    }
                    params.xyzw = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -10.0];
                    params.attack = f32::NAN;
                    params.release = f32::INFINITY;
                    for frame in 0..128 {
                        assert!(instrument
                            .step(
                                f32::NAN,
                                f32::NAN,
                                true,
                                (frame == 0).then_some(1.0),
                                params,
                                f32::NAN,
                                f32::INFINITY
                            )
                            .is_finite());
                    }
                }
            }
        }
    }
}
