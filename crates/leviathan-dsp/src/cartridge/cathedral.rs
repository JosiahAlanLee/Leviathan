// SPDX-License-Identifier: BSD-3-Clause
//! Cathedral: eight shared-tank programs and a four-course tuned resonator.
use super::{Cartridge, Frame, Pair, Patch};
use crate::seance::{exp2_f32, flush_denorm};
use crate::voice::{noise, sine};

pub type Params = Patch<Settings>;
pub type Rack = super::Host<Cathedral>;

/// One bank per project graph. Keep the table out of the per-sample module copy.
pub type Voicings = [[f32; 4]; 16];
pub const VOICING: u16 = 0x1313;
pub const FACTORY: Voicings = [
    [0., 7., 12., 15.],
    [0., 7., 14., 15.],
    [-5., 7., 12., 15.],
    [-2., 5., 12., 14.],
    [1., 8., 12., 19.],
    [3., 10., 14., 19.],
    [5., 12., 15., 19.],
    [-4., 3., 10., 15.],
    [-5., 2., 12., 14.],
    [0., 7., 12., 19.],
    [0., 7., 13., 19.],
    [0., 4., 7., 11.],
    [0., 0.12, 7., 7.18],
    [0., 5., 10., 15.],
    [0., 7., 14., 21.],
    [0., 12., 19.01955, 27.86314],
];

/// Zero is the original manual tuning. Integer recalls bypass interpolation,
/// including for non-tempered intervals and the final slot.
pub fn lookup(bank: &Voicings, manual: [f32; 4], position: f32) -> [f32; 4] {
    if !position.is_finite() || position <= 0.0 {
        return manual;
    }
    let lower = (position as usize).min(bank.len());
    let a = if lower == 0 { manual } else { bank[lower - 1] };
    let fraction = position - lower as f32;
    if lower == bank.len() || fraction == 0.0 {
        return a;
    }
    core::array::from_fn(|i| a[i] + fraction * (bank[lower][i] - a[i]))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub root_hz: f32,
    pub chord: [f32; 4],
    pub voicing: f32,
    pub intervals: [f32; 2],
    pub damping: f32,
    pub modulation: f32,
    pub rate_hz: f32,
    pub predelay_ms: f32,
    pub beats: f32,
    pub sync: bool,
    pub strings: f32,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            program: 0.0,
            macros: [0.72, 0.75, 0.18],
            mix: 0.42,
            feedback: 0.0,
            freeze: false,
            settings: Settings {
                root_hz: 110.0,
                chord: [0.0, 7.0, 12.0, 15.0],
                voicing: 0.0,
                intervals: [12.0, 7.0],
                damping: 0.35,
                modulation: 0.25,
                rate_hz: 0.23,
                predelay_ms: 18.0,
                beats: 0.5,
                sync: false,
                strings: 0.15,
            },
        }
    }
}

impl Params {
    pub fn is_valid(&self) -> bool {
        let s = &self.settings;
        (0.0..=7.0).contains(&self.program)
            && self
                .macros
                .iter()
                .chain([
                    &self.mix,
                    &self.feedback,
                    &s.damping,
                    &s.modulation,
                    &s.strings,
                ])
                .all(|v| (0.0..=1.0).contains(v))
            && (30.0..=880.0).contains(&s.root_hz)
            && (0.0..=FACTORY.len() as f32).contains(&s.voicing)
            && s.chord.iter().all(|v| (-12.0..=36.0).contains(v))
            && s.intervals.iter().all(|v| (-24.0..=24.0).contains(v))
            && (0.01..=12.0).contains(&s.rate_hz)
            && (0.0..=1000.0).contains(&s.predelay_ms)
            && (0.0625..=2.0).contains(&s.beats)
    }
}

const LATE: [f32; 8] = [
    0.0297, 0.0371, 0.0411, 0.0437, 0.0531, 0.0617, 0.0713, 0.0797,
];

/// Shared write clock. Invalidate all old samples on reset by resetting the
/// clock, including at fractional taps straddling the start of a new take.
struct Line<const N: usize> {
    data: [f32; N],
}
impl<const N: usize> Line<N> {
    fn init(slot: &mut core::mem::MaybeUninit<Self>) -> &mut Self {
        init_fields!(slot,Self{data => |s| crate::init::copy(s,&[0.0;N]),})
    }
    #[inline]
    fn get(&self, clock: usize, delay: usize) -> f32 {
        if delay > clock {
            0.0
        } else {
            self.data[(clock - delay) % N]
        }
    }
    #[inline]
    fn tap(&self, clock: usize, delay: f32) -> f32 {
        let d = delay.clamp(1.0, (N - 1) as f32);
        let i = d as usize;
        let a = self.get(clock, i);
        a + (self.get(clock, i + 1) - a) * (d - i as f32)
    }
    #[inline]
    fn write(&mut self, clock: usize, x: f32) {
        self.data[clock % N] = flush_denorm(x).clamp(-3.0, 3.0);
    }
}

#[derive(Default)]
struct State {
    clock: usize,
    damp: [f32; 8],
    string_lp: [f32; 4],
    string_delay: [f32; 4],
    phase: [f32; 2],
    lfo: f32,
    seed: u32,
    burst: f32,
    predelay: f32,
    filtered: Pair,
    wet: Pair,
    dc: Pair,
}

pub struct Cathedral {
    predelay: [Line<65536>; 2],
    diffusion: [Line<1024>; 4],
    tank: [Line<8192>; 8],
    strings: [Line<4096>; 4],
    shifter: [Line<8192>; 2],
    state: State,
}

fn hadamard(mut x: [f32; 8]) -> [f32; 8] {
    for stride in [1, 2, 4] {
        for base in (0..8).step_by(stride * 2) {
            for i in base..base + stride {
                let (a, b) = (x[i], x[i + stride]);
                x[i] = a + b;
                x[i + stride] = a - b;
            }
        }
    }
    x.map(|v| v * 0.35355338)
}

fn blend(a: f32, b: f32, m: f32) -> f32 {
    a + (b - a) * m
}

impl Cartridge for Cathedral {
    type Settings = Settings;
    const PROGRAM_NAMES: [&'static str; 8] = [
        "Nave",
        "Cloister",
        "Silver plate",
        "Ascension",
        "Crypt",
        "Belfry",
        "Psaltery",
        "Procession",
    ];
    const MACROS: [&'static str; 3] = ["Decay", "Diffusion", "Shimmer"];

    fn init(slot: &mut core::mem::MaybeUninit<Self>) -> &mut Self {
        init_fields!(slot,Self {
            predelay => |s| crate::init::array_with(s,|x,_|Line::init(x)),
            diffusion => |s| crate::init::array_with(s,|x,_|Line::init(x)),
            tank => |s| crate::init::array_with(s,|x,_|Line::init(x)),
            strings => |s| crate::init::array_with(s,|x,_|Line::init(x)),
            shifter => |s| crate::init::array_with(s,|x,_|Line::init(x)),
            state: State::default(),
        })
    }
    fn reset(&mut self) {
        self.state = State::default();
    }

    fn render(&mut self, f: &Frame, p: &Settings) -> Pair {
        let [decay, diff, shimmer] = f.macros;
        let [_, short, plate, up, down, bell, pluck, echo] = f.weights;
        let s = &mut self.state;
        let n = s.clock;
        let sr = f.sr;
        let open = 1.0 - f.freeze;
        let smooth = 1.0 / (1.0 + sr * 0.015);
        if n == 0 {
            s.seed = 19781;
        }
        if f.strike {
            s.burst = 1.0;
        }
        let exciter = noise(&mut s.seed) * s.burst * 0.75;
        s.burst = flush_denorm((s.burst - 1.0 / (0.006 * sr)).max(0.0));
        s.lfo = (s.lfo + p.rate_hz / sr) % 1.0;
        let beat = 60.0 * p.beats / f.bpm;
        let time = if p.sync {
            beat
        } else {
            blend(p.predelay_ms * 0.001, beat, echo)
        };
        let target = (time * sr).clamp(0.0, 65535.0);
        s.predelay = if n == 0 {
            target
        } else {
            blend(s.predelay, target, smooth)
        };
        let mut early = [0.0; 2];
        for side in 0..2 {
            let source = (f.input[side] + exciter) * open;
            let line = &mut self.predelay[side];
            let delayed = if s.predelay < 1.0 {
                blend(source, line.get(n, 1), s.predelay)
            } else {
                line.tap(n, s.predelay)
            };
            line.write(n, source + echo * 0.56 * delayed * open);
            let mut x = delayed;
            for j in 0..2 {
                let k = side * 2 + j;
                let ap = &mut self.diffusion[k];
                let d = ((0.0021 + 0.0017 * k as f32) * sr) as usize;
                let a = ap.get(n, d.min(1023));
                let gain = 0.68 * diff;
                let y = a - gain * x;
                ap.write(n, x + gain * y);
                x = y;
            }
            early[side] = blend(delayed, x, diff);
        }

        // Two triangular overlap windows per interval keep head wraps silent.
        // Both channels use the same read positions, without a mono fold-down.
        let span = (sr * 0.073).min(8188.0);
        let mut shifted = [0.0; 2];
        for j in 0..2 {
            let interval = blend(p.intervals[j], -p.intervals[j].abs(), down);
            let ratio = exp2_f32(interval / 12.0);
            let phase = (s.phase[j] + 1.0 + (1.0 - ratio) / span) % 1.0;
            s.phase[j] = phase;
            let other = (phase + 0.5) % 1.0;
            let weight = 1.0 - (phase * 2.0 - 1.0).abs();
            for side in 0..2 {
                let line = &self.shifter[side];
                shifted[side] += 0.5
                    * blend(
                        line.tap(n, 2.0 + other * span),
                        line.tap(n, 2.0 + phase * span),
                        weight,
                    );
            }
        }
        let shine = (shimmer + 0.55 * up + 0.38 * down).min(1.0);
        let strings = (p.strings + 0.62 * bell + 0.85 * pluck).min(1.0);
        let mut chord = [0.0; 2];
        for i in 0..4 {
            let hz = p.root_hz * exp2_f32(f.pitch + p.chord[i] / 12.0);
            let target = (sr / hz - 0.5).clamp(2.0, 4095.0);
            let d = &mut s.string_delay[i];
            *d = if n == 0 {
                target
            } else {
                blend(*d, target, smooth)
            };
            let line = &mut self.strings[i];
            let a = line.tap(n, *d);
            let filtered = 0.5 * (a + s.string_lp[i]);
            s.string_lp[i] = a;
            let side = i % 2;
            // Keep the strings feed-forward into the hall. Feeding the wet
            // output back into short strings can overcome their per-trip loss.
            let drive = early[side] * (0.22 + 0.12 * bell) + early[1 - side] * 0.06;
            let gain = exp2_f32(-9.966 * *d / (sr * (0.18 + decay * 8.0)));
            let locked = line.get(n, (*d + 0.5) as usize);
            line.write(n, blend(drive + filtered * gain, locked, f.freeze));
            // Both pickups hear each string. Alternating a hard assignment
            // puts a sustained resonant note almost entirely on one side.
            chord[side] += a * 0.28;
            chord[1 - side] += a * 0.22;
        }
        // Freeze removes all injection and reads the integer-length orthogonal
        // network at unity. The same eight delays keep ringing across programs.
        let mut taps = [0.0; 8];
        let mut gains = [0.0; 8];
        let t60 = (0.22 + decay * decay * 15.0) * (1.0 - 0.77 * short + 0.5 * up);
        let damping = (p.damping + 0.36 * down - 0.27 * plate).clamp(0.0, 0.96);
        for i in 0..8 {
            let length = (LATE[i] * sr + 0.5).min(8188.0) as usize;
            let motion = (p.modulation + 0.35 * plate) * sr * 0.00045 * open;
            let delay = length as f32 + motion * sine(s.lfo + i as f32 * 0.137);
            let a = self.tank[i].tap(n, delay);
            s.damp[i] = flush_denorm(blend(a, s.damp[i], damping));
            taps[i] = blend(s.damp[i], a, f.freeze);
            gains[i] = exp2_f32(-9.966 * length as f32 / (t60 * sr));
        }
        // Allocate return headroom even when an external processor biases
        // a loop towards one frequency. Fully frozen paths ignore both returns.
        let headroom = (1.0 - 0.10 * shine) * (1.0 - 0.28 * f.return_gain);
        let matrix = hadamard(taps);
        let mut wet = [0.0; 2];
        for i in 0..8 {
            let side = i % 2;
            let sign = if (i & 2) == 0 { 1.0 } else { -1.0 };
            let x = early[side] * (1.0 - 0.85 * pluck)
                + chord[side] * strings * 0.5
                + shifted[side] * shine * 0.32
                + f.feedback[side] * 0.5;
            let feedback = matrix[i] * blend(gains[i] * headroom, 1.0, f.freeze);
            self.tank[i].write(n, feedback + sign * x * 0.28 * open);
            wet[side] += taps[i] * if i < 4 { 0.48 } else { -0.48 };
        }
        for side in 0..2 {
            let x = wet[side] * (1.0 - 0.66 * pluck)
                + chord[side] * strings * 0.69
                + early[side] * (0.27 * short + 0.6 * echo) * open;
            s.dc[side] = flush_denorm(s.dc[side] + (x - s.dc[side]) / (1.0 + sr * 0.025));
            s.wet[side] = (x - s.dc[side]).clamp(-2.0, 2.0);
            s.filtered[side] = flush_denorm(blend(s.filtered[side], s.wet[side], 0.43));
            self.shifter[side].write(n, s.filtered[side]);
        }
        s.clock = n.wrapping_add(1);
        core::array::from_fn(|k| s.wet[k] + shifted[k] * shine * 0.42 * open)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cartridge::Controls;
    use std::boxed::Box;

    #[test]
    fn factory_bank_has_sixteen_entries() {
        assert_eq!(FACTORY.len(), 16);
    }

    #[test]
    fn zero_input_produces_finite_output() {
        let mut mem = Box::<Rack>::new_uninit();
        let rack = Rack::init(&mut mem);
        let p = Params {
            mix: 1.0,
            ..Default::default()
        };
        for _ in 0..2048 {
            let (main, wet) = rack.process([0.0; 2], None, 48000.0, 120.0, &p, Default::default());
            for x in main.iter().chain(wet.iter()) {
                assert!(x.is_finite());
            }
        }
    }

    #[test]
    fn output_stays_bounded_and_finite_over_a_strike() {
        let mut mem = Box::<Rack>::new_uninit();
        let rack = Rack::init(&mut mem);
        let p = Params {
            mix: 1.0,
            ..Default::default()
        };
        for i in 0..48000 {
            let ctl = Controls {
                strike: i == 0,
                ..Default::default()
            };
            let (main, wet) = rack.process([0.0; 2], None, 48000.0, 120.0, &p, ctl);
            for x in main.iter().chain(wet.iter()) {
                assert!(x.is_finite());
                assert!(x.abs() <= 2.0);
            }
        }
    }

    #[test]
    fn reset_makes_rack_behave_like_fresh_instance() {
        let mut mem = Box::<Rack>::new_uninit();
        let rack = Rack::init(&mut mem);
        let p = Params {
            mix: 1.0,
            ..Default::default()
        };
        let mut outs_before = [0.0f32; 8];
        for i in 0..2048 {
            let (_, wet) = rack.process([0.0; 2], None, 48000.0, 120.0, &p, Default::default());
            if i < 8 {
                outs_before[i] = wet.iter().next().copied().unwrap_or(f32::NAN);
            }
        }
        rack.reset();
        for i in 0..2048 {
            let (_, wet) = rack.process([0.0; 2], None, 48000.0, 120.0, &p, Default::default());
            if i < 8 {
                let cur = wet.iter().next().copied().unwrap_or(f32::NAN);
                assert!((cur - outs_before[i]).abs() < 1e-6, "sample {i}");
            }
        }
    }

    #[test]
    fn identical_inputs_produce_identical_outputs_across_instances() {
        let mut mem = Box::<Rack>::new_uninit();
        let mut mem2 = Box::<Rack>::new_uninit();
        let rack = Rack::init(&mut mem);
        let rack2 = Rack::init(&mut mem2);
        let p = Params {
            mix: 0.8,
            ..Default::default()
        };
        for i in 0..2048 {
            let ctl = Controls {
                strike: i == 0,
                ..Default::default()
            };
            let (m1, w1) = rack.process([0.1; 2], None, 48000.0, 120.0, &p, ctl);
            let (m2, w2) = rack2.process([0.1; 2], None, 48000.0, 120.0, &p, ctl);
            assert!(m1.iter().zip(m2.iter()).all(|(a, b)| a == b));
            assert!(w1.iter().zip(w2.iter()).all(|(a, b)| a == b));
        }
    }

    #[test]
    fn byte_programs_are_distinct_and_preserve_the_live_tail() {
        let mut mem = Box::<Rack>::new_uninit();
        let rack = Rack::init(&mut mem);
        let p = Params {
            mix: 1.0,
            ..Default::default()
        };
        let mut signatures = [0u64; 8];
        for program in 0..8 {
            rack.reset();
            let mut hash = 0u64;
            for i in 0..24000 {
                let ctl = Controls {
                    bus: Some(0xf8 | program),
                    strike: i == 0,
                    ..Default::default()
                };
                let (main, wet) = rack.process([0.0; 2], None, 48000.0, 120.0, &p, ctl);
                assert_eq!(main, wet);
                for x in wet {
                    assert!(x.abs() <= 2.0);
                    hash = hash.rotate_left(3) ^ x.to_bits() as u64;
                }
            }
            assert!(!signatures.contains(&hash));
            signatures[program as usize] = hash;
            let mut energy = 0.0;
            for _ in 0..1024 {
                let (_, wet) = rack.process(
                    [0.0; 2],
                    None,
                    48000.0,
                    120.0,
                    &p,
                    Controls {
                        bus: Some((program + 1) % 8),
                        ..Default::default()
                    },
                );
                energy += wet[0].abs() + wet[1].abs();
            }
            assert!(energy > 0.001, "program {program}");
        }
    }

    #[test]
    fn synced_predelay_and_dry_insert_have_separate_timing() {
        let mut mem = Box::<Rack>::new_uninit();
        let rack = Rack::init(&mut mem);
        let mut p = Params {
            program: 7.0,
            mix: 0.0,
            ..Default::default()
        };
        p.settings.sync = true;
        p.settings.beats = 0.25;
        p.macros[1] = 0.0;
        for sr in [44100.0, 48000.0, 96000.0] {
            rack.reset();
            let delay = (sr * 0.125) as usize;
            let fraction = sr * 0.125 - delay as f32;
            for i in 0..=delay + 1 {
                let dry = if i == 0 { [0.5, 0.0] } else { [0.0; 2] };
                let (out, wet) = rack.process(dry, None, sr, 120.0, &p, Default::default());
                assert_eq!(dry, out);
                if i < delay {
                    assert_eq!(wet, [0.0; 2]);
                } else {
                    // At 44.1 kHz a 125 ms tap falls halfway between samples.
                    let weight = if i == delay { 1.0 - fraction } else { fraction };
                    assert!((wet[0] - 0.30 * weight).abs() < 0.001);
                    assert_eq!(wet[1], 0.0);
                }
            }
        }
    }

    #[test]
    fn a_centered_octave_resonance_reaches_both_pickups() {
        let mut storage = Box::<Rack>::new_uninit();
        let rack = Rack::init(&mut storage);
        let mut p = Params {
            program: 5.0,
            mix: 1.0,
            ..Default::default()
        };
        p.settings.modulation = 0.0;
        let mut energy = [0.0; 2];
        for i in 0..48000 {
            let input = if i < 24000 {
                0.08 * sine((i * 220 % 48000) as f32 / 48000.0)
            } else {
                0.0
            };
            let (_, y) = rack.process([input; 2], None, 48000.0, 120.0, &p, Default::default());
            if i >= 24000 {
                for k in 0..2 {
                    energy[k] += y[k] * y[k];
                }
            }
        }
        assert!(energy[0] > 1.0 && (0.5..2.0).contains(&(energy[0] / energy[1])));
    }

    #[test]
    fn belfry_does_not_sustain_itself_after_a_single_strike() {
        let mut storage = Box::<Rack>::new_uninit();
        let rack = Rack::init(&mut storage);
        let p = Params {
            program: 5.0,
            ..Default::default()
        };
        let mut energy = [0.0; 4];
        for i in 0..48000 * 4 {
            let ctl = Controls {
                strike: i == 0,
                ..Default::default()
            };
            let (_, y) = rack.process([0.0; 2], None, 48000.0, 120.0, &p, ctl);
            energy[i / 48000] += y[0] * y[0] + y[1] * y[1];
        }
        assert!(energy[0] > 0.001 && energy[3] < energy[0] * 0.01);
    }

    #[test]
    fn freeze_rejects_new_input_and_reset_clears_all_buffers() {
        let mut m1 = Box::<Rack>::new_uninit();
        let mut m2 = Box::<Rack>::new_uninit();
        let a = Rack::init(&mut m1);
        let b = Rack::init(&mut m2);
        let p = Params {
            feedback: 1.0,
            mix: 1.0,
            ..Default::default()
        };
        let mut early = 0.0;
        let mut late = 0.0;
        for i in 0..144000 {
            let c = Controls {
                strike: i == 0,
                freeze: i > 12000,
                ..Default::default()
            };
            let x = if i >= 13000 { [1.0, -1.0] } else { [0.0; 2] };
            let (_, y) = a.process(x, Some(x), 48000.0, 120.0, &p, c);
            assert_eq!(
                y,
                b.process([0.0; 2], Some([0.0; 2]), 48000.0, 120.0, &p, c).1
            );
            let e = y[0] * y[0] + y[1] * y[1];
            if (24000..48000).contains(&i) {
                early += e;
            }
            if i >= 120000 {
                late += e;
            }
        }
        assert!(early > 0.0 && (0.7..1.3).contains(&(late / early)));
        a.reset();
        for _ in 0..80000 {
            assert_eq!(
                a.process([0.0; 2], None, 48000.0, 120.0, &p, Default::default())
                    .1,
                [0.0; 2]
            );
        }
    }

    #[test]
    fn chord_retunes_without_new_excitation_and_feedback_is_bounded() {
        let mut mem = Box::<Rack>::new_uninit();
        let rack = Rack::init(&mut mem);
        let mut p = Params {
            program: 6.0,
            feedback: 1.0,
            ..Default::default()
        };
        p.settings.root_hz = 120.0;
        p.settings.predelay_ms = 0.0;
        p.settings.chord = [0.0; 4];
        let mut returning = [0.0; 2];
        for i in 0..48000 {
            if i == 12000 {
                p.settings.chord = [12.0; 4];
            }
            let c = Controls {
                gate: i < 24000,
                macros: [10.0; 3],
                ..Default::default()
            };
            if i >= 24000 {
                returning = returning.map(|x| x * 1e8);
            }
            returning = rack
                .process([0.0; 2], Some(returning), 48000.0, 120.0, &p, c)
                .1;
            assert!(returning.iter().all(|x| x.abs() <= 2.0));
            if i == 11999 {
                assert!((rack.engine.state.string_delay[0] - 399.5).abs() < 0.1);
            }
            if i == 23999 {
                assert!((rack.engine.state.string_delay[0] - 199.5).abs() < 0.1);
                assert_eq!(rack.engine.state.burst, 0.0);
            }
        }
        p.settings.intervals[1] = f32::NAN;
        assert!(!p.is_valid());
    }
}
