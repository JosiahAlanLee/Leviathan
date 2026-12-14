// SPDX-License-Identifier: BSD-3-Clause
//! Feed-forward stereo subgroups and the two shared effects returns.
use crate::{drive, lane_dynamics::{LaneDynamics, LaneDynamicsProcessor}, MAX_SEND, NUM_LANES};

use leviathan_core::control::{ControlFrame, ControlTarget};
use leviathan_core::morph_compiled::MorphInput;
use crate::control::{BUS_PARAMETERS, resolve_scalar};

pub const GROUPS: usize = 4;
pub const STRIPS: usize = GROUPS + 2;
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
}

impl Default for Strip {
    fn default() -> Self {
        Self { level: 1., balance: 0., mute: false, solo: false,
            dynamics: Default::default(), drive: Default::default() }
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
            values[start] = strip.level;
            values[start + 1] = strip.balance;
            if i < GROUPS {
                values[start + 2..start + 4].copy_from_slice(&self.sends[i]);
            }
        }
        values
    }

    pub fn valid(&self) -> bool {
        self.routes.iter().all(|&r| usize::from(r) <= GROUPS)
            && self.sends.iter().flatten().all(|x| (0.0..=1.).contains(x))
            && self.strips.iter().all(|s| (0.0..=2.).contains(&s.level)
                && (-1.0..=1.).contains(&s.balance) && s.drive.is_valid()
                && s.dynamics.is_valid(NUM_LANES))
    }
}

#[derive(Default)]
struct Channel {
    dynamics: LaneDynamicsProcessor,
    drive: drive::Drive,
    gain: Option<Frame>,
}

#[derive(Default)]
pub(crate) struct Mixer {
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
}

impl Mixer {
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
            channel.dynamics.configure(strip.dynamics, rate);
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
        let mut mask = 0_u32;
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
        self.effective = self.base;
        self.automated = false;
        for channel in &mut self.channels {
            channel.dynamics.reset();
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
        let solo = if i < GROUPS { self.group_solo } else { self.return_solo };
        let offset = strip_offset(i);
        let gain = if s.mute || (solo && !s.solo) { 0. } else { self.effective[offset] };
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

    pub fn sum(&mut self, groups: [Frame; GROUPS], detectors: &[Frame; NUM_LANES],
        master_send: f32, rate: f32, dry: &mut Frame, delay: &mut Frame, fx: &mut Frame) {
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
        assert_eq!(parameter_index(0x8b4), None);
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
}

#[cfg(test)]
mod focused_tests {
    use super::*;

    #[test]
    fn reset_restores_zeroed_direct_and_levels() {
        let mut m = Mixer::default();
        m.reset();
        assert_eq!(m.direct, [0.0; 2]);
        for frame in m.peaks.iter() {
            assert_eq!(frame, &[0.0; 2]);
        }
        for frame in m.outputs.iter() {
            assert_eq!(frame, &[0.0; 2]);
        }
    }

    #[test]
    fn returns_output_is_finite_for_zero_and_nonzero_frames() {
        let mut m = Mixer::default();
        let y0 = m.returns(0, [0.0; 2], 48000.0);
        let y1 = m.returns(0, [0.5, -0.5], 48000.0);
        let y2 = m.returns(1, [1.0, -1.0], 48000.0);
        for y in [y0, y1, y2] {
            assert!(y[0].is_finite() && y[1].is_finite());
        }
    }

    #[test]
    fn route_is_deterministic_across_lanes() {
        let m = Mixer::default();
        for lane in 0..NUM_LANES {
            assert_eq!(m.route(lane), m.route(lane));
        }
    }

    #[test]
    fn returns_are_deterministic_across_instances() {
        let mut a = Mixer::default();
        let mut b = Mixer::default();
        let frame = [0.25_f32, -0.75];
        for _ in 0..64 {
            let ya = a.returns(0, frame, 48000.0);
            let yb = b.returns(0, frame, 48000.0);
            assert_eq!(ya, yb);
        }
    }
}
