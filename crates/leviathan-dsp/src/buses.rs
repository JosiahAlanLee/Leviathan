// SPDX-License-Identifier: BSD-3-Clause
//! Feed-forward stereo subgroups and the two shared effects returns.
use crate::{drive, lane_dynamics::{LaneDynamics, LaneDynamicsProcessor}, MAX_SEND, NUM_LANES};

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

impl Settings {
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
        self.group_solo = settings.strips[..GROUPS].iter().any(|s| s.solo);
        self.return_solo = settings.strips[GROUPS..].iter().any(|s| s.solo);
        for (channel, strip) in self.channels.iter_mut().zip(&settings.strips) {
            channel.dynamics.configure(strip.dynamics, rate);
        }
    }

    pub fn reset(&mut self) {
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
        let gain = if s.mute || (solo && !s.solo) { 0. } else { s.level };
        let target = [gain * (1. - s.balance.max(0.)), gain * (1. + s.balance.min(0.))];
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
            let [a, b] = self.settings.sends[i];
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
}
