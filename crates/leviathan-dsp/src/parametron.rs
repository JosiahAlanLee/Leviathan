//! Eight parametrons on a ring, after Eiichi Goto's 1954 logic element.
//!
//! Each core is a tuned circuit whose inductance is pumped at twice its own
//! frequency. Past a threshold it rings at half the pump frequency, in one of
//! two phases half a cycle apart, so a ringing core also stores one bit.
//! Quenching the pump and restarting it lets the cores vote on the next bit.
//!
//! Original behavioural model. Hardware parity has not been established.
use crate::{bessel_membrane::sin_cos_turns, fast_tanh};

pub const CORES: usize = 8;
/// Highest frequency a core may ring at. Cores tuned above it stay silent.
const CEILING_HZ: f32 = 5000.0;
/// Goto's three-phase clock: neighbours never restart together, so each core
/// can hear at least one neighbour that has already decided.
const GROUPS: u32 = 3;
/// Seed size against a ringing amplitude of about 0.8.
const SEED: f32 = 0.06;
const NOISE: f32 = 0.0004;
/// Correlation at which a core's phase counts as decided.
const READABLE: f32 = 0.04;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Params {
    pub base_hz: f32,
    /// Pump depth. The cores ring above `2 / ring`.
    pub drive: f32,
    /// Quality factor of each tuned circuit.
    pub ring: f32,
    /// 0 tunes every core to the base; 1 tunes them to its harmonics.
    pub spread: f32,
    /// Tune the cores two to a harmonic, so a pair with opposite bits cancels
    /// and the byte shapes the tone. Otherwise each core has its own harmonic.
    pub pairs: bool,
    /// Pull of both neighbours. Negative values favour opposite phases.
    pub vote: f32,
    /// Pull of the core's own last bit.
    pub memory: f32,
    /// How long the pump rests between bits.
    pub rest_ms: f32,
    /// 0 hears the core's flux; 1 hears its peakier current.
    pub bite: f32,
    /// How fast upper cores fade.
    pub tilt: f32,
    pub width: f32,
    pub gain: f32,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            base_hz: 110.0, drive: 0.55, ring: 40.0, spread: 1.0, pairs: true, vote: 0.3, memory: 0.0,
            rest_ms: 18.0, bite: 0.35, tilt: 0.4, width: 0.3, gain: 0.7,
        }
    }
}

impl Params {
    pub fn is_valid(&self) -> bool {
        (20.0..=2000.0).contains(&self.base_hz)
            && (4.0..=400.0).contains(&self.ring)
            && (-1.0..=1.0).contains(&self.vote)
            && (1.0..=250.0).contains(&self.rest_ms)
            && [self.drive, self.spread, self.memory, self.bite, self.tilt, self.width, self.gain]
                .iter().all(|v| (0.0..=1.0).contains(v))
    }

    /// Whether the pump is deep enough for a core to ring by itself.
    pub fn rings(&self) -> bool {
        self.drive * self.ring > 2.0
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Core {
    flux: f32,
    charge: f32,
    /// Phase of the subharmonic reference, in turns. The pump runs at twice it.
    turns: f32,
    /// Correlation with the reference and its quadrature.
    real: f32,
    imag: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Frame {
    pub audio: [f32; 2],
    /// Bit `n` is set while core `n` rings in the reference phase.
    pub word: u8,
    /// False from a quench until the last core has decided.
    pub settled: bool,
    /// Sum of the phases, -1 to 1. Zero is a tie.
    pub tally: f32,
}

#[derive(Clone, Debug)]
pub struct Parametrons {
    cores: [Core; CORES],
    word: u8,
    /// Samples since the last quench.
    since: u32,
    seed: Option<u8>,
    rng: u32,
}

impl Default for Parametrons {
    fn default() -> Self {
        Self { cores: [Core::default(); CORES], word: 0, since: 0, seed: None, rng: 0x5CA1_AB1E }
    }
}

const fn sign(word: u8, core: usize) -> f32 {
    if word >> (core % CORES) & 1 != 0 { 1.0 } else { -1.0 }
}

impl Parametrons {
    /// Advance one sample. `quench` stops the pump and starts a new vote;
    /// `byte` is latched then, one vote per core. `excite` drives every core.
    pub fn step(&mut self, sr: f32, p: &Params, quench: bool, byte: Option<u8>, excite: f32) -> Frame {
        if quench {
            self.since = 0;
        }
        if self.since == 0 {
            self.seed = byte;
        }
        let rest = ((p.rest_ms * 0.001 * sr) as u32).max(1);
        let hop = rest / 2;
        let mut sum = [0.0; 2];
        let mut weight = 0.0;
        let mut tally = 0.0;
        let mut settled = true;
        let ceiling = CEILING_HZ.min(sr * 0.11);
        for k in 0..CORES {
            let harmonic = if p.pairs { k / 2 } else { k } as f32;
            let hz = p.base_hz * (1.0 + p.spread * harmonic);
            let level = 1.0 / (1.0 + 2.0 * p.tilt * harmonic);
            weight += level;
            // Fade over the last tenth so a sweep never clicks a core off.
            let open = ((ceiling - hz) / (0.1 * ceiling)).clamp(0.0, 1.0);
            if open == 0.0 {
                self.cores[k] = Core::default();
                tally += sign(self.word, k);
                continue;
            }
            let start = rest + hop * (k as u32 % GROUPS);
            if self.since == start {
                self.rng ^= self.rng << 13;
                self.rng ^= self.rng >> 17;
                self.rng ^= self.rng << 5;
                let noise = (self.rng >> 8) as f32 / 8_388_608.0 - 1.0;
                let votes = self.seed.map_or(0.0, |b| sign(b, k))
                    + p.vote * (sign(self.word, k + 1) + sign(self.word, k + CORES - 1))
                    + p.memory * sign(self.word, k);
                let push = votes.clamp(-2.0, 2.0) * SEED + noise * NOISE;
                let (s, c) = sin_cos_turns(self.cores[k].turns + hz / sr + LOCK);
                self.cores[k].real = 0.0;
                self.cores[k].imag = 0.0;
                self.cores[k].flux += push * c;
                self.cores[k].charge += push * s;
            }
            let core = &mut self.cores[k];
            let pumped = self.since >= start;
            let step = 2.0 * sin_cos_turns(hz / sr * 0.5).0;
            let pump = if pumped { p.drive * sin_cos_turns(core.turns * 2.0).1 } else { 0.0 };
            // A saturating core: current climbs faster than flux.
            let x = core.flux;
            let current = x * (1.0 + pump) + x * x * x;
            // A resting core is loaded, so its old bit dies within the rest.
            let loss = if pumped { step / p.ring } else { (step / p.ring).max(12.0 / rest as f32) };
            core.charge += step * current - loss * 0.5 * core.charge;
            core.flux = (x - step * core.charge - loss * 0.5 * x + step * 0.25 * excite).clamp(-2.0, 2.0);
            let (s, c) = sin_cos_turns(core.turns + hz / sr + LOCK);
            let track = step * 0.12;
            core.real += track * (core.flux * c - core.real);
            core.imag += track * (core.flux * s - core.imag);
            core.turns += hz / sr;
            if core.turns >= 1.0 { core.turns -= 1.0; }

            // Read the phase only once the core is ringing; hold the bit until then.
            if pumped && core.real.abs() > READABLE {
                let bit = 1 << k;
                self.word = if core.real > 0.0 { self.word | bit } else { self.word & !bit };
            } else {
                settled = false;
            }
            tally += sign(self.word, k);
            let voice = core.flux + p.bite * (fast_tanh(current * 1.5) - core.flux);
            let side = if k == 0 && !p.pairs { 0.0 } else if k % 2 == 1 { p.width } else { -p.width };
            let voice = voice * level * open;
            sum[0] += voice * (1.0 - side.max(0.0));
            sum[1] += voice * (1.0 + side.min(0.0));
        }
        self.since = self.since.saturating_add(1);
        let scale = 2.2 * p.gain / weight;
        Frame {
            audio: sum.map(|v| fast_tanh(v * scale)),
            word: self.word,
            settled,
            tally: tally / CORES as f32,
        }
    }
}

/// Reference phase, in turns, midway between a core just past threshold and
/// one pumped hard. It keeps the two phases at opposite signs over the range.
const LOCK: f32 = 0.21;

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    const SR: f32 = 48_000.0;

    fn run(p: &Params, word: Option<u8>, seconds: f32) -> (Parametrons, Frame, Vec<f32>) {
        let mut cores = Parametrons::default();
        let mut last = Frame::default();
        let audio = (0..(seconds * SR) as usize).map(|n| {
            last = cores.step(SR, p, n == 0, word, 0.0);
            assert!(last.audio.iter().all(|v| v.is_finite() && v.abs() <= 1.0));
            last.audio[0]
        }).collect();
        (cores, last, audio)
    }

    fn rms(audio: &[f32]) -> f32 {
        (audio.iter().map(|v| v * v).sum::<f32>() / audio.len() as f32).sqrt()
    }

    #[test]
    fn a_core_only_rings_past_the_pump_threshold() {
        let base = Params { spread: 0.0, vote: 1.0, ..Default::default() };
        for (drive, rings) in [(0.8, false), (1.25, true)] {
            let p = Params { drive: drive * 2.0 / base.ring, ..base };
            assert_eq!(p.rings(), rings);
            let (.., audio) = run(&p, Some(0xFF), 4.0);
            let level = rms(&audio[audio.len() - 9600..]);
            assert!(if rings { level > 0.05 } else { level < 0.001 }, "{drive}: {level}");
        }
    }

    #[test]
    fn cores_ring_at_half_the_pump_frequency() {
        let p = Params { spread: 0.0, vote: 0.0, bite: 0.0, ..Default::default() };
        let (.., audio) = run(&p, Some(0xFF), 2.0);
        let tail = &audio[audio.len() - 48_000..];
        let rises = tail.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
        assert!((109..=111).contains(&rises), "{rises} cycles a second from a 220 Hz pump");
    }

    #[test]
    fn every_byte_is_stored_and_read_back_across_the_range() {
        for (base_hz, drive, ring) in [(110.0, 0.55, 40.0), (40.0, 1.0, 400.0), (400.0, 0.3, 20.0), (55.0, 0.2, 60.0)] {
            let p = Params { base_hz, drive, ring, vote: 0.0, ..Default::default() };
            for word in (0..=255).step_by(17).chain([0x01, 0x80, 0x5A]) {
                let (_, last, _) = run(&p, Some(word), 1.6);
                assert!(last.settled, "{base_hz} Hz, drive {drive}, ring {ring}");
                assert_eq!(last.word, word, "{base_hz} Hz, drive {drive}, ring {ring}");
            }
        }
    }

    #[test]
    fn opposite_phases_cancel_in_unison() {
        let p = Params { spread: 0.0, vote: 0.0, tilt: 0.0, width: 0.0, ..Default::default() };
        let level = |word| { let (.., a) = run(&p, Some(word), 1.0); rms(&a[38_400..]) };
        assert!(level(0x0F) < 0.01 * level(0xFF));
        assert!(level(0x3F) < level(0x7F) && level(0x7F) < level(0xFF));
    }

    #[test]
    fn a_pair_with_opposite_bits_silences_its_harmonic() {
        let p = Params { vote: 0.0, width: 0.0, bite: 0.0, ..Default::default() };
        let harmonic = |word, n: f32| {
            let (.., a) = run(&p, Some(word), 1.0);
            let (mut re, mut im) = (0.0, 0.0);
            for (i, v) in a[24_000..].iter().enumerate() {
                let (s, c) = sin_cos_turns((i as f32 * 110.0 * n / SR).fract());
                re += v * c;
                im += v * s;
            }
            (re * re + im * im).sqrt() / 12_000.0
        };
        for n in 0..4 {
            let level = harmonic(0xFF ^ 1 << (2 * n), 1.0 + n as f32);
            assert!(level < 0.05 * harmonic(0xFF, 1.0 + n as f32), "harmonic {}: {level}", n + 1);
        }
    }

    #[test]
    fn neighbours_outvote_a_lone_bit() {
        let mut cores = Parametrons::default();
        let p = Params { vote: 0.0, base_hz: 220.0, ..Default::default() };
        let hear = |cores: &mut Parametrons, p: &Params, word| {
            let mut word_out = 0;
            for n in 0..24_000 { word_out = cores.step(SR, p, n == 0, word, 0.0).word; }
            word_out
        };
        assert_eq!(hear(&mut cores, &p, Some(0b0001_0000)), 0b0001_0000);
        // Without a byte the neighbours decide, and memory breaks their ties.
        assert_eq!(hear(&mut cores, &Params { vote: 1.0, memory: 0.5, ..p }, None), 0);
        // Memory alone keeps the word.
        assert_eq!(hear(&mut cores, &p, Some(0xA7)), 0xA7);
        assert_eq!(hear(&mut cores, &Params { memory: 1.0, ..p }, None), 0xA7);
    }

    #[test]
    fn extremes_stay_bounded_and_runs_repeat() {
        for sr in [22_050.0, 44_100.0, 96_000.0, 192_000.0] {
            for base_hz in [20.0, 700.0, 2000.0] {
                let p = Params { base_hz, drive: 1.0, ring: 400.0, bite: 1.0, gain: 1.0, rest_ms: 1.0, ..Default::default() };
                let mut a = Parametrons::default();
                let mut b = Parametrons::default();
                for n in 0..30_000_u32 {
                    let excite = if n / 40 % 2 == 0 { 4.0 } else { -4.0 };
                    let f = a.step(sr, &p, n % 5000 == 0, Some(n as u8), excite);
                    assert!(f.audio.iter().all(|v| v.is_finite() && v.abs() <= 1.0));
                    assert_eq!(f, b.step(sr, &p, n % 5000 == 0, Some(n as u8), excite));
                }
            }
        }
    }

}
