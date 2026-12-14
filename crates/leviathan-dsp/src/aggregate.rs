// SPDX-License-Identifier: BSD-3-Clause
//! Thirty-two stereo analysis bands drive individually assigned synthesis elements.
//! Fixed bands or opt-in spectral peak tracking with fixed-capacity storage.
mod partials;
pub mod tau;
use crate::seance::{exp2_f32, flush_denorm, sin_cos_turns};
use crate::voice::{noise, sine};

pub const BANDS: usize = 32;
pub const NAMES: [&str; 7] = ["Sine", "Walk", "Bell", "Breath", "Grain", "Carrier", "Mute"];
pub const MIXED: [u8; BANDS] = [
    0,0,1,0, 0,1,2,0, 1,2,0,2, 2,1,2,0,
    2,4,1,2, 4,2,3,4, 3,4,2,3, 4,3,3,3,
];
const HISTORY: usize = 1024;
const MASK: usize = HISTORY - 1;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Params {
    pub moving: bool,
    pub a: [u8; BANDS],
    pub b: [u8; BANDS],
    pub morph: f32,
    pub root_hz: f32,
    pub harmonic: f32,
    pub release_ms: f32,
    pub ring_ms: f32,
    pub mix: f32,
    pub gain: f32,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            moving: false,
            a: [0; BANDS], b: MIXED, morph: 0.7, root_hz: 110.0,
            harmonic: 0.0, release_ms: 55.0, ring_ms: 340.0, mix: 1.0, gain: 1.0,
        }
    }
}

impl Params {
    pub fn is_valid(&self) -> bool {
        self.a.iter().chain(&self.b).all(|&id| usize::from(id) < NAMES.len())
            && (0.0..=1.0).contains(&self.morph)
            && (20.0..=1000.0).contains(&self.root_hz)
            && (0.0..=1.0).contains(&self.harmonic)
            && (2.0..=2000.0).contains(&self.release_ms)
            && (10.0..=4000.0).contains(&self.ring_ms)
            && (0.0..=1.0).contains(&self.mix)
            && (0.0..=4.0).contains(&self.gain)
    }
}

pub fn centre(index: usize) -> f32 {
    55.0 * exp2_f32(index.min(BANDS - 1) as f32 * 0.25)
}

// Trapezoidal state-variable bandpass with unity peak gain.
#[derive(Clone, Copy, Default)]
struct Coeff { a: f32, b: f32, low: f32 }

impl Coeff {
    fn at(turns: f32) -> Self {
        let (s, c) = sin_cos_turns(turns.min(0.45) * 0.5);
        let g = s / c;
        let a = 1.0 / (1.0 + g * (g + 0.18));
        Self { a, b: g * a, low: g * g * a }
    }
}

#[derive(Clone, Copy, Default)]
struct Filter { bp: f32, lp: f32 }

impl Filter {
    #[inline]
    fn tick(&mut self, x: f32, c: Coeff) -> f32 {
        let d = x - self.lp;
        let band = c.a * self.bp + c.b * d;
        let low = self.lp + c.b * self.bp + c.low * d;
        self.bp = flush_denorm(2.0 * band - self.bp);
        self.lp = flush_denorm(2.0 * low - self.lp);
        band * 0.18
    }
}

#[derive(Clone, Copy, Default)]
struct Channel {
    analysis: Filter,
    carrier: Filter,
    env: f32,
    peak: f32,
    bell: f32,
}

#[derive(Clone, Copy, Default)]
struct Band {
    track: partials::Track,
    ch: [Channel; 2],
    analysis: Coeff,
    synthesis: Coeff,
    hz: f32,
    phase: f32,
    overtone: f32,
    walk: f32,
    rng: u32,
    grain: usize,
    breath: Filter,
    weights: [f32; 6],
    step: f32,
}

#[derive(Clone, Copy, Default)]
pub struct Controls {
    pub pitch: f32,
    pub morph_cv: f32,
    pub hold: bool,
    pub bus: u8,
    pub strike: bool,
}

pub struct Bank {
    analyzer: partials::Analyzer,
    moving: bool,
    bands: [Band; BANDS],
    history: [[f32; 2]; HISTORY],
    write: usize,
    valid: usize,
    rate: f32,
    dc: [f32; 2],
}

impl Default for Bank {
    fn default() -> Self {
        Self {
            analyzer: Default::default(), moving: false,
            bands: [Band::default(); BANDS], history: [[0.0; 2]; HISTORY],
            write: 0, valid: 0, rate: 0.0, dc: [0.0; 2],
        }
    }
}

impl Bank {
    pub(crate) fn init(slot: &mut core::mem::MaybeUninit<Self>) -> &mut Self {
        init_fields!(slot, Self {
            analyzer => partials::Analyzer::init,
            moving: false,
            bands => |s| crate::init::array(s, |_| Band::default()),
            history => |s| crate::init::copy(s, &[[0.0; 2]; HISTORY]),
            write: 0, valid: 0, rate: 0.0, dc: [0.0; 2],
        })
    }

    pub fn reset(&mut self) {
        // Invalidate the ring without scrubbing its payload on the audio thread.
        self.analyzer.reset();
        self.valid = 0;
        self.write = 0;
        self.rate = 0.0;
        self.dc = [0.0; 2];
        self.bands.fill(Band::default());
    }

    pub fn levels(&self) -> [f32; BANDS] {
        if self.moving {
            let mut levels = [0.0_f32; BANDS];
            for b in &self.bands {
                if b.track.target > 0.0 {
                    let k = partials::cell(b.hz);
                    levels[k] = levels[k].max(b.ch[0].env).max(b.ch[1].env);
                }
            }
            return levels;
        }
        self.bands.each_ref().map(|b| b.ch[0].env.max(b.ch[1].env))
    }

    /// Stereo modulator, optional stereo material for grains and carrier filters.
    /// The second output is the maximum current band envelope in volts.
    pub fn process(&mut self, input: [f32; 2], material: Option<[f32; 2]>,
        rate: f32, p: &Params, ctl: Controls) -> ([f32; 2], f32) {
        let sr = if rate.is_finite() { rate.clamp(8000.0, 384000.0) } else { 48000.0 };
        let fresh = self.rate != sr || self.moving != p.moving;
        if fresh {
            self.reset();
            self.rate = sr;
            self.moving = p.moving;
            for (i, b) in self.bands.iter_mut().enumerate() {
                b.hz = centre(i);
                b.analysis = Coeff::at(b.hz / sr);
                b.rng = leviathan_core::lowbias32(i as u32 + 139);
                b.phase = (noise(&mut b.rng) + 1.0) * 0.5;
            }
        }
        let clean = |x: f32| flush_denorm(x).clamp(-8.0, 8.0);
        let dry = input.map(|x| if x.is_finite() { x } else { 0.0 });
        let input = dry.map(clean);
        let material = material.unwrap_or(input).map(clean);
        if !ctl.hold {
            if p.moving {
                self.analyzer.push(input, sr, &mut self.bands);
            }
            self.history[self.write] = material;
            self.write = (self.write + 1) & MASK;
            self.valid = (self.valid + 1).min(HISTORY);
        }
        let pitch = exp2_f32(clean(ctl.pitch).clamp(-4.0, 4.0));
        let morph = (p.morph + flush_denorm(ctl.morph_cv) * 0.1).clamp(0.0, 1.0);
        let attack = 1.0 / (1.0 + sr * 0.002);
        let release = 1.0 / (1.0 + sr * 0.001 * p.release_ms);
        let decay = 1.0 - 1.0 / (1.0 + sr * 0.001 * p.ring_ms);
        let slew = if fresh { 1.0 } else { 1.0 / (1.0 + sr * 0.004) };
        let mut wet = [0.0; 2];
        let mut max_env = 0.0_f32;
        for (slot, b) in self.bands.iter_mut().enumerate() {
            let i = if p.moving {
                if b.track.target == 0.0 { continue; }
                if !ctl.hold {
                    // Smooth analysis hops without restarting the oscillator.
                    b.hz += (b.track.target - b.hz) * (4.0 / partials::HOP as f32);
                }
                b.track.cell
            } else {
                if b.hz >= 0.45 * sr { continue; }
                slot
            };
            let hz = b.hz + (p.root_hz * (i + 1) as f32 - b.hz) * p.harmonic;
            let raw_step = hz * pitch / sr;
            let audible = ((0.45 - raw_step) * 20.0).clamp(0.0, 1.0);
            let step = raw_step.min(0.45);
            if b.step != step {
                b.step = step;
                b.synthesis = Coeff::at(step);
            }
            // One ByteBus bit per octave forces the corresponding four cells to B.
            let m = if ctl.bus & (1 << (i / 4)) != 0 { 1.0 } else { morph };
            for (k, w) in b.weights.iter_mut().enumerate() {
                let a = if usize::from(p.a[i]) == k { 1.0 - m } else { 0.0 };
                let target = if usize::from(p.b[i]) == k { a + m } else { a };
                *w += (target - *w) * slew;
                if (*w - target).abs() < 1.0e-6 { *w = target; }
            }
            let [pure, walk, bell, air, grain, external] = b.weights;
            let wave = sine(b.phase);
            let harmonic = sine(b.phase * 2.0) * ((0.225 - step) * 40.0).clamp(0.0, 1.0);
            let random = noise(&mut b.rng);
            let breath = if air > 0.0 { b.breath.tick(random, b.synthesis) } else { 0.0 };
            let bell_wave = if bell > 0.0 && step * 2.71 < 0.45 {
                let fade = ((0.45 - step * 2.71) * 20.0).min(1.0);
                0.8 * wave + 0.35 * fade * sine(b.overtone)
            } else { 0.8 * wave };
            b.overtone += (step * 2.71).min(0.45);
            if b.overtone >= 1.0 { b.overtone -= 1.0; }
            let tone = pure * wave + walk * (0.60 * wave + b.walk * harmonic)
                + air * (breath * 5.0).clamp(-1.5, 1.5);
            // One tapered, forward-reading packet per cycle. Read at source
            // speed, with an independent delay for each band.
            let window = 4.0 * b.phase * (1.0 - b.phase);
            let age = ((self.write + HISTORY - b.grain) & MASK).wrapping_sub(1) & MASK;
            let packet = if age < self.valid { self.history[b.grain] } else { [0.0; 2] };
            for side in 0..2 {
                let c = &mut b.ch[side];
                if !ctl.hold {
                    let x = if p.moving {
                        b.track.amp[side]
                    } else {
                        c.analysis.tick(input[side], b.analysis).abs()
                    };
                    let coef = if x > c.env { attack } else { release };
                    c.env = flush_denorm(c.env + coef * (x - c.env));
                }
                // Positive envelope change above a decaying peak excites a
                // longer ringing mode. A manual strike reuses the held spectrum.
                let rise = (c.env - c.peak).max(0.0);
                c.peak = flush_denorm(c.env.max(c.peak * (1.0 - attack * 0.05)));
                c.bell = flush_denorm((c.bell * decay + rise).min(c.bell.max(c.env * 1.5)));
                if ctl.strike { c.bell = c.env; }
                max_env = max_env.max(c.env);
                let carrier = if external > 0.0 { c.carrier.tick(material[side], b.synthesis) } else { 0.0 };
                let value = c.env * (tone + grain * packet[side] * window * 3.0 + external * carrier * 3.0)
                    + bell * c.bell * bell_wave;
                wet[side] += value * audible;
            }
            b.grain = (b.grain + 1) & MASK;
            b.phase += step;
            if b.phase >= 1.0 {
                b.phase -= 1.0;
                b.walk = (0.84 * b.walk + 0.55 * noise(&mut b.rng)).clamp(-1.0, 1.0);
                b.grain = self.write.wrapping_sub(32 + (i * 29)) & MASK;
            }
        }
        for side in 0..2 {
            self.dc[side] = flush_denorm(self.dc[side] + (wet[side] - self.dc[side]) / (1.0 + sr * 0.02));
            let y = ((wet[side] - self.dc[side]) * p.gain * 0.6).clamp(-2.0, 2.0);
            wet[side] = dry[side] * (1.0 - p.mix) + y * p.mix;
        }
        (wet, (max_env * 10.0).min(10.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn freeze_preserves_envelopes_while_pitch_moves_and_bytebus_selects_octaves() {
        let mut bank = Bank::default();
        let mut p = Params { a: [6; BANDS], b: [6; BANDS], morph: 0.0, ..Params::default() };
        p.b[12] = 0;
        let mut ctl = Controls { bus: 4, ..Default::default() };
        for i in 0..9600 {
            let input = [sine((i * 440 % 48000) as f32 / 48000.0), 0.0];
            assert_eq!(bank.process(input, None, 48000.0, &p, ctl).0, [0.0; 2]);
        }
        let levels = bank.levels();
        assert!(levels[12] > 0.75 && levels[12] > levels[11] && levels[12] > levels[13]);
        ctl.hold = true;
        ctl.bus = 8;
        for octave in [0, 1] {
            ctl.pitch = octave as f32;
            let mut prev = 0.0;
            let mut crossings = 0_i32;
            for i in 0..7200 {
                let [l,r] = bank.process([0.0; 2], None, 48000.0, &p, ctl).0;
                assert_eq!(r, 0.0);
                if i >= 2400 && prev <= 0.0 && l > 0.0 { crossings += 1; }
                prev = l;
            }
            assert!((crossings - (44 << octave)).abs() <= 1);
            assert_eq!(bank.levels(), levels);
        }
    }

    #[test]
    fn each_source_replays_after_reset_and_keeps_mono_centred() {
        let mut bank = Bank::default();
        let mut signatures = [0_u32; 6];
        for id in 0..6 {
            let p = Params { a: [id; BANDS], morph: 0.0, ..Params::default() };
            let mut render = || {
                bank.reset();
                let mut signature = 0_u32;
                for i in 0..3000 {
                    let input = [0.15 * sine(i as f32 / 90.0); 2];
                    let [l,r] = bank.process(input, None, 44100.0, &p, Controls::default()).0;
                    assert_eq!(l,r);
                    assert!(l.abs() <= 2.0);
                    signature = signature.rotate_left(5) ^ l.to_bits();
                }
                signature
            };
            let result = render();
            assert_eq!(result, render());
            assert!(!signatures.contains(&result));
            signatures[id as usize] = result;
        }
    }

    #[test]
    fn material_is_independent_and_dry_is_transparent() {
        let mut bank = Bank::default();
        for id in [4, 5] {
            let mut p = Params { b: [id; BANDS], morph: 0.0, ..Default::default() };
            let ctl = Controls { morph_cv: 10.0, ..Default::default() };
            for rate in [8000.0, 48000.0, 96000.0] {
                for i in 0..512 {
                    let x = [sine(i as f32 / 16.0); 2];
                    assert_eq!(bank.process(x, Some([0.0; 2]), rate, &p, ctl).0, [0.0; 2]);
                }
            }
            p.mix = 0.0;
            let x = [9.0, -0.55];
            assert_eq!(bank.process(x, None, 48000.0, &p, ctl).0, x);
            p.a[31] = 7;
            assert!(!p.is_valid());
        }
    }

    #[test]
    fn is_valid_checks_documented_bounds() {
        let good = Params::default();
        assert!(good.is_valid());
        let mut p = good;
        p.morph = 1.0; assert!(p.is_valid());
        p.morph = 1.0001; assert!(!p.is_valid());
        let mut p = good;
        p.root_hz = 20.0; assert!(p.is_valid());
        p.root_hz = 1000.0; assert!(p.is_valid());
        p.root_hz = 19.9; assert!(!p.is_valid());
        p.root_hz = 1000.1; assert!(!p.is_valid());
        let mut p = good;
        p.harmonic = 0.0; assert!(p.is_valid());
        p.harmonic = 1.0; assert!(p.is_valid());
        p.harmonic = 1.1; assert!(!p.is_valid());
        let mut p = good;
        p.release_ms = 2.0; assert!(p.is_valid());
        p.release_ms = 1.9; assert!(!p.is_valid());
        p.release_ms = 2000.0; assert!(p.is_valid());
        p.release_ms = 2000.1; assert!(!p.is_valid());
        let mut p = good;
        p.ring_ms = 10.0; assert!(p.is_valid());
        p.ring_ms = 4000.0; assert!(p.is_valid());
        p.ring_ms = 4000.1; assert!(!p.is_valid());
        let mut p = good;
        p.mix = 0.0; assert!(p.is_valid());
        p.mix = 1.0; assert!(p.is_valid());
        p.mix = 1.1; assert!(!p.is_valid());
        let mut p = good;
        p.gain = 4.0; assert!(p.is_valid());
        p.gain = 4.1; assert!(!p.is_valid());
        let mut p = good;
        p.a[3] = (NAMES.len() - 1) as u8; assert!(p.is_valid());
        p.a[3] = NAMES.len() as u8; assert!(!p.is_valid());
    }

    #[test]
    fn process_is_deterministic_and_finite_for_default_params() {
        let run = || {
            let mut bank = Bank::default();
            let p = Params::default();
            let mut sig = 0_u32;
            for i in 0..500 {
                let x = [0.2 * sine(i as f32 / 80.0); 2];
                let ([l, r], env) = bank.process(x, None, 48000.0, &p, Controls::default());
                assert!(l.is_finite() && r.is_finite() && env.is_finite());
                sig = sig.rotate_left(5) ^ l.to_bits() ^ r.to_bits() ^ env.to_bits();
            }
            sig
        };
        assert_eq!(run(), run());
    }

    #[test]
    fn process_with_nonfinite_rate_stays_finite() {
        for rate in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut bank = Bank::default();
            let p = Params::default();
            for i in 0..200 {
                let x = [0.1 * sine(i as f32 / 50.0); 2];
                let ([l, r], env) = bank.process(x, None, rate, &p, Controls::default());
                assert!(l.is_finite() && r.is_finite() && env.is_finite());
            }
        }
    }

    #[test]
    fn reset_restores_fresh_bank_state() {
        let p = Params::default();
        let ctl = Controls::default();
        let mut a = Bank::default();
        for i in 0..300 {
            let x = [0.15 * sine(i as f32 / 90.0); 2];
            a.process(x, None, 44100.0, &p, ctl);
        }
        a.reset();
        let mut b = Bank::default();
        for i in 0..300 {
            let x = [0.15 * sine(i as f32 / 90.0); 2];
            let out_a = a.process(x, None, 44100.0, &p, ctl);
            let out_b = b.process(x, None, 44100.0, &p, ctl);
            assert_eq!(out_a.0, out_b.0);
            assert_eq!(out_a.1, out_b.1);
        }
    }

    #[test]
    fn zero_gain_outputs_zero_and_levels_stay_finite() {
        let mut bank = Bank::default();
        let p = Params { gain: 0.0, ..Default::default() };
        for i in 0..200 {
            let x = [0.3 * sine(i as f32 / 40.0); 2];
            let ([l, r], _env) = bank.process(x, None, 48000.0, &p, Controls::default());
            assert_eq!(l, 0.0);
            assert_eq!(r, 0.0);
        }
        let levels = bank.levels();
        assert!(levels.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn max_gain_stays_within_documented_clamp() {
        let mut bank = Bank::default();
        let p = Params { gain: 4.0, morph: 0.7, ..Default::default() };
        for i in 0..500 {
            let x = [0.4 * sine(i as f32 / 70.0); 2];
            let ([l, r], env) = bank.process(x, None, 96000.0, &p, Controls::default());
            assert!(l.abs() <= 2.0 && r.abs() <= 2.0);
            assert!(env.is_finite());
        }
    }
}
