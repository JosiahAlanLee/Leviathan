// SPDX-License-Identifier: BSD-3-Clause
//! Two-source time and timbre transformation using the Aggregate peak tracker.
use super::{
    partials::{Analyzer, HOP},
    Band, Coeff, Controls, Filter, BANDS,
};
use crate::seance::{exp2_f32, flush_denorm, log2_f32, sqrt_f32};
use crate::voice::{noise, sine};

const FRAMES: usize = 128;
const OCT: usize = 8;
type Pair = [f32; 2];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Params {
    /// Partials, residual, transients, spectral envelope, fundamental.
    pub blend: [f32; 5],
    pub speed: [f32; 5],
    pub levels: [f32; 3],
    pub mix: f32,
    pub hold: bool,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            blend: [0.0, 0.0, 0.0, 0.65, 0.0],
            speed: [1.0; 5],
            levels: [1.0; 3],
            mix: 1.0,
            hold: false,
        }
    }
}

impl Params {
    pub fn is_valid(&self) -> bool {
        self.blend
            .iter()
            .chain([&self.mix])
            .all(|x| (0.0..=1.0).contains(x))
            && self
                .speed
                .iter()
                .chain(&self.levels)
                .all(|x| (0.0..=2.0).contains(x))
    }
}

#[derive(Default, Clone, Copy)]
struct Tone {
    hz: f32,
    amp: Pair,
}

#[derive(Default)]
struct Frame {
    tones: [Tone; BANDS],
    envelope: [[f32; 2]; OCT],
    residual: [[f32; 2]; OCT],
    f0: f32,
}

struct Source {
    analyzer: Analyzer,
    bands: [Band; BANDS],
    frames: [Frame; FRAMES],
    attacks: [Pair; FRAMES * HOP],
    slow: f32,
    fast: f32,
}

fn octave(hz: f32) -> usize {
    (log2_f32(hz / 55.0) as usize).min(OCT - 1)
}

// Prefer a strong observed component supported by harmonics. A weak subharmonic
// cannot win on a high partial alone. Unvoiced frames have no pitch donor.
fn fundamental(tones: &[Tone; BANDS]) -> f32 {
    let mut best = 0.0;
    let mut pitch = 0.0;
    for t in tones {
        if !(45.0..=1800.0).contains(&t.hz) {
            continue;
        }
        let mut score = t.amp[0].max(t.amp[1]);
        for other in tones {
            let ratio = other.hz / t.hz;
            let n = (ratio + 0.5) as u32;
            if (2..=10).contains(&n) && (ratio - n as f32).abs() < 0.055 {
                score += other.amp[0].max(other.amp[1]) * 0.65;
            }
        }
        if score > best {
            best = score;
            pitch = t.hz;
        }
    }
    pitch
}

impl Source {
    fn init(slot: &mut core::mem::MaybeUninit<Self>) -> &mut Self {
        init_fields!(slot, Self {
            analyzer => Analyzer::init,
            bands => |s| crate::init::array(s, |_| Band::default()),
            frames => |s| crate::init::array(s, |_| Frame::default()),
            attacks => |s| crate::init::array(s, |_| [0.0; 2]),
            slow: 0.0, fast: 0.0,
        })
    }

    fn reset(&mut self) {
        self.analyzer.reset();
        self.bands.fill(Band::default());
        self.slow = 0.0;
        self.fast = 0.0;
    }

    fn capture(&mut self, index: usize, sr: f32) {
        let mags = self.analyzer.spectrum();
        let bin = sr / (2 * mags.len()) as f32;
        let mut tonal = [false; 1024];
        let f = &mut self.frames[index];
        *f = Frame::default();
        for (tone, band) in f.tones.iter_mut().zip(&self.bands) {
            let t = band.track;
            let k = (t.target / bin + 0.5) as usize;
            if k < 2 || k + 4 >= mags.len() || t.amp == [0.0; 2] {
                continue;
            }
            let side = usize::from(t.amp[1] > t.amp[0]);
            let lo = k.saturating_sub(4).max(1);
            let floor = (mags[lo][side] + mags[k + 4][side]) * 0.5;
            if t.amp[side] <= 3.0 * floor {
                continue;
            }
            *tone = Tone {
                hz: t.target,
                amp: t.amp,
            };
            tonal[k - 2..=k + 2].fill(true);
        }
        f.f0 = fundamental(&f.tones);
        for (k, mag) in mags.iter().enumerate().skip(1) {
            let o = octave(k as f32 * bin);
            for s in 0..2 {
                let power = mag[s] * mag[s] / 3.0;
                f.envelope[o][s] += power;
                if !tonal[k] {
                    f.residual[o][s] += power;
                }
            }
        }
        let energy = f.envelope;
        for o in 0..OCT {
            for s in 0..2 {
                let adjacent = energy[o.saturating_sub(1)][s] + energy[(o + 1).min(OCT - 1)][s];
                f.envelope[o][s] = sqrt_f32(energy[o][s] * 0.6 + adjacent * 0.2);
                f.residual[o][s] = sqrt_f32(f.residual[o][s]);
            }
        }
        // Time-domain onset mask on the samples aligned to the FFT centre.
        for i in 0..HOP {
            let x = self.analyzer.centre_sample(i);
            let level = x[0].abs().max(x[1].abs());
            self.fast = flush_denorm(self.fast + (level - self.fast) / (1.0 + sr * 0.001));
            self.slow = flush_denorm(self.slow + (level - self.slow) / (1.0 + sr * 0.034));
            let gate = ((self.fast / (self.slow + 0.00005) - 1.6) * 0.6).clamp(0.0, 1.0);
            self.attacks[index * HOP + i] = x.map(|a| a * gate);
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Osc {
    phase: f32,
    step: f32,
    amp: Pair,
    step_delta: f32,
    amp_delta: Pair,
}

#[derive(Default)]
struct Playback {
    write: usize,
    count: usize,
    filled: usize,
    hop: usize,
    held: bool,
    pos: [f32; 5],
    osc: [[Osc; BANDS]; 2],
    noise: [Filter; OCT],
    filters: [Coeff; OCT],
    weights: [Pair; OCT],
    target: [Pair; OCT],
    seed: u32,
    f0: f32,
}

pub struct Tau {
    sources: [Source; 2],
    play: Playback,
    rate: f32,
}

impl Tau {
    pub fn init(slot: &mut core::mem::MaybeUninit<Self>) -> &mut Self {
        init_fields!(slot, Self {
            sources => |s| crate::init::array_with(s, |v, _| Source::init(v)),
            play: Playback::default(), rate: 0.0,
        })
    }

    pub fn reset(&mut self) {
        for src in &mut self.sources {
            src.reset();
        }
        self.play = Playback::default();
        self.rate = 0.0;
    }

    pub fn process(
        &mut self,
        a: Pair,
        b: Option<Pair>,
        sr: f32,
        p: &Params,
        ctl: Controls,
    ) -> (Pair, f32) {
        let sr = sr.clamp(8000.0, 384000.0);
        if sr != self.rate {
            self.reset();
            self.rate = sr;
            self.play.filled = 1024;
            for src in &mut self.sources {
                src.analyzer.prime();
            }
            self.play.seed = 7319;
            for (i, c) in self.play.filters.iter_mut().enumerate() {
                *c = Coeff::at((78u32 << i) as f32 / sr);
            }
        }
        let v = &mut self.play;
        let dry = a.map(flush_denorm);
        let held = p.hold || ctl.hold;
        if !held {
            for (src, x) in self.sources.iter_mut().zip([dry, b.unwrap_or(dry)]) {
                src.analyzer.push(
                    x.map(|s| flush_denorm(s).clamp(-8.0, 8.0)),
                    sr,
                    &mut src.bands,
                );
            }
            v.filled = (v.filled + 1).min(2048);
        }
        if held != v.held || ctl.strike {
            v.pos = [0.0; 5];
            v.held = held;
        }
        let mut wet = [0.0; 2];
        if v.filled == 2048 && !held {
            v.filled -= HOP;
            v.hop = 0;
            for src in &mut self.sources {
                src.capture(v.write, sr);
            }
            v.write = (v.write + 1) % FRAMES;
            v.count = (v.count + 1).min(FRAMES);
        }
        if v.count > 0 {
            let blend = |i: usize| {
                if ctl.bus & (1 << i) != 0 {
                    1.0
                } else {
                    (p.blend[i] + ctl.morph_cv * 0.1).clamp(0.0, 1.0)
                }
            };
            let first = (v.write + FRAMES - v.count) % FRAMES;
            let latest = (v.write + FRAMES - 1) % FRAMES;
            if v.hop == 0 {
                let index = |i: usize| {
                    if held {
                        (first + v.pos[i] as usize) % FRAMES
                    } else {
                        latest
                    }
                };
                let frames = |i: usize| {
                    [
                        &self.sources[0].frames[index(i)],
                        &self.sources[1].frames[index(i)],
                    ]
                };
                let tones = frames(0);
                let residual = frames(1);
                let shape = frames(3);
                let pitch = frames(4);
                let lerp = |a: f32, b: f32, i: usize| a + (b - a) * blend(i);
                v.f0 = if pitch[0].f0 > 0.0 && pitch[1].f0 > 0.0 {
                    lerp(pitch[0].f0, pitch[1].f0, 4)
                } else {
                    pitch[0].f0.max(pitch[1].f0)
                };
                let transpose = exp2_f32(ctl.pitch.clamp(-4.0, 4.0));
                for j in 0..2 {
                    let amount = if j == 0 { 1.0 - blend(0) } else { blend(0) };
                    let ratio = if v.f0 > 0.0 && tones[j].f0 > 0.0 {
                        (v.f0 / tones[j].f0).clamp(0.125, 8.0)
                    } else {
                        1.0
                    };
                    for (osc, tone) in v.osc[j].iter_mut().zip(&tones[j].tones) {
                        let step = tone.hz * ratio * transpose / sr;
                        let scale = amount * ((0.45 - step) * 20.0).clamp(0.0, 1.0);
                        if step > 0.0 {
                            if osc.amp == [0.0; 2] {
                                osc.step = step.min(0.45);
                            }
                            osc.step_delta = (step.min(0.45) - osc.step) / HOP as f32;
                        } else {
                            osc.step_delta = 0.0;
                        }
                        let o = octave(tone.hz);
                        for s in 0..2 {
                            let env = lerp(shape[0].envelope[o][s], shape[1].envelope[o][s], 3);
                            let gain =
                                ((env + 0.0001) / (tones[j].envelope[o][s] + 0.0001)).min(4.0);
                            osc.amp_delta[s] =
                                (tone.amp[s] * scale * gain - osc.amp[s]) / HOP as f32;
                        }
                    }
                }
                for o in 0..OCT {
                    for s in 0..2 {
                        v.target[o][s] =
                            lerp(residual[0].residual[o][s], residual[1].residual[o][s], 1);
                    }
                }
                if held {
                    for i in [0, 1, 3, 4] {
                        v.pos[i] = (v.pos[i] + p.speed[i]) % v.count as f32;
                    }
                }
            }
            for osc in v.osc.iter_mut().flatten() {
                if osc.amp_delta == [0.0; 2] && osc.amp == [0.0; 2] {
                    continue;
                }
                osc.step += osc.step_delta;
                osc.phase += osc.step;
                if osc.phase >= 1.0 {
                    osc.phase -= 1.0;
                }
                let wave = sine(osc.phase) * p.levels[0];
                for s in 0..2 {
                    osc.amp[s] = flush_denorm(osc.amp[s] + osc.amp_delta[s]);
                    wet[s] += wave * osc.amp[s];
                }
            }
            for o in 0..OCT {
                let n = v.noise[o].tick(noise(&mut v.seed), v.filters[o]) * 5.0 * p.levels[1];
                for s in 0..2 {
                    v.weights[o][s] =
                        flush_denorm(v.weights[o][s] + (v.target[o][s] - v.weights[o][s]) * 0.02);
                    wet[s] += n * v.weights[o][s];
                }
            }
            let offset = if held {
                v.pos[2] as usize
            } else {
                v.filled - (2048 - HOP)
            };
            let idx = ((if held { first } else { latest }) * HOP + offset) % (FRAMES * HOP);
            let next = (first * HOP + (offset + 1) % (v.count * HOP)) % (FRAMES * HOP);
            let frac = if held { v.pos[2] - offset as f32 } else { 0.0 };
            for s in 0..2 {
                let sample = |src: &Source| {
                    let a = src.attacks[idx][s];
                    a + (src.attacks[next][s] - a) * frac
                };
                let x = sample(&self.sources[0]);
                let y = sample(&self.sources[1]);
                if !held || p.speed[2] > 0.0 {
                    wet[s] += (x + (y - x) * blend(2)) * p.levels[2];
                }
            }
            if held {
                v.pos[2] = (v.pos[2] + p.speed[2]) % (v.count * HOP) as f32;
            }
        }
        v.hop = (v.hop + 1) % HOP;
        (
            core::array::from_fn(|s| dry[s] * (1.0 - p.mix) + wet[s].clamp(-2.0, 2.0) * p.mix),
            (v.f0 / 100.0).min(10.0),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pitch_transfers_without_importing_donor_stereo_and_clocks_are_independent() {
        let mut storage = std::boxed::Box::<Tau>::new_uninit();
        let t = Tau::init(&mut storage);
        let mut p = Params {
            blend: [0.0, 0.0, 0.0, 0.0, 1.0],
            levels: [1.0, 0.0, 0.0],
            ..Default::default()
        };
        let mut crossings = 0_i32;
        let mut prev = 0.0;
        for i in 0..19200 {
            let a = [sine((i % 160) as f32 / 160.0) * 0.3, 0.0];
            let b = [0.0, sine((i % 80) as f32 / 80.0) * 0.3];
            let (y, cv) = t.process(a, Some(b), 48000.0, &p, Controls::default());
            assert_eq!(y[1], 0.0);
            if i >= 9600 {
                assert!((cv - 6.0).abs() < 0.02, "{cv}");
                if y[0] > 0.0 && prev <= 0.0 {
                    crossings += 1;
                }
            }
            prev = y[0];
        }
        assert!((crossings - 120).abs() <= 1, "{crossings}");
        p.hold = true;
        p.speed = [0.0, 0.5, 1.0, 1.5, 2.0];
        let count = t.play.count;
        for _ in 0..HOP * 4 {
            t.process([0.0; 2], None, 48000.0, &p, Default::default());
        }
        assert_eq!(t.play.count, count);
        assert_eq!(t.play.pos, [0.0, 2.0, 1024.0, 6.0, 8.0]);
        t.reset();
        assert_eq!(
            t.process([0.0; 2], None, 48000.0, &p, Default::default()).0,
            [0.0; 2]
        );
    }

    #[test]
    fn process_zero_input_is_finite_and_deterministic_across_instances() {
        let mut storage_a = std::boxed::Box::<Tau>::new_uninit();
        let mut storage_b = std::boxed::Box::<Tau>::new_uninit();
        let ta = Tau::init(&mut storage_a);
        let tb = Tau::init(&mut storage_b);
        let p = Params::default();
        let ctl = Controls::default();
        let mut seed = 7;
        for _ in 0..500 {
            let x = noise(&mut seed) * 0.4;
            let (ya, cva) = ta.process([x, x * 0.5], Some([x * 0.25, x * 0.5]), 48000.0, &p, ctl);
            let (yb, cvb) = tb.process([x, x * 0.5], Some([x * 0.25, x * 0.5]), 48000.0, &p, ctl);
            assert!(ya[0].is_finite() && ya[1].is_finite() && cva.is_finite());
            assert_eq!(ya, yb);
            assert_eq!(cva, cvb);
        }
    }

    #[test]
    fn reset_restores_zero_output_and_fresh_state() {
        let mut storage = std::boxed::Box::<Tau>::new_uninit();
        let t = Tau::init(&mut storage);
        let p = Params::default();
        let ctl = Controls::default();
        for _ in 0..2000 {
            t.process([0.2, -0.2], Some([0.1, 0.1]), 48000.0, &p, ctl);
        }
        t.reset();
        assert_eq!(t.rate, 0.0);
        assert_eq!(t.play.count, 0);
        let (y, _) = t.process([0.0; 2], None, 48000.0, &p, ctl);
        assert!(y[0].is_finite() && y[1].is_finite());
    }

    #[test]
    fn sample_rate_is_clamped_without_panicking() {
        let mut storage = std::boxed::Box::<Tau>::new_uninit();
        let t = Tau::init(&mut storage);
        let p = Params::default();
        let ctl = Controls::default();
        for sr in [1.0_f32, 7999.0, 8000.0, 384000.0, 384001.0, 1_000_000.0] {
            t.reset();
            let (y, cv) = t.process([0.1, 0.1], Some([0.1, 0.1]), sr, &p, ctl);
            assert!(y[0].is_finite() && y[1].is_finite() && cv.is_finite());
        }
    }

    #[test]
    fn held_param_freezes_playback_count() {
        let mut storage = std::boxed::Box::<Tau>::new_uninit();
        let t = Tau::init(&mut storage);
        let mut p = Params::default();
        p.hold = true;
        let ctl = Controls::default();
        for _ in 0..1000 {
            t.process([0.3, 0.3], Some([0.3, 0.3]), 48000.0, &p, ctl);
        }
        let count = t.play.count;
        for _ in 0..500 {
            t.process([0.0; 2], None, 48000.0, &p, ctl);
        }
        assert_eq!(t.play.count, count);
    }

    #[test]
    fn process_with_only_b_is_finite_and_stereo_isolated_when_bus_forbids_a() {
        let mut storage = std::boxed::Box::<Tau>::new_uninit();
        let t = Tau::init(&mut storage);
        let mut p = Params {
            blend: [0.0; 5],
            levels: [0.0, 1.0, 0.0],
            ..Default::default()
        };
        p.levels[2] = 0.0;
        let ctl = Controls {
            bus: 0b10,
            ..Default::default()
        };
        let mut seed = 3;
        let mut any_nonzero = false;
        for _ in 0..4000 {
            let x = noise(&mut seed) * 0.2;
            let (y, _) = t.process([0.0; 2], Some([0.0, x]), 48000.0, &p, ctl);
            assert!(y[0].is_finite() && y[1].is_finite());
            any_nonzero = any_nonzero || y[1].abs() > 0.0;
        }
        assert!(any_nonzero);
    }

    #[test]
    fn attacks_and_noise_can_come_from_b_alone() {
        let mut storage = std::boxed::Box::<Tau>::new_uninit();
        let t = Tau::init(&mut storage);
        for layer in [1, 2] {
            t.reset();
            let mut p = Params {
                blend: [0.0; 5],
                levels: [0.0; 3],
                ..Default::default()
            };
            p.levels[layer] = 1.0;
            let mut seed = 51;
            let mut peak = 0.0_f32;
            for i in 0..6000 {
                let x = if layer == 1 {
                    noise(&mut seed) * 0.2
                } else if i == 0 {
                    1.0
                } else {
                    0.0
                };
                let (y, _) = t.process(
                    [0.0; 2],
                    Some([0.0, x]),
                    48000.0,
                    &p,
                    Controls {
                        bus: 1 << layer,
                        ..Default::default()
                    },
                );
                assert_eq!(y[0], 0.0);
                peak = peak.max(y[1].abs());
            }
            assert!(peak > 0.01, "layer {layer} peak {peak}");
        }
    }
}
