// SPDX-License-Identifier: BSD-3-Clause
//! Feed-forward stereo subgroups and the two shared effects returns.
use crate::{drive, lane_dynamics::{LaneDynamics, LaneDynamicsProcessor}, MAX_SEND, NUM_LANES};

use leviathan_core::control::{ControlFrame, ControlTarget};
use leviathan_core::morph_compiled::MorphInput;
use crate::control::{BUS_PARAMETERS, resolve_scalar};

pub const GROUPS: usize = 4;
pub const IR: usize = GROUPS + 2;
pub const STRIPS: usize = IR + 1;
const IR_SEND: usize = 4 * GROUPS + 2 * (STRIPS - GROUPS);
const DEPTH: usize = IR_SEND + GROUPS;
const RING: usize = DEPTH + STRIPS;
const BLEND: usize = RING + STRIPS;
const _: () = assert!(BLEND + STRIPS == BUS_PARAMETERS.len() && BUS_PARAMETERS.len() <= 64);
pub type Frame = [f32; 2];
pub type Levels = [Frame; STRIPS];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Strip {
    pub level: f32,
    pub balance: f32,
    pub mute: bool,
    pub solo: bool,
    pub dynamics: LaneDynamics,
    pub drive: drive::Params,
    pub eq: crate::eq::EqSettings,
    pub insert_mix: f32,
    pub shape: crate::rhythmic_gain::Shape,
    pub resonators: crate::resonators::Bank,
}

impl Default for Strip {
    fn default() -> Self {
        Self { level: 1., balance: 0., mute: false, solo: false,
            dynamics: Default::default(), drive: Default::default(), shape: Default::default(),
            resonators: Default::default(), eq: Default::default(), insert_mix: 1. }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Settings {
    pub enabled: bool,
    /// Zero is direct. 1..=4 select a group.
    pub routes: [u8; NUM_LANES],
    /// Post-fader delay and Echo/BEND sends. Returns cannot send to themselves.
    pub sends: [[f32; 2]; GROUPS],
    pub strips: [Strip; STRIPS],
    pub ir_sends: [f32; GROUPS],
}

pub type Automation = [f32; BUS_PARAMETERS.len()];

pub fn parameter_index(parameter: u16) -> Option<usize> {
    let index = usize::from(parameter.wrapping_sub(BUS_PARAMETERS[0].id));
    (index < BUS_PARAMETERS.len()).then_some(index)
}

fn strip_offset(i: usize) -> usize {
    if i < GROUPS { i * 4 } else { GROUPS * 4 + (i - GROUPS) * 2 }
}

impl Settings {
    /// Flatten authored values once per mix edit, never on the sample path.
    pub fn automation(&self) -> Automation {
        let mut values = [0.; BUS_PARAMETERS.len()];
        for (i, strip) in self.strips.iter().enumerate() {
            let start = strip_offset(i);
            values[BLEND + i] = strip.insert_mix;
            values[RING + i] = strip.resonators.amount;
            values[DEPTH + i] = strip.shape.depth;
            values[start] = strip.level;
            values[start + 1] = strip.balance;
            if i < GROUPS {
                values[start + 2..start + 4].copy_from_slice(&self.sends[i]);
            }
        }
        values[IR_SEND..DEPTH].copy_from_slice(&self.ir_sends);
        values
    }

    pub fn valid(&self) -> bool {
        self.routes.iter().all(|&r| usize::from(r) <= GROUPS)
            && self.ir_sends.iter().all(|x| (0.0..=1.).contains(x))
            && self.sends.iter().flatten().all(|x| (0.0..=1.).contains(x))
            && self.strips.iter().all(|s| (0.0..=2.).contains(&s.level)
                && (-1.0..=1.).contains(&s.balance) && s.drive.is_valid() && s.shape.valid()
                && s.resonators.valid() && s.eq.is_valid() && (0.0..=1.).contains(&s.insert_mix)
                && s.dynamics.is_valid(NUM_LANES))
    }
}

// Keep the dry tap moving even at 100% wet so a score change has history.
#[derive(Default)]
struct Blend {
    dry: [Frame; 24],
    cursor: usize,
    latency: usize,
    mix: Option<f32>,
}

impl Blend {
    fn process(&mut self, input: Frame, wet: Frame, target: f32, latency: usize, rate: f32) -> Frame {
        if self.latency != latency {
            self.dry.fill([0.; 2]);
            self.cursor = 0;
            self.latency = latency;
        }
        let dry = if latency == 0 {
            input
        } else {
            let old = self.dry[self.cursor];
            self.dry[self.cursor] = input;
            self.cursor += 1;
            if self.cursor == latency { self.cursor = 0; }
            old
        };
        let mix = self.mix.get_or_insert(target);
        let step = 200. / rate;
        *mix += (target - *mix).clamp(-step, step);
        if *mix == 1. { return wet; }
        if *mix == 0. { return dry; }
        core::array::from_fn(|i| dry[i] + *mix * (wet[i] - dry[i]))
    }
}

#[derive(Default)]
struct Channel {
    dynamics: LaneDynamicsProcessor,
    drive: drive::Drive,
    eq: crate::eq::EqProcessor,
    blend: Blend,
    gain: Option<Frame>,
    resonators: crate::resonators::Processor,
}

pub(crate) struct Mixer {
    beat: Option<f64>,
    settings: Settings,
    base: Automation,
    effective: Automation,
    automated: bool,
    channels: [Channel; STRIPS],
    detectors: [Frame; NUM_LANES],
    group_solo: bool,
    return_solo: bool,
    pub peaks: Levels,
    pub outputs: Levels,
    pub direct: Frame,
    ir_input: Frame,
    ir_epoch: u64,
}

impl Default for Mixer {
    fn default() -> Self {
        let settings = Settings::default();
        let base = settings.automation();
        Self {
            settings, base, effective: base, automated: false, beat: None,
            channels: Default::default(), detectors: Default::default(),
            group_solo: false, return_solo: false, peaks: Default::default(),
            outputs: Default::default(), direct: [0.; 2], ir_input: [0.; 2], ir_epoch: 0,
        }
    }
}

impl Mixer {
    pub fn clock(&mut self, beat: f64, running: bool) {
        self.beat = running.then_some(beat);
    }

    pub fn set(&mut self, settings: Settings, rate: f32) {
        if !settings.valid() { return; }
        if self.settings.enabled != settings.enabled {
            self.reset();
        }
        self.settings = settings;
        self.base = settings.automation();
        self.effective = self.base;
        self.automated = false;
        self.group_solo = settings.strips[..GROUPS].iter().any(|s| s.solo);
        self.return_solo = settings.strips[GROUPS..].iter().any(|s| s.solo);
        for (channel, strip) in self.channels.iter_mut().zip(&settings.strips) {
            channel.eq.configure(strip.eq, rate);
            channel.dynamics.configure(strip.dynamics, rate);
            channel.resonators.configure(&strip.resonators, rate);
        }
    }

    /// Resolve only the addressed controls. Releasing a target restores the
    /// latest mixer setting without reconfiguring inserts or clearing FX tails.
    pub fn automate(&mut self, frame: &ControlFrame, has_controls: bool, morph: MorphInput<'_>) {
        if !self.enabled() { return; }
        if self.automated {
            self.effective = self.base;
            self.automated = false;
        }
        if !has_controls && morph.is_none() { return; }
        let mut mask = 0_u64;
        let mut mark = |target| {
            if let ControlTarget::Master { parameter } = target {
                if let Some(i) = parameter_index(parameter) {
                    mask |= 1 << i;
                }
            }
        };
        if has_controls {
            for value in &frame.values { mark(value.target); }
        }
        let (bank, m) = if let Some((bank, m)) = morph {
            bank.visit_targets(&mut mark);
            (Some(bank), m)
        } else {
            (None, 0.)
        };
        self.automated = mask != 0;
        while mask != 0 {
            let i = mask.trailing_zeros() as usize;
            mask &= mask - 1;
            let target = ControlTarget::Master { parameter: BUS_PARAMETERS[i].id };
            self.effective[i] = resolve_scalar(self.base[i], target, frame, bank, m);
        }
    }

    pub fn reset(&mut self) {
        self.beat = None;
        self.ir_epoch = self.ir_epoch.wrapping_add(1);
        self.effective = self.base;
        self.automated = false;
        for channel in &mut self.channels {
            channel.dynamics.reset();
            channel.resonators.reset();
            channel.blend = Default::default();
            channel.eq.clear();
            channel.gain = None;
            channel.drive = Default::default();
        }
        self.direct = [0.; 2];
        self.peaks = Default::default();
        self.outputs = Default::default();
    }

    pub fn enabled(&self) -> bool { self.settings.enabled }

    fn strip(&mut self, i: usize, frame: Frame, rate: f32) -> Frame {
        let channel = &mut self.channels[i];
        let s = &self.settings.strips[i];
        let d = &mut channel.dynamics;
        let x = d.high_pass.process(frame);
        let detector = d.sidechain_index.map_or(x, |lane| self.detectors[lane]);
        let x = d.compressor.process_with_detector(x, detector);
        let x = d.width.process(channel.drive.process(x, s.drive, rate));
        let x = channel.resonators.process(x, &s.resonators, self.effective[RING + i], rate);
        let wet = channel.eq.apply(x);
        let x = channel.blend.process(frame, wet, self.effective[BLEND + i], s.drive.latency(), rate);
        let solo = if i < GROUPS { self.group_solo } else { self.return_solo };
        let offset = strip_offset(i);
        let gain = if s.mute || (solo && !s.solo) { 0. } else { self.effective[offset] };
        // Shape before post-fader sends and the stem tap. Use the existing
        // gain slew for live edits, abrupt score changes and transport stops.
        let depth = self.effective[DEPTH + i];
        let gain = if depth == 0. { gain } else {
            gain * self.beat.map_or(1., |beat| s.shape.at_beat(beat, depth))
        };
        let balance = self.effective[offset + 1];
        let target = [gain * (1. - balance.max(0.)), gain * (1. + balance.min(0.))];
        let current = channel.gain.get_or_insert(target);
        let mut y = [0.; 2];
        for c in 0..2 {
            let step = 200. / rate;
            current[c] += (target[c] - current[c]).clamp(-step, step);
            y[c] = x[c] * current[c];
        }
        y
    }

    fn tap(&mut self, index: usize, frame: Frame) {
        self.outputs[index] = frame;
        for (peak, value) in self.peaks[index].iter_mut().zip(frame) {
            *peak = peak.max(value.abs());
        }
    }

    pub fn returns(&mut self, index: usize, frame: Frame, rate: f32) -> Frame {
        if !self.enabled() { return frame; }
        let y = self.strip(GROUPS + index, frame, rate);
        self.tap(GROUPS + index, y);
        y
    }

    /// Keep the original lane path intact when disabled. In bus mode, grouped
    /// lanes feed their group only, so their original sends cannot leak.
    pub fn route(&self, lane: usize) -> usize {
        if self.enabled() { usize::from(self.settings.routes[lane]) } else { 0 }
    }

    pub fn direct_audible(&self) -> bool {
        !self.enabled() || !self.group_solo
    }

    pub fn aux_audible(&self) -> bool {
        self.direct_audible() && (!self.enabled() || !self.return_solo)
    }

    pub fn clear_ir(&mut self) {
        self.channels[IR].dynamics.reset();
        self.channels[IR].resonators.reset();
        self.channels[IR].drive = Default::default();
        self.channels[IR].eq.clear();
        self.channels[IR].blend = Default::default();
        self.channels[IR].gain = None;
        self.outputs[IR] = [0.; 2];
        self.peaks[IR] = [0.; 2];
    }

    pub fn convolve(&mut self, host: &dyn crate::convolution::Host, rate: f32) -> Frame {
        let wet = host.process(self.ir_input, self.ir_epoch);
        self.returns(IR - GROUPS, wet, rate)
    }

    pub fn sum(&mut self, groups: [Frame; GROUPS], detectors: &[Frame; NUM_LANES],
        master_send: f32, rate: f32, dry: &mut Frame, delay: &mut Frame, fx: &mut Frame) {
        self.ir_input = [0.; 2];
        self.detectors = *detectors;
        self.direct = if self.return_solo { [0.; 2] } else { *dry };
        *dry = self.direct;
        for (i, input) in groups.into_iter().enumerate() {
            let y = self.strip(i, input, rate);
            let a = self.effective[4 * i + 2];
            let b = self.effective[4 * i + 3];
            let out = if self.return_solo { [0.; 2] } else { y };
            self.tap(i, out);
            for c in 0..2 {
                self.ir_input[c] += y[c] * self.effective[IR_SEND + i];
                dry[c] += out[c];
                delay[c] += y[c] * (master_send + a * (MAX_SEND - master_send));
                fx[c] += y[c] * b * 0.5;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(m: &mut Mixer) -> [Frame; 3] {
        let mut dry = [0.125; 2];
        let mut a = [0.; 2];
        let mut b = [0.; 2];
        m.sum([[0.25, -0.5], [0.5; 2], [0.; 2], [0.; 2]],
            &[[0.; 2]; NUM_LANES], 0., 48000., &mut dry, &mut a, &mut b);
        [dry, a, b]
    }

    #[test]
    fn post_fader_sends_and_solo_do_not_duplicate_dry() {
        let mut mix = Mixer::default();
        let mut s = Settings { enabled: true, ..Default::default() };
        s.routes[0] = 1;
        s.strips[0].level = 0.5;
        s.strips[0].solo = true;
        s.sends[0] = [1., 0.5];
        mix.set(s, 48000.);
        assert_eq!(mix.route(0), 1);
        assert!(!mix.direct_audible());
        let [_, delay, fx] = frame(&mut mix);
        assert_eq!(mix.outputs[0], [0.125, -0.25]);
        assert_eq!(mix.outputs[1], [0.; 2]);
        assert_eq!(delay, [0.125 * MAX_SEND, -0.25 * MAX_SEND]);
        assert_eq!(fx, [0.03125, -0.0625]);
        s.strips[0].mute = true;
        mix.set(s, 48000.);
        for _ in 0..250 { frame(&mut mix); }
        assert_eq!(frame(&mut mix)[1..], [[0.; 2]; 2]);
    }

    #[test]
    fn wet_solo_keeps_excitation_and_isolates_return() {
        let mut m = Mixer::default();
        let mut s = Settings { enabled: true, ..Default::default() };
        s.strips[5].solo = true;
        s.strips[5].balance = -1.;
        s.sends[1][1] = 1.;
        m.set(s, 48000.);
        let [dry, _, send] = frame(&mut m);
        assert_eq!(dry, [0.; 2]);
        assert_eq!(send, [0.25; 2]);
        assert_eq!(m.returns(0, send, 48000.), [0.; 2]);
        assert_eq!(m.returns(1, send, 48000.), [0.25, 0.]);
        assert_eq!(m.peaks[5], [0.25, 0.]);
        m.reset();
        assert_eq!(m.outputs, [[0.; 2]; STRIPS]);
        assert_eq!(m.peaks, [[0.; 2]; STRIPS]);
    }

    #[test]
    fn bad_routes_and_nonfinite_levels_are_rejected_atomically() {
        let mut m = Mixer::default();
        let mut s = Settings { enabled: true, ..Default::default() };
        s.routes[1] = 5;
        m.set(s, 48000.);
        assert!(!m.enabled());
        s.routes[1] = 4;
        s.strips[0].level = f32::NAN;
        m.set(s, 48000.);
        assert!(!m.enabled());
    }

    #[test]
    fn bus_ids_are_contiguous_and_match_strip_bases() {
        let settings = Settings::default();
        for (index, descriptor) in BUS_PARAMETERS.iter().enumerate() {
            assert_eq!(parameter_index(descriptor.id), Some(index));
            assert_eq!(crate::control::parameter_descriptor(descriptor.id).unwrap().key, descriptor.key);
            assert_eq!(settings.automation()[index], descriptor.default);
        }
        assert_eq!(parameter_index(0x89f), None);
        assert_eq!(parameter_index(0x8cf), None);
    }

    fn set_value(parameter: u16, value: f32) -> leviathan_core::control::ControlValue {
        leviathan_core::control::ControlValue {
            target: ControlTarget::Master { parameter }, base_mix: 0., offset: value, ..Default::default()
        }
    }

    #[test]
    fn control_frame_drives_post_fader_sends_and_both_wet_taps() {
        let mut m = Mixer::default();
        let s = Settings { enabled: true, ..Default::default() };
        m.set(s, 48000.);
        let mut f = ControlFrame::default();
        for (i, x) in [0.5, -0.5, 1.2, 0.25].into_iter().enumerate() {
            f.values[i] = set_value(0x8a0 + i as u16, x);
        }
        f.values[4] = set_value(0x8b0, 0.5);
        f.values[5] = set_value(0x8b1, 1.);
        f.values[6] = set_value(0x8b2, 0.25);
        f.values[7] = set_value(0x8b3, -2.);
        m.automate(&f, true, None);
        let [_, delay, fx] = frame(&mut m);
        assert_eq!(m.outputs[0], [0.125, -0.125]);
        assert_eq!(delay, [0.125 * MAX_SEND, -0.125 * MAX_SEND]);
        assert_eq!(fx, [0.015625, -0.015625]);
        assert_eq!(m.returns(0, [1.; 2], 48000.), [0., 0.5]);
        assert_eq!(m.returns(1, [1.; 2], 48000.), [0.25, 0.]);
        assert_eq!(m.settings, s);
        m.automate(&ControlFrame::default(), false, None);
        for _ in 0..250 { frame(&mut m); }
        assert_eq!(m.outputs[0], [0.25, -0.5]);
        assert_eq!(frame(&mut m)[1], [0.; 2]);
    }

    #[test]
    fn exchange_faders_morph_and_release_to_edited_base() {
        use leviathan_core::{morph::{MorphBank, MorphEntry}, morph_compiled::CompiledMorph};
        let mut m = Mixer::default();
        let mut s = Settings { enabled: true, ..Default::default() };
        s.strips[2].level = 0.38;
        m.set(s, 48000.);
        let mut f = ControlFrame::default();
        f.values[0] = set_value(0x8a8, 0.95 * 0.5);
        f.values[0].base_mix = 0.5;
        f.values[1] = set_value(0x8ac, 1.56);
        m.automate(&f, true, None);
        assert!((m.effective[8] - 0.665).abs() < 1e-6);
        assert_eq!(m.effective[12], 1.56);
        let mut bank = MorphBank { active_a: 0, active_b: 1, ..Default::default() };
        bank.snapshots[1].entries[0] = MorphEntry { target: f.values[0].target, value: 1., depth: 1. };
        let compiled = CompiledMorph::new(&bank);
        m.automate(&f, true, Some((&compiled, 0.5)));
        assert!((m.effective[8] - 0.8325).abs() < 1e-6);
        s.strips[2].level = 0.76;
        m.set(s, 48000.);
        f.values[0] = Default::default();
        m.automate(&f, true, None);
        assert_eq!(m.effective[8], 0.76);
        assert_eq!(m.effective[12], 1.56);
        m.reset();
        assert_eq!(m.effective, s.automation());
        s.enabled = false;
        m.set(s, 48000.);
        m.automate(&f, true, None);
        assert_eq!(m.effective, s.automation());
    }

    #[test]
    fn convolution_solo_hears_automated_post_fader_send_and_taps_only_wet() {
        struct Identity;
        impl crate::convolution::Host for Identity {
            fn process(&self, x: Frame, _: u64) -> Frame { x }
        }
        let mut m = Mixer::default();
        let mut s = Settings { enabled: true, ..Default::default() };
        s.strips[IR].solo = true;
        s.strips[0].level = 0.5;
        s.ir_sends[0] = 1.;
        m.set(s, 48000.);
        let mut f = ControlFrame::default();
        f.values[0] = set_value(0x8b6, 0.25);
        f.values[1] = set_value(0x8b4, 0.5);
        f.values[2] = set_value(0x8b5, -0.5);
        m.automate(&f, true, None);
        assert_eq!(frame(&mut m)[0], [0.; 2]);
        assert_eq!(m.convolve(&Identity, 48000.), [0.015625, -0.015625]);
        assert_eq!(m.outputs[IR], [0.015625, -0.015625]);
        m.clear_ir();
        assert_eq!(m.outputs[IR], [0.; 2]);
        s.ir_sends[1] = f32::NAN;
        assert!(!s.valid());
    }

    #[test]
    fn rhythmic_group_gain_reaches_sends_and_stems_and_releases_on_stop() {
        let mut m = Mixer::default();
        let mut s = Settings { enabled: true, ..Default::default() };
        s.strips[0].shape = crate::rhythmic_gain::Shape::EXCHANGE;
        s.sends[0] = [1., 1.];
        s.ir_sends[0] = 0.25;
        m.set(s, 48000.);
        m.clock(128., true);
        let [dry, delay, fx] = frame(&mut m);
        let y = m.outputs[0];
        assert!((y[0] - 0.25 * 0.075).abs() < 1e-6);
        assert_eq!(y[1], -2. * y[0]);
        assert_eq!(dry[0], (0.125 + y[0]) + 0.5);
        assert_eq!(delay, y.map(|v| v * MAX_SEND));
        assert_eq!(fx, y.map(|v| v * 0.5));
        assert_eq!(m.ir_input, y.map(|v| v * 0.25));
        assert_eq!(m.direct, [0.125; 2]);
        m.clock(0., false);
        for _ in 0..250 { frame(&mut m); }
        assert_eq!(m.outputs[0], [0.25, -0.5]);
        assert_eq!(m.settings, s);
    }

    #[test]
    fn highest_depth_id_is_independent_of_group_zero_and_clears_on_return() {
        let mut m = Mixer::default();
        let mut s = Settings { enabled: true, ..Default::default() };
        s.strips[IR].shape.depth = 0.25;
        m.set(s, 48000.);
        let mut f = ControlFrame::default();
        f.values[0] = set_value(0x8c0, 1.);
        f.values[1] = set_value(0x8a0, 0.5);
        m.clock(12., true);
        m.automate(&f, true, None);
        frame(&mut m);
        assert_eq!(m.outputs[0], [0.125, -0.25]);
        assert_eq!(m.returns(2, [1.; 2], 48000.), [0.; 2]);
        m.automate(&ControlFrame::default(), false, None);
        for _ in 0..250 { m.returns(2, [1.; 2], 48000.); }
        assert_eq!(m.outputs[IR], [0.75; 2]);
        s.strips[IR].shape.hold = 0.7;
        assert!(!s.valid());
        m.set(s, 48000.);
        assert!(m.settings.valid());
    }

    #[test]
    fn ring_automation_feeds_post_fader_stem_and_send_and_resets() {
        let mut m = Mixer::default();
        let mut s = Settings { enabled: true, ..Default::default() };
        s.ir_sends[0] = 1.;
        m.set(s, 48000.);
        let mut f = ControlFrame::default();
        f.values[0] = set_value(0x8c1, 1.);
        f.values[1] = set_value(0x8c7, 3.);
        m.automate(&f, true, None);
        assert_eq!(m.effective[RING + IR], 2.);
        frame(&mut m);
        assert_ne!(m.outputs[0], [0.25, -0.5]);
        assert_eq!(m.ir_input, m.outputs[0]);
        assert_eq!(m.outputs[1], [0.5, 0.5]);
        m.reset();
        frame(&mut m);
        assert_eq!(m.outputs[0], [0.25, -0.5]);
    }

    #[test]
    fn strip_eq_and_parallel_blend_reach_stems_and_sends() {
        let mut s = Settings { enabled: true, ..Default::default() };
        s.sends[0] = [1., 0.5];
        s.ir_sends[0] = 1.;
        let mut eq = crate::eq::EqSettings { enabled: true, ..Default::default() };
        eq.bands[2].hz = 522.;
        eq.bands[2].gain_db = -6.;
        eq.bands[2].q = 8.;
        s.strips[0].eq = eq;
        for mix in [0., 0.35, 1.] {
            s.strips[0].insert_mix = mix;
            let mut m = Mixer::default();
            m.set(s, 48000.);
            let mut reference = crate::eq::EqProcessor::default();
            let dry = [0.25, -0.5];
            for n in 0..500 {
                if n == 20 { m.set(s, 48000.); }
                let wet = reference.process(dry, eq, 48000.);
                let expected = if mix == 1. { wet } else {
                    core::array::from_fn(|i| dry[i] + mix * (wet[i] - dry[i]))
                };
                let [_, delay, echo] = frame(&mut m);
                assert_eq!(m.outputs[0], expected);
                assert_eq!(m.ir_input, expected);
                assert_eq!(delay, expected.map(|v| v * MAX_SEND));
                assert_eq!(echo, expected.map(|v| v * 0.25));
                assert_eq!(m.outputs[1], [0.5; 2]);
            }
            m.reset();
            assert_eq!(m.strip(0, [0.; 2], 48000.), [0.; 2]);
            assert_eq!(m.strip(0, dry, 48000.) == dry, mix == 0.);
        }
    }

    #[test]
    fn parallel_dry_tracks_drive_latency_and_ir_clear() {
        use drive::Oversampling::*;
        for (oversampling, mode, latency) in [
            (X1, drive::Mode::Tape, 0), (X2, drive::Mode::Tape, 16),
            (X4, drive::Mode::Tube, 24), (X4, drive::Mode::Crush, 0),
        ] {
            let mut m = Mixer::default();
            let mut s = Settings { enabled: true, ..Default::default() };
            let strip = &mut s.strips[IR];
            strip.drive = drive::Params { mix: 1., mode, oversampling, ..Default::default() };
            strip.insert_mix = 0.;
            m.set(s, 48000.);
            for n in 0..48 {
                let impulse = [0.5, -0.25];
                let x = if n == 0 { impulse } else { [0.; 2] };
                assert_eq!(m.strip(IR, x, 48000.), if n == latency { impulse } else { [0.; 2] });
            }
            m.strip(IR, [1.; 2], 48000.);
            m.clear_ir();
            for _ in 0..32 { assert_eq!(m.strip(IR, [0.; 2], 48000.), [0.; 2]); }
        }
    }

    #[test]
    fn insert_mix_automation_slews_and_rejects_invalid_base() {
        let mut m = Mixer::default();
        let mut s = Settings { enabled: true, ..Default::default() };
        s.strips[0].eq.bands[2].q = f32::NAN;
        assert!(!s.valid());
        s.strips[0].eq = Default::default();
        s.strips[0].insert_mix = 1.01;
        assert!(!s.valid());
        s.strips[0].insert_mix = 1.;
        m.set(s, 48000.);
        frame(&mut m);
        let mut f = ControlFrame::default();
        f.values[0] = set_value(0x8c8, 0.);
        m.automate(&f, true, None);
        for _ in 0..120 { frame(&mut m); }
        assert!((m.channels[0].blend.mix.unwrap() - 0.5).abs() < 1e-5);
        assert_eq!(m.channels[1].blend.mix, Some(1.));
        m.automate(&ControlFrame::default(), false, None);
        for _ in 0..125 { frame(&mut m); }
        assert_eq!(m.channels[0].blend.mix, Some(1.));
    }
}
