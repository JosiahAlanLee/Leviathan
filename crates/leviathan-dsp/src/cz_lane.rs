// SPDX-License-Identifier: BSD-3-Clause
//! Optional, host-owned CZ tracker layer and stereo chorus.
//!
//! Existing Tone A stays in SynthRack. All additional oscillators, retired
//! voices and delay history are preallocated here before audio starts. Disabled
//! lanes never enter this path, preserving the original CZ PCM and rack size.
use crate::{
    cz_env::CzTonePatch,
    dac,
    mn3209_chorus::{Mn3209Chorus, Mn3209Params},
    ChipBackend,
};
use leviathan_core::NUM_LANES;

/// A host can place State in a Box without putting its full value on the stack.
pub trait Host {
    fn borrow_mut(&self) -> core::cell::RefMut<'_, State>;
    fn borrow(&self) -> core::cell::Ref<'_, State>;
}
impl Host for core::cell::RefCell<State> {
    fn borrow_mut(&self) -> core::cell::RefMut<'_, State> {
        self.borrow_mut()
    }
    fn borrow(&self) -> core::cell::Ref<'_, State> {
        self.borrow()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Config {
    pub enabled: bool,
    pub tone_mix: bool,
    pub macro_depth: f32,
    /// None selects the existing native macro-driven CZ voice.
    pub tone_b: Option<CzTonePatch>,
    pub tone_b_detune_cents: f32,
    pub tone_b_mix: f32,
    pub chorus: Mn3209Params,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: false,
            tone_mix: false,
            macro_depth: 1.0,
            tone_b: None,
            tone_b_detune_cents: 0.0,
            tone_b_mix: 0.5,
            chorus: Mn3209Params::default(),
        }
    }
}
impl Config {
    pub fn is_valid(&self) -> bool {
        self.macro_depth.is_finite()
            && (0.0..=1.0).contains(&self.macro_depth)
            && self.tone_b_detune_cents.is_finite()
            && (-50.0..=50.0).contains(&self.tone_b_detune_cents)
            && self.tone_b_mix.is_finite()
            && (0.0..=1.0).contains(&self.tone_b_mix)
            && self.tone_b.as_ref().is_none_or(crate::cz5000::valid_tone)
            && self.chorus.is_valid()
    }
}

#[derive(Clone, Debug)]
struct Layer {
    voice: ChipBackend,
    rng: u32,
    config: Config,
    params: [f32; 8],
    hz: f32,
    calibrated: bool,
    converter: dac::ConverterProfile,
    converter_state: dac::DacStage,
    effective_a: Option<CzTonePatch>,
    effective_b: Option<CzTonePatch>,
}
impl Default for Layer {
    fn default() -> Self {
        Self {
            voice: ChipBackend::new(),
            rng: 0x435a_500b,
            config: Config::default(),
            params: [0.0; 8],
            hz: 261.625_58,
            calibrated: false,
            converter: dac::ConverterProfile::Bypass,
            converter_state: dac::DacStage::default(),
            effective_a: None,
            effective_b: None,
        }
    }
}
impl Layer {
    fn mix(&mut self, a: [f32; 2], rate: f32, gate: bool, trigger: Option<f32>) -> [f32; 2] {
        if !self.config.enabled || !self.config.tone_mix {
            return a;
        }
        self.voice.set_tone(self.config.tone_b);
        let effective = self.config.tone_b.map(|tone| {
            crate::cz5000::tracker_macro_tone(&tone, &self.params, self.config.macro_depth)
        });
        let refresh = envelope_changed(self.effective_b, effective);
        self.effective_b = effective;
        let hz = self.hz * crate::upd933::fast_exp2_f32(self.config.tone_b_detune_cents / 1200.0);
        let mut b = self.voice.step_cz(
            hz,
            rate,
            gate,
            trigger,
            &self.params,
            &mut self.rng,
            self.calibrated,
            effective.map(|tone| (tone, refresh)),
        );
        if self.converter != dac::ConverterProfile::Bypass {
            b = self.converter_state.step(b, rate, self.converter, 0.0);
        }
        let mix = self.config.tone_b_mix;
        if mix == 0.0 {
            return a;
        }
        a.map(|sample| sample * (1.0 - mix) + b * mix)
    }
}

#[derive(Debug)]
struct Lane {
    config: Config,
    reset_requested: bool,
    primary: Layer,
    retired: Layer,
    retired_active: bool,
    chorus: Mn3209Chorus,
}
impl Default for Lane {
    fn default() -> Self {
        Self {
            config: Config::default(),
            reset_requested: false,
            primary: Layer::default(),
            retired: Layer::default(),
            retired_active: false,
            chorus: Mn3209Chorus::default(),
        }
    }
}
impl Lane {
    fn reset(&mut self) {
        self.reset_requested = false;
        self.primary = Layer::default();
        self.retired = Layer::default();
        self.retired_active = false;
        self.chorus.reset();
    }
}

/// Sized, allocation-free state. Construct outside the real-time callback.
#[derive(Debug)]
pub struct State {
    lanes: [Lane; NUM_LANES],
    sample_rate: f32,
    epoch: Option<u64>,
}
impl State {
    pub fn new(sample_rate: f32) -> Self {
        let mut state = core::mem::MaybeUninit::uninit();
        Self::init(&mut state, sample_rate);
        // SAFETY: init initializes every field and lane in this storage.
        unsafe { state.assume_init() }
    }
    pub fn init(slot: &mut core::mem::MaybeUninit<Self>, sample_rate: f32) -> &mut Self {
        init_fields!(slot, Self {
            lanes => |slot| crate::init::array(slot, |_| Lane::default()),
            sample_rate: if sample_rate.is_finite() && sample_rate > 0.0 { sample_rate } else { 48_000.0 },
            epoch: None,
        })
    }
    pub fn set_config(&mut self, lane: usize, config: Config) -> bool {
        if lane >= NUM_LANES || !config.is_valid() {
            return false;
        }
        let state = &mut self.lanes[lane];
        let rearm = state.config.enabled != config.enabled
            || state.config.tone_mix != config.tone_mix
            || (config.enabled && config.tone_mix && state.config.tone_b != config.tone_b);
        let pending = state.reset_requested;
        if rearm || state.config.tone_b != config.tone_b {
            state.reset();
        }
        state.reset_requested = pending || rearm;
        state.config = config;
        true
    }
    pub fn config(&self, lane: usize) -> Option<Config> {
        self.lanes.get(lane).map(|s| s.config)
    }
    pub fn reset(&mut self) {
        for lane in &mut self.lanes {
            lane.reset();
            // Transport restart may leave the rack's A gate held. Re-arm it
            // with B so a freshly cleared full-tone B receives an attack.
            lane.reset_requested = lane.config.enabled;
        }
        self.epoch = None;
    }
    pub(crate) fn sync_epoch(&mut self, epoch: u64, active_cz: u8) {
        if self.epoch.is_some_and(|old| old != epoch) {
            for (index, lane) in self.lanes.iter_mut().enumerate() {
                if active_cz & (1 << index) == 0 {
                    lane.reset();
                } else {
                    // Spill/routing policy changes invalidate retired notes,
                    // but must not erase an unchanged sounding Tone B.
                    lane.retired = Layer::default();
                    lane.retired_active = false;
                }
            }
        }
        self.epoch = Some(epoch);
    }
    pub(crate) fn reset_lane(&mut self, lane: usize) {
        self.lanes[lane].reset();
    }
    pub(crate) fn take_reset(&mut self, lane: usize) -> bool {
        core::mem::take(&mut self.lanes[lane].reset_requested)
    }
    pub(crate) fn enabled(&self, lane: usize) -> bool {
        self.lanes[lane].config.enabled
    }
    /// Mirror the rack's one-tail retirement policy and freeze the old note's
    /// effective settings, pitch and step macros. The chorus belongs to the lane.
    pub(crate) fn retire(&mut self, lane: usize, keep: bool) {
        let state = &mut self.lanes[lane];
        state.retired_active = keep && state.config.enabled;
        if state.retired_active {
            state.retired.clone_from(&state.primary);
        }
        state.primary = Layer::default();
    }
    pub(crate) fn enter_cz(&mut self, lane: usize) {
        let state = &mut self.lanes[lane];
        state.primary = Layer::default();
        if !state.retired_active {
            state.chorus.reset();
        }
    }
    pub(crate) fn prepare_a(
        &mut self,
        lane: usize,
        config: Config,
        authored: Option<CzTonePatch>,
        params: &[f32; 8],
    ) -> Option<(CzTonePatch, bool)> {
        let primary = &mut self.lanes[lane].primary;
        primary.config = config;
        primary.params = *params;
        let effective = if config.enabled && config.tone_mix {
            authored
                .map(|tone| crate::cz5000::tracker_macro_tone(&tone, params, config.macro_depth))
        } else {
            None
        };
        let refresh = envelope_changed(primary.effective_a, effective);
        primary.effective_a = effective;
        effective.map(|tone| (tone, refresh))
    }
    pub(crate) fn retired_a(&self, lane: usize) -> Option<(CzTonePatch, bool)> {
        let state = &self.lanes[lane];
        state
            .retired_active
            .then_some(state.retired.effective_a)
            .flatten()
            .map(|tone| (tone, false))
    }
    pub(crate) fn mix_primary(
        &mut self,
        lane: usize,
        a: [f32; 2],
        hz: f32,
        gate: bool,
        trigger: Option<f32>,
        calibrated: bool,
        converter: dac::ConverterProfile,
    ) -> [f32; 2] {
        let primary = &mut self.lanes[lane].primary;
        primary.hz = hz;
        primary.calibrated = calibrated;
        primary.converter = converter;
        primary.mix(a, self.sample_rate, gate, trigger)
    }
    pub(crate) fn mix_retired(&mut self, lane: usize, a: [f32; 2]) -> [f32; 2] {
        let state = &mut self.lanes[lane];
        if state.retired_active {
            state.retired.mix(a, self.sample_rate, false, None)
        } else {
            a
        }
    }
    pub(crate) fn chorus(&mut self, lane: usize, input: [f32; 2], current_is_cz: bool) -> [f32; 2] {
        let state = &mut self.lanes[lane];
        let params = if current_is_cz {
            state.primary.config.chorus
        } else {
            state.retired.config.chorus
        };
        state.chorus.step_pair(input, &params, self.sample_rate).0
    }
}

fn envelope_changed(previous: Option<CzTonePatch>, next: Option<CzTonePatch>) -> bool {
    match (previous, next) {
        (Some(a), Some(b)) => a.line[0].env != b.line[0].env || a.line[1].env != b.line[1].env,
        (None, None) => false,
        _ => true,
    }
}
