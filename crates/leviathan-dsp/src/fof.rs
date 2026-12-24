// SPDX-License-Identifier: BSD-3-Clause
//! Membrane-driven FOF. Each pitch period the displacement of a struck
//! circular membrane excites three parallel, damped sinusoidal grains.
use crate::bessel_membrane::{
    bessel_j, exp_neg_small, sin_cos_turns, valid_sample_rate, BESSEL_MODES,
};
use core::f32::consts::PI;

pub const LOW: [f32; 8] = [100., 350., 900., 0., 0., 0., 25., 0.04];
pub const HIGH: [f32; 8] = [1400., 3500., 6000., 1., 1., 1., 450., 3.];
pub const BASE: [f32; 8] = [690., 1150., 2650., 0.85, 0.55, 0.32, 95., 0.65];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Params {
    /// Three centers in Hz, three linear gains, bandwidth in Hz and T60 in seconds.
    pub values: [f32; 8],
    pub radius: f32,
    /// One-based pre-fader source, zero for the internal exciter.
    pub source: u8,
    pub blend: f32,
    pub gain: f32,
    pub match_input: bool,
    pub morph: bool,
    pub long: bool,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            values: BASE,
            radius: 0.38,
            source: 0,
            blend: 1.,
            gain: 1.,
            match_input: false,
            morph: false,
            long: false,
        }
    }
}

impl Params {
    pub fn sanitized(mut self) -> Self {
        for (i, x) in self.values.iter_mut().enumerate() {
            *x = if x.is_finite() {
                x.clamp(LOW[i], HIGH[i])
            } else {
                BASE[i]
            };
        }
        self.source = self.source.min(leviathan_core::NUM_LANES as u8);
        self.blend = if self.blend.is_finite() {
            self.blend.clamp(0., 1.)
        } else {
            1.
        };
        self.gain = if self.gain.is_finite() {
            self.gain.clamp(0., 64.)
        } else {
            1.
        };
        self.radius = if self.radius.is_finite() {
            self.radius.clamp(0., 0.95)
        } else {
            0.38
        };
        self
    }

    /// Display the same values the voice will use, before the Nyquist guard.
    pub fn mapped(&self, knobs: &[f32; 8], depth: f32) -> [f32; 8] {
        self.effective(
            knobs,
            &crate::MachineKind::ElectroPerc.spec().default_params(),
            depth,
        )
    }

    // Existing PERC patches have asymmetric knob defaults. Center each
    // mapping there so the saved model is heard unchanged at neutral.
    fn effective(&self, knobs: &[f32; 8], neutral: &[f32; 8], depth: f32) -> [f32; 8] {
        let mut values = self.values;
        if self.morph {
            let pos = 2. * knobs[6].clamp(0., 1.);
            let row = (pos as usize).min(1);
            let vowels = [
                [690., 1150., 2650.],
                [285., 2300., 3050.],
                [325., 790., 2350.],
            ];
            for i in 0..3 {
                let left = vowels[row][i];
                let center = left + (pos - row as f32) * (vowels[row + 1][i] - left);
                values[i] += depth * (center - values[i]);
            }
        }
        let mut result = core::array::from_fn(|i| {
            let base = values[i];
            let x = knobs[i].clamp(0., 1.);
            let n = neutral[i];
            let delta = if x < n {
                (x - n) * (base - LOW[i]) / n
            } else {
                (x - n) * (HIGH[i] - base) / (1. - n)
            };
            base + depth * delta
        });
        if self.morph {
            result[6] = self.values[6];
        }
        if self.long {
            result[6] *= 0.4;
        }
        result
    }
}

// Embed the exponential envelope in the complex step. Normalize the
// rotation at setup so polynomial error cannot build up in a long tail.
#[derive(Clone, Copy, Debug, Default)]
struct Rotor {
    s: f32,
    c: f32,
    ds: f32,
    dc: f32,
}
impl Rotor {
    fn new(hz: f32, sr: f32, loss: f32, amp: f32) -> Self {
        let (s, c) = sin_cos_turns(hz / sr);
        let k = exp_neg_small(loss / sr) * (1.5 - 0.5 * (s * s + c * c));
        Self {
            s: 0.,
            c: amp,
            ds: s * k,
            dc: c * k,
        }
    }
    fn advance(&mut self) {
        let s = self.s * self.dc + self.c * self.ds;
        self.c = self.c * self.dc - self.s * self.ds;
        self.s = s;
        if self.s.abs() + self.c.abs() < 1e-18 {
            self.s = 0.;
            self.c = 0.;
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Packet {
    bands: [Rotor; 3],
    age: u32,
    end: u32,
    edge: u32,
}

impl Packet {
    fn start(&mut self, p: [f32; 8], sr: f32, period: f32, drive: f32) {
        // Finish before this slot is needed again at steady pitch.
        self.end = ((7.0 * sr / (PI * p[6])).min(3.9 * period) as u32).max(4);
        self.edge = ((sr * 0.00065) as u32).max(1).min(self.end / 3);
        self.age = 0;
        for (i, band) in self.bands.iter_mut().enumerate() {
            *band = Rotor::new(p[i].min(0.45 * sr), sr, PI * p[6], drive * p[3 + i]);
        }
    }
    fn tick(&mut self) -> f32 {
        if self.age >= self.end {
            return 0.;
        }
        let dist = self.age.min(self.end - 1 - self.age);
        let window = if dist < self.edge {
            0.5 - 0.5 * sin_cos_turns(0.5 * dist as f32 / self.edge as f32).1
        } else {
            1.
        };
        self.age += 1;
        let mut sum = 0.;
        for band in &mut self.bands {
            sum += band.s;
            band.advance();
        }
        window * sum
    }
}

// The extended bank shares its three complex steps. Moving the formants
// retunes sounding grains without resetting their phases. Classic packets
// retain their original tuning and lifetime for earlier projects.
#[derive(Clone, Copy, Debug, Default)]
struct Grain {
    bands: [[f32; 2]; 3],
    age: u16,
    end: u16,
    force: f32,
}

#[derive(Clone, Debug, Default)]
struct Extended {
    grains: [Grain; 8],
    // Damped sine, cosine, and input level.
    steps: [[f32; 3]; 3],
    position: f32,
    countdown: u8,
    initialized: bool,
    mean_abs: f32,
}

impl Extended {
    fn level(&mut self, input: f32, sr: f32, enabled: bool) -> f32 {
        // Measure before manual gain. Only trim hot sources, never lift
        // tails or silence. Bound gain recovery and preserve signed input.
        let magnitude = input.abs();
        let seconds = if magnitude > self.mean_abs {
            0.008
        } else {
            0.25
        };
        self.mean_abs += (magnitude - self.mean_abs) / (sr * seconds);
        if self.mean_abs < 1e-20 {
            self.mean_abs = 0.;
        }
        if enabled {
            input * (0.012 / self.mean_abs.max(0.012))
        } else {
            input
        }
    }

    fn update(&mut self, sr: f32, base: Params, knobs: &[f32; 8], neutral: &[f32; 8], depth: f32) {
        if self.countdown > 0 {
            self.countdown -= 1;
            return;
        }
        self.countdown = 15;
        let target = knobs[6].clamp(0., 1.);
        if !self.initialized {
            self.position = target;
            self.initialized = true;
        }
        self.position += (target - self.position) * (1. - exp_neg_small(16. / (sr * 0.026)));
        let mut smooth = *knobs;
        if base.morph {
            smooth[6] = self.position;
        }
        let p = base.effective(&smooth, neutral, depth);
        for (i, step) in self.steps.iter_mut().enumerate() {
            let r = Rotor::new(p[i].min(sr * 0.45), sr, PI * p[6], 1.);
            *step = [r.ds, r.dc, p[3 + i]];
        }
    }

    fn pulse(&mut self, sr: f32, period: f32, drive: f32, base: Params) {
        let Some(slot) = self.grains.iter_mut().find(|g| g.age >= g.end) else {
            return;
        };
        let mix = if base.source == 0 { 0. } else { base.blend };
        let loss = 1. - (self.steps[0][0] * self.steps[0][0] + self.steps[0][1] * self.steps[0][1]);
        let duration = (13.9 / loss.max(0.000001)).min(period * if base.long { 7.9 } else { 3.9 });
        slot.age = 0;
        slot.end = duration.clamp(4., u16::MAX as f32) as u16;
        slot.force = drive * mix * base.gain * (48000. / sr) * 0.06;
        for (band, step) in slot.bands.iter_mut().zip(self.steps) {
            *band = [0., drive * (1. - mix) * step[2]];
        }
    }

    fn tick(&mut self, sr: f32, input: f32) -> f32 {
        let mut out = 0.;
        for g in &mut self.grains {
            if g.age >= g.end {
                continue;
            }
            let edge = ((sr * 0.00065) as u16).max(1).min(g.end / 3);
            let distance = g.age.min(g.end - 1 - g.age);
            let window = if distance < edge {
                0.5 - 0.5 * sin_cos_turns(0.5 * distance as f32 / edge as f32).1
            } else {
                1.
            };
            let mut sum = 0.;
            for (band, [ds, dc, level]) in g.bands.iter_mut().zip(self.steps) {
                let [s, c] = *band;
                sum += s;
                // Inject the signed audio waveform, not an envelope follower.
                *band = [s * dc + c * ds, c * dc - s * ds + input * g.force * level];
            }
            out += window * sum;
            g.age += 1;
        }
        out
    }
}

#[derive(Clone, Debug)]
enum Bank {
    Classic([Packet; 4]),
    Extended(Extended),
}
impl Default for Bank {
    fn default() -> Self {
        Self::Classic([Packet::default(); 4])
    }
}
#[derive(Clone, Debug, Default)]
pub(crate) struct Voice {
    modes: [Rotor; 4],
    bank: Bank,
    input: f32,
    phase: f32,
    pitch: f32,
    remaining: u32,
    peak: f32,
}

// Keep the existing inline PERC storage budget on every lane.
const _: () = assert!(
    core::mem::size_of::<Voice>()
        <= core::mem::size_of::<crate::scanned::ScannedVoice>()
);

impl Voice {
    pub(crate) fn feed(&mut self, frame: [f32; 2]) {
        let mono = 0.5 * (frame[0] + frame[1]);
        self.input = if mono.is_finite() {
            mono.clamp(-4., 4.)
        } else {
            0.
        };
    }

    pub(crate) fn step(
        &mut self,
        hz: f32,
        rate: f32,
        trigger: Option<f32>,
        base: Params,
        knobs: &[f32; 8],
        neutral: &[f32; 8],
        depth: f32,
    ) -> f32 {
        let sr = valid_sample_rate(rate);
        if let Some(velocity) = trigger {
            let p = base.effective(knobs, neutral, depth);
            self.pitch = hz.clamp(20., 0.125 * sr);
            self.phase = 1.;
            self.peak = 0.;
            self.remaining = (sr * p[7] * 1.5) as u32;
            for (i, mode) in self.modes.iter_mut().enumerate() {
                let m = BESSEL_MODES[i];
                let weight = bessel_j(m.m, m.root * base.radius) * m.norm;
                *mode = Rotor::new(
                    self.pitch * m.vacuum_ratio,
                    sr,
                    6.907755 * (1. + 0.38 * i as f32) / p[7],
                    velocity.clamp(0., 1.5) * weight,
                );
            }
        }
        let extended = base.long || base.morph || base.source != 0;
        if extended != matches!(self.bank, Bank::Extended(_)) {
            self.bank = if extended {
                Bank::Extended(Extended::default())
            } else {
                Bank::default()
            };
        }
        if self.remaining > 0 {
            if let Bank::Extended(b) = &mut self.bank {
                b.update(sr, base, knobs, neutral, depth);
            }
            self.remaining -= 1;
            let mut displacement = 0.;
            for mode in &mut self.modes {
                displacement += mode.c;
                mode.advance();
            }
            self.peak = self.peak.max(displacement.abs());
            if self.phase >= 1. {
                self.phase -= 1.;
                // Preserve active tails across retriggers. Under overload
                // drop a new pulse instead of cutting a sounding grain.
                match &mut self.bank {
                    Bank::Classic(packets) => {
                        if let Some(slot) = packets.iter_mut().find(|g| g.age >= g.end) {
                            slot.start(
                                base.effective(knobs, neutral, depth),
                                sr,
                                sr / self.pitch,
                                self.peak * 0.22,
                            );
                        }
                    }
                    Bank::Extended(b) => b.pulse(sr, sr / self.pitch, self.peak * 0.22, base),
                }
                self.peak = 0.;
            }
            self.phase += self.pitch / sr;
        }
        let y: f32 = match &mut self.bank {
            Bank::Classic(packets) => packets.iter_mut().map(Packet::tick).sum(),
            Bank::Extended(b) => {
                let input = b.level(self.input, sr, base.match_input);
                b.tick(sr, input)
            }
        };
        y / (1. + y.abs())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exciter_trim_preserves_sign_and_never_lifts_tails() {
        let mut bank = Extended::default();
        assert_eq!(bank.level(-0.003, 48000., true), -0.003);
        for _ in 0..4800 {
            bank.level(0.15, 48000., true);
        }
        assert!((bank.level(-0.15, 48000., true) + 0.012).abs() < 0.0001);
        assert_eq!(bank.level(-0.15, 48000., false), -0.15);
        assert!(bank.level(0.002, 48000., true) < 0.002);
        assert_eq!(bank.level(0., 48000., true), 0.);
    }

    use crate::MachineKind;

    #[test]
    fn long_external_grains_preserve_polarity_and_glide() {
        let mut params = Params {
            source: 8,
            long: true,
            morph: true,
            ..Default::default()
        };
        params.values[6] = 25.;
        let neutral = MachineKind::ElectroPerc.spec().default_params();
        let mut k = neutral;
        for (pos, f1) in [(0., 690.), (0.5, 285.), (1., 325.)] {
            k[6] = pos;
            assert_eq!(params.mapped(&k, 1.)[0], f1);
        }
        let mut voices = [Voice::default(), Voice::default(), Voice::default()];
        let mut peak = 0_f32;
        for i in 0..1600 {
            k[6] = if i < 1500 { 0. } else { 1. };
            let mut out = [0.; 3];
            for (j, v) in voices.iter_mut().enumerate() {
                v.feed([if i == 24 { [1., -1., 0.][j] } else { 0. }; 2]);
                out[j] = v.step(
                    220.,
                    48000.,
                    (i == 0).then_some(1.),
                    params,
                    &k,
                    &neutral,
                    1.,
                );
            }
            assert_eq!(out[0], -out[1]);
            assert_eq!(out[2], 0.);
            peak = peak.max(out[0].abs());
        }
        assert!(peak > 0.0001);
        let Bank::Extended(b) = &voices[0].bank else {
            panic!()
        };
        assert!(b.position > 0. && b.position < 0.2);
        assert_eq!(b.grains.iter().filter(|g| g.age < g.end).count(), 8);
    }

    #[test]
    fn every_lock_moves_only_its_own_parameter() {
        let neutral = MachineKind::ElectroPerc.spec().default_params();
        let p = Params::default();
        assert_eq!(p.effective(&neutral, &neutral, 1.), BASE);
        for slot in 0..8 {
            for (value, limit) in [(0., LOW), (1., HIGH)] {
                let mut locked = neutral;
                locked[slot] = value;
                let mut expected = BASE;
                expected[slot] = limit[slot];
                let result = p.effective(&locked, &neutral, 1.);
                for i in 0..8 {
                    assert!((result[i] - expected[i]).abs() < 0.001);
                }
                assert_eq!(p.effective(&locked, &neutral, 0.), BASE);
            }
        }
    }

    #[test]
    fn carrier_centers_and_taper_survive_rate_changes() {
        for rate in [44100., 48000., 96000.] {
            for slot in 0..3 {
                let mut p = BASE;
                p[3..6].fill(0.);
                p[slot + 3] = 1.;
                let mut packet = Packet::default();
                packet.start(p, rate, rate / 100., 1.);
                let mut last = packet.tick();
                assert_eq!(last, 0.);
                let mut crossings = 0;
                for _ in 1..packet.end {
                    let sample = packet.tick();
                    assert!(sample.is_finite());
                    if sample > 0. && last <= 0. {
                        crossings += 1;
                    }
                    last = sample;
                }
                assert_eq!(last, 0.);
                assert!((crossings as f32 - p[slot] * packet.end as f32 / rate).abs() < 1.1);
                assert_eq!(packet.tick(), 0.);
            }
        }
    }

    #[test]
    fn membrane_drives_grains_and_rings_down() {
        let neutral = MachineKind::ElectroPerc.spec().default_params();
        let energy = |radius, velocity, mut p: Params| {
            p.radius = radius;
            let mut v = Voice::default();
            let mut energy = 0.;
            for i in 0..56000 {
                let y = v.step(
                    160.,
                    48000.,
                    (i == 0).then_some(velocity),
                    p,
                    &neutral,
                    &neutral,
                    1.,
                );
                assert!(y.is_finite() && y.abs() < 1.);
                if i > 53000 {
                    assert_eq!(y, 0.);
                }
                energy += y * y;
            }
            energy
        };
        let p = Params::default();
        assert_eq!(energy(0., 0., p), 0.);
        let mut muted = p;
        muted.values[3..6].fill(0.);
        assert_eq!(energy(0., 1., muted), 0.);
        let center = energy(0., 1., p);
        assert!(center > 0.1 && center > energy(0.9, 1., p));
    }
}
